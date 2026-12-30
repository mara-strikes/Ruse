//! WebView2 event handlers installed directly on the CoreWebView2.
//!
//! The Tauri navigation and download callbacks never fire for some muse.ai
//! interactions (a github.com click produced no blocked line on 0.1.1, and
//! blob-URL attachments arrived nameless), so the same jobs are done one layer
//! down, where WebView2 reports every new window and every download with its
//! suggested name. The Tauri on_navigation handler stays as a fallback for
//! in-page navigations only: it logs and blocks, it never opens the browser
//! itself. The browser is opened from the NewWindowRequested handler, and a
//! short dedupe window stops the click script and that handler from forwarding
//! the same click twice. Every step fails soft: an interface that is missing at
//! runtime only loses the extra behaviour, never the page.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, Url, WebviewWindow};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2DownloadOperation, ICoreWebView2_4, COREWEBVIEW2_DOWNLOAD_STATE,
    COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED, COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED,
    COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_WEB_ERROR_STATUS,
};
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, DownloadStartingEventHandler,
    ExecuteScriptCompletedHandler, NavigationCompletedEventHandler, NewWindowRequestedEventHandler,
    ProcessFailedEventHandler, SourceChangedEventHandler, StateChangedEventHandler,
};
use windows::core::{Interface, BOOL, PCWSTR, PWSTR};
use windows::Win32::System::Com::CoTaskMemFree;

use crate::dialogs::{self, DownloadAnswer};
use crate::downloads::{
    clean_file_name, file_name_from_url, live_target, name_from_content_disposition, release,
    suggested_name,
};
use crate::navigation::origin_label;
use crate::notify;
use crate::state::{AppCore, Phase};
use crate::tray;

/// Two clicks this far apart with the same URI count as one click.
pub const DEDUPE_WINDOW: Duration = Duration::from_secs(2);

/// How long a download notice stays on the tray tooltip before the plain one
/// comes back.
const DOWNLOAD_NOTICE: Duration = Duration::from_secs(8);

/// Per-window hook flags, keyed by window label (issue #7, gate
/// 2b). Each flag used to be a process-wide static, which was exact
/// while one window existed; with a second window, one window's
/// first load, offline page, owed reload or suspend retry must
/// never be consumed by, or applied to, the other window. A label
/// is in a set while its flag is set.
#[derive(Default)]
struct HookFlags {
    /// The offline page is showing in this window, so a second
    /// failed load does not send it back there again and again.
    offline_shown: HashSet<String>,
    /// A muse.ai load has completed in this window. A failure
    /// before it is a first load that really failed; a failure
    /// after it must never replace a working chat with the offline
    /// page (B5).
    muse_loaded: HashSet<String>,
    /// A renderer failed while this window was hidden or minimized.
    /// The reload question waits for its next summon instead of
    /// raising a topmost dialog over whatever the user is doing
    /// (P7, 1.1.5).
    reload_owed: HashSet<String>,
    /// A hidden rebuild created this window: the first completed
    /// load suspends the page again, because the TrySuspend taken
    /// right after the build can land while the page is still
    /// loading and fail (M4, 1.1.4).
    suspend_on_first_load: HashSet<String>,
}

impl HookFlags {
    /// A rebuild starts a fresh page that has loaded nothing, so
    /// this window must be allowed the offline page and its first
    /// load all over again (N5). Only this label resets.
    fn reset_window(&mut self, label: &str) {
        self.offline_shown.remove(label);
        self.muse_loaded.remove(label);
        self.reload_owed.remove(label);
    }
}

fn hook_flags() -> &'static Mutex<HookFlags> {
    static FLAGS: std::sync::OnceLock<Mutex<HookFlags>> = std::sync::OnceLock::new();
    FLAGS.get_or_init(|| Mutex::new(HookFlags::default()))
}

/// One crash dialog at a time, however many process failure events
/// follow. Process-wide on purpose: the dialog is a single modal
/// surface, whichever window failed.
static CRASH_DIALOG_OPEN: AtomicBool = AtomicBool::new(false);

/// Arms the suspend-on-first-load retry for a hidden rebuild of the
/// window addressed by `label` (M4).
pub fn arm_hidden_suspend_for(label: &str) {
    hook_flags()
        .lock()
        .expect("hook flags")
        .suspend_on_first_load
        .insert(label.to_string());
}

/// Called from every NavigationCompleted of the window addressed by
/// `label`. Suspends once after a hidden rebuild has loaded, and
/// only while that window is still hidden: a summon that landed
/// during the load must not be frozen (M4).
fn maybe_suspend_after_load(app: &AppHandle, label: &str) {
    let armed = hook_flags()
        .lock()
        .expect("hook flags")
        .suspend_on_first_load
        .remove(label);
    if !armed {
        return;
    }
    let phase = app
        .state::<AppCore>()
        .phase_now_for(label)
        .unwrap_or(Phase::Destroyed);
    if !suspend_retry_applies(phase) {
        return;
    }
    if let Some(window) = app.get_webview_window(label) {
        log::info!("rebuilt window loaded out of sight, suspending the page");
        crate::webview_windows::suspend(&window);
    }
}

/// The first-load suspend retry runs for a rebuild that landed hidden or
/// minimized, and only while it is still there: a summon that landed during
/// the load must not be frozen (M4, P4 in 1.1.5).
pub fn suspend_retry_applies(phase: Phase) -> bool {
    matches!(phase, Phase::HiddenSuspended | Phase::Minimized)
}

/// The reload dialog is asked straight away only while the window is on
/// screen (P7, 1.1.5).
pub fn reload_dialog_now(phase: Phase) -> bool {
    phase == Phase::Visible
}

/// Called on every summon of the window addressed by `label`: asks
/// the reload question a failure of that window out of sight left
/// owing (P7, 1.1.5).
pub fn offer_owed_reload_for(app: &AppHandle, label: &str) {
    let owed = hook_flags()
        .lock()
        .expect("hook flags")
        .reload_owed
        .remove(label);
    if owed {
        log::info!("asking about the reload that waited for this summon");
        offer_reload(app, label);
    }
}

fn offer_reload(app: &AppHandle, label: &str) {
    if CRASH_DIALOG_OPEN.swap(true, Ordering::SeqCst) {
        log::info!("a crash dialog is already open");
        return;
    }
    let failed_app = app.clone();
    let label = label.to_string();
    thread::spawn(move || {
        let accepted = crate::dialogs::ask_reload();
        CRASH_DIALOG_OPEN.store(false, Ordering::SeqCst);
        if !accepted {
            log::info!("the user kept the failed page as it is");
            return;
        }
        let reload_app = failed_app.clone();
        let queued = failed_app.run_on_main_thread(move || {
            if let Some(window) = reload_app.get_webview_window(&label) {
                if let Err(error) = window.reload() {
                    log::warn!("could not reload after a process failure: {error}");
                }
            }
        });
        if let Err(error) = queued {
            log::warn!("could not queue the reload: {error}");
        }
    });
}

/// Samer approved this one narrow exception to the no-injection rule on
/// 2026-12-11, and its extension to partner hosts on 2026-12-15: on 0.1.2 a
/// github.com click and a Ctrl+click did nothing and logged nothing, while
/// right-click then open in new window reached the WebView2 handler, so
/// muse.ai's own script swallows the click before WebView2 sees a navigation.
/// The script only forwards a plain http(s) anchor click on a muse.ai document
/// whose target is not muse.ai to `window.open`, which the NewWindowRequested
/// handler turns into the default browser; partner links in a chat leave the
/// same way, so the chat and the draft are never replaced (B10, 1.1.4). It
/// reads no page content, only the document's own host, writes nothing to the
/// DOM, sends nothing anywhere else, leaves muse.ai anchors, same-page anchors,
/// other schemes and clicks without an anchor alone, does nothing on a sign in
/// partner's own page, and does nothing if it runs twice.
pub const CLICK_FORWARD_TEMPLATE: &str = r#"
(() => {
  if (window.__museExternalLinks) return;
  window.__museExternalLinks = true;
  const museHosts = [__MUSE_HOSTS__];
  const isMuse = (host) => {
    const name = host.toLowerCase().replace(/\.$/, "");
    return museHosts.some((base) => name === base || name.endsWith("." + base));
  };
  let here;
  try { here = new URL(location.href).hostname; } catch (_) { return; }
  if (!here || !isMuse(here)) return;
  document.addEventListener("click", (event) => {
    let anchor = null;
    const path = typeof event.composedPath === "function" ? event.composedPath() : [];
    for (const node of path) {
      if (node && node.tagName === "A" && node.href) { anchor = node; break; }
    }
    if (!anchor) return;
    let url;
    try { url = new URL(anchor.href); } catch (_) { return; }
    if (url.protocol !== "http:" && url.protocol !== "https:") return;
    if (isMuse(url.hostname)) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    window.open(anchor.href, "_blank");
  }, true);
})();
"#;

/// The host list in the injected script is generated from the Rust constant, so
/// the page and the shell can never disagree about which hosts stay inside.
pub fn click_forward_script() -> String {
    let hosts = crate::navigation::MUSE_HOSTS
        .iter()
        .map(|host| format!("{host:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    CLICK_FORWARD_TEMPLATE.replace("__MUSE_HOSTS__", &hosts)
}

/// Fork only, not upstream: the OLED black script. Upstream's rule is
/// that the click forwarder is the only injected script and the page is
/// never touched; this fork breaks that rule on purpose, for one
/// switch, at the fork owner's request. When `oled_black` is on in the
/// config, dark backgrounds the page paints (any colour whose channels
/// are all at most 42, and not already pure black) are rewritten to
/// true black, which is what an OLED panel actually turns off for.
/// Lighter colours, text, images and gradients are left alone. It
/// reads computed styles only, writes only background colours and its
/// own marker attribute, and sends nothing anywhere.
pub const OLED_BLACK_TEMPLATE: &str = r##"
(() => {
  if (window.__museOledBlack) return;
  window.__museOledBlack = true;
  const museHosts = [__MUSE_HOSTS__];
  const isMuse = (host) => {
    const name = host.toLowerCase().replace(/\.$/, "");
    return museHosts.some((base) => name === base || name.endsWith("." + base));
  };
  let here;
  try { here = new URL(location.href).hostname; } catch (_) { return; }
  if (!here || !isMuse(here)) return;
  const LIMIT = 42;
  const paint = (el) => {
    if (!el || el.nodeType !== 1 || el.dataset.museOled === "1") return;
    let bg;
    try { bg = getComputedStyle(el).backgroundColor; } catch (_) { return; }
    const m = bg.match(/rgba?\(([^)]+)\)/);
    if (!m) return;
    const parts = m[1].split(",").map((p) => parseFloat(p));
    const alpha = parts.length > 3 ? parts[3] : 1;
    if (alpha === 0) return;
    const [r, g, b] = parts;
    if (r <= LIMIT && g <= LIMIT && b <= LIMIT) {
      el.dataset.museOled = "1";
      if (r + g + b > 0) el.style.backgroundColor = "__MUSE_BLACK__";
    }
  };
  const pending = new Set();
  let scheduled = false;
  const flush = () => {
    scheduled = false;
    for (const el of pending) {
      paint(el);
      if (el.querySelectorAll) for (const child of el.querySelectorAll("*")) paint(child);
    }
    pending.clear();
  };
  const queue = (el) => {
    pending.add(el);
    if (!scheduled) { scheduled = true; setTimeout(flush, 100); }
  };
  const start = () => {
    const style = document.createElement("style");
    style.textContent = "html, body { background: __MUSE_BLACK__ !important; }";
    (document.head || document.documentElement).appendChild(style);
    queue(document.documentElement);
    new MutationObserver((records) => {
      for (const rec of records) {
        if (rec.type === "attributes") queue(rec.target);
        for (const node of rec.addedNodes) if (node.nodeType === 1) queue(node);
      }
    }).observe(document.documentElement, { childList: true, subtree: true, attributes: true, attributeFilter: ["class"] });
  };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start);
  else start();
})();
"##;

pub fn oled_black_script() -> String {
    let hosts = crate::navigation::MUSE_HOSTS
        .iter()
        .map(|host| format!("{host:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    OLED_BLACK_TEMPLATE
        .replace("__MUSE_HOSTS__", &hosts)
        .replace("__MUSE_BLACK__", crate::palette::BLACK_HEX)
}

/// The one script the shell injects: the click forwarder, plus the
/// OLED black script appended when the fork's `oled_black` switch is
/// on. Both halves are generated from the same host list.
pub fn page_script(oled_black: bool) -> String {
    let mut script = click_forward_script();
    if oled_black {
        script.push_str(&oled_black_script());
    }
    script
}

/// The last external open per window label, for the click dedupe.
/// Keyed by label (issue #7, gate 2b): the same link clicked in two
/// windows is two clicks, not one click reported twice.
static LAST_EXTERNAL: Mutex<Option<std::collections::HashMap<String, (String, Instant)>>> =
    Mutex::new(None);

/// True when the same URI was already opened for the browser inside
/// `DEDUPE_WINDOW`. Pure so the window logic can be unit tested; the caller
/// still records the attempt when this returns false.
pub fn is_recent_duplicate(last: Option<(&str, Instant)>, uri: &str, now: Instant) -> bool {
    match last {
        Some((seen, at)) => {
            seen == uri
                && now
                    .checked_duration_since(at)
                    .is_some_and(|elapsed| elapsed < DEDUPE_WINDOW)
        }
        None => false,
    }
}

fn should_open_externally(label: &str, uri: &str, now: Instant) -> bool {
    let mut last = LAST_EXTERNAL.lock().expect("external link state");
    let last = last.get_or_insert_with(std::collections::HashMap::new);
    if is_recent_duplicate(
        last.get(label).map(|(seen, at)| (seen.as_str(), *at)),
        uri,
        now,
    ) {
        return false;
    }
    last.insert(label.to_string(), (uri.to_string(), now));
    true
}

/// Only these schemes are handed to the default browser. A `file:`, `ms-` or
/// custom scheme URI from the page would otherwise start whatever handler is
/// registered for it (B6).
pub fn browser_can_open(scheme: &str) -> bool {
    matches!(scheme, "http" | "https")
}

/// Opens a URI from the page in the default browser, once per click. The WebView2
/// handler is the only caller: the Tauri navigation callback refuses an outside
/// host and logs it, but it never forwards, so nothing opens twice (D9).
pub fn open_blocked(app: &AppHandle, label: &str, url: &Url) {
    let uri = url.as_str().to_string();
    if !browser_can_open(url.scheme()) {
        // A page cannot hand the shell a scheme handler to run (B6).
        log::info!("ignored a {} uri from the page", url.scheme());
        return;
    }
    if !should_open_externally(label, &uri, Instant::now()) {
        log::info!("external link already opened origin={}", origin_label(url));
        return;
    }
    match tauri_plugin_opener::OpenerExt::opener(app).open_url(&uri, None::<&str>) {
        Ok(()) => log::info!("opened in the default browser origin={}", origin_label(url)),
        Err(error) => log::warn!("could not open the default browser: {error}"),
    }
}

/// Installs the handlers on every created window, recreations
/// included. Every handler captures the label of the window it was
/// installed on (issue #7, gate 2b) and acts on that window's slot,
/// flags and downloads only.
pub fn install(
    window: &WebviewWindow,
    app: &AppHandle,
    label: &str,
    downloads_dir: &Path,
    oled_black: bool,
) {
    // The flags belong to the page that just went away, not to the
    // process. A rebuild starts a fresh page that has loaded
    // nothing, so this window must be allowed the offline page and
    // its first load all over again (N5). Other windows keep theirs.
    hook_flags().lock().expect("hook flags").reset_window(label);
    let hook_app = app.clone();
    let source_app = app.clone();
    let nav_app = app.clone();
    let failed_app = app.clone();
    let download_app = app.clone();
    let hook_label = label.to_string();
    let nav_label = label.to_string();
    let source_label = label.to_string();
    let failed_label = label.to_string();
    let download_label = label.to_string();
    let downloads_dir = downloads_dir.to_path_buf();

    let result = window.with_webview(move |platform| {
        let controller = platform.controller();
        let core = match unsafe { controller.CoreWebView2() } {
            Ok(core) => core,
            Err(error) => {
                log::warn!("webview hooks not installed, no core webview: {error}");
                return;
            }
        };

        log::info!("downloads folder: {}", downloads_dir.display());
        install_click_forwarding(&core, oled_black);

        let new_window_handler =
            NewWindowRequestedEventHandler::create(Box::new(move |_sender, args| {
                let Some(args) = args else { return Ok(()) };
                if let Err(error) = unsafe { args.SetHandled(true) } {
                    log::warn!("could not mark the new window handled: {error}");
                }
                let text = read_wide(|uri| unsafe { args.Uri(uri) }).unwrap_or_default();
                let Ok(url) = text.parse::<Url>() else {
                    return Ok(());
                };
                // M8: the request args say whether a user gesture is behind the
                // window. A page opening windows on its own is a different
                // symptom from a click the user made, so the log separates them.
                let mut by_user = BOOL(0);
                let _ = unsafe { args.IsUserInitiated(&mut by_user) };
                log::info!(
                    "new window requested origin={} user_initiated={}",
                    origin_label(&url),
                    by_user.0 != 0
                );
                // A partner sign in page opened in a new window leaves for the
                // browser like any other link: navigating the window in place
                // would replace the chat and the draft being typed there (B10,
                // 1.1.3). Sign in keeps working through normal navigation, which
                // the allowlist still answers inside the window.
                if crate::navigation::new_window_opens_in_browser(&url) {
                    open_blocked(&hook_app, &hook_label, &url);
                } else {
                    log::info!(
                        "new window request left alone origin={}",
                        origin_label(&url)
                    );
                }
                Ok(())
            }));
        let mut token = 0i64;
        if let Err(error) = unsafe { core.add_NewWindowRequested(&new_window_handler, &mut token) }
        {
            log::warn!("new window handler not installed: {error}");
        }

        // The startup network probe that used to decide between muse.ai and the
        // offline page is gone: it blocked the first paint. The page now says so
        // itself when its first load fails, and only once per outage.
        let navigation_handler =
            NavigationCompletedEventHandler::create(Box::new(move |sender, args| {
                let (Some(sender), Some(args)) = (sender, args) else {
                    return Ok(());
                };
                let mut success = BOOL(1);
                let _ = unsafe { args.IsSuccess(&mut success) };
                let mut status = COREWEBVIEW2_WEB_ERROR_STATUS(0);
                let _ = unsafe { args.WebErrorStatus(&mut status) };
                let source = read_wide(|url| unsafe { sender.Source(url) }).unwrap_or_default();
                let host = match Url::parse(&source) {
                    Ok(url) => url.host_str().unwrap_or_default().to_string(),
                    Err(_) => String::new(),
                };
                if success.as_bool() {
                    if crate::navigation::is_muse_host(&host) {
                        let mut flags = hook_flags().lock().expect("hook flags");
                        flags.muse_loaded.insert(nav_label.clone());
                        flags.offline_shown.remove(&nav_label);
                        drop(flags);
                        // N2: this is the chat a crash rebuild of this
                        // window goes back to.
                        if let Ok(url) = source.parse::<Url>() {
                            nav_app
                                .state::<AppCore>()
                                .record_muse_url_for(&nav_label, &url);
                        }
                    }
                    maybe_suspend_after_load(&nav_app, &nav_label);
                    return Ok(());
                }
                let (loaded_before, offline_shown) = {
                    let flags = hook_flags().lock().expect("hook flags");
                    (
                        flags.muse_loaded.contains(&nav_label),
                        flags.offline_shown.contains(&nav_label),
                    )
                };
                if !crate::navigation::offline_fallback_allowed(
                    status.0,
                    loaded_before,
                    offline_shown,
                ) {
                    log::warn!(
                        "muse.ai did not load (status {}, loaded before: {loaded_before})",
                        status.0
                    );
                    maybe_suspend_after_load(&nav_app, &nav_label);
                    return Ok(());
                }
                hook_flags()
                    .lock()
                    .expect("hook flags")
                    .offline_shown
                    .insert(nav_label.clone());
                log::warn!("muse.ai did not load, showing the offline page");
                // #120: Retry goes back to the conversation this window
                // was restoring when the load failed, not the home page.
                // The remembered target is validated again inside
                // `offline_page_url`; nothing trusted means the plain
                // page and its home page Retry.
                let remembered = nav_app.state::<AppCore>().last_muse_url_for(&nav_label);
                let url = crate::navigation::offline_page_url(
                    remembered.as_deref(),
                    crate::navigation::recovery_reason(status.0),
                );
                if let Some(window) = nav_app.get_webview_window(&nav_label) {
                    if let Err(error) = window.navigate(url) {
                        log::warn!("could not show the offline page: {error}");
                    }
                }
                maybe_suspend_after_load(&nav_app, &nav_label);
                Ok(())
            }));
        let mut token = 0i64;
        if let Err(error) = unsafe { core.add_NavigationCompleted(&navigation_handler, &mut token) }
        {
            log::warn!("navigation handler not installed: {error}");
        }

        // P1, 1.1.5: muse.ai moves between chats inside the page, which fires
        // no NavigationCompleted. SourceChanged fires on every address change,
        // in-page ones included, so the crash and recreate target is the chat
        // on screen. Same filter as before: https muse.ai only (P9).
        let source_handler = SourceChangedEventHandler::create(Box::new(move |sender, _args| {
            let Some(sender) = sender else { return Ok(()) };
            let source = read_wide(|url| unsafe { sender.Source(url) }).unwrap_or_default();
            if let Ok(url) = source.parse::<Url>() {
                source_app
                    .state::<AppCore>()
                    .record_muse_url_for(&source_label, &url);
            }
            Ok(())
        }));
        let mut token = 0i64;
        if let Err(error) = unsafe { core.add_SourceChanged(&source_handler, &mut token) } {
            log::warn!("source changed handler not installed: {error}");
        }

        // A dead renderer process leaves a blank window with no clue. The panic
        // hook covers the shell; this covers WebView2. Kinds 1 and 2 are the
        // renderer exits: one dialog, then a reload. Kind 0 is the whole browser
        // process, which no reload can fix, so the window is rebuilt instead.
        // Every other kind is a subprocess and only worth a log line (B7).
        let process_failed = ProcessFailedEventHandler::create(Box::new(move |_sender, args| {
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND(0);
            if let Some(args) = args.as_ref() {
                let _ = unsafe { args.ProcessFailedKind(&mut kind) };
            }
            log::error!("the webview process failed (kind {})", kind.0);
            match crate::navigation::failure_response(kind.0) {
                crate::navigation::FailureResponse::Ignore => {}
                crate::navigation::FailureResponse::Rebuild => {
                    let rebuild_app = failed_app.clone();
                    let rebuild_label = failed_label.clone();
                    if let Err(error) = failed_app.run_on_main_thread(move || {
                        crate::windowing::rebuild_after_process_failure_for(
                            &rebuild_app,
                            &rebuild_label,
                        );
                    }) {
                        log::warn!("could not queue the rebuild: {error}");
                    }
                }
                crate::navigation::FailureResponse::OfferReload => {
                    let phase = failed_app
                        .state::<AppCore>()
                        .phase_now_for(&failed_label)
                        .unwrap_or(Phase::Destroyed);
                    if reload_dialog_now(phase) {
                        offer_reload(&failed_app, &failed_label);
                    } else {
                        hook_flags()
                            .lock()
                            .expect("hook flags")
                            .reload_owed
                            .insert(failed_label.clone());
                        log::info!("the page failed out of sight, the reload waits for a summon");
                    }
                }
            }
            Ok(())
        }));
        let mut token = 0i64;
        if let Err(error) = unsafe { core.add_ProcessFailed(&process_failed, &mut token) } {
            log::warn!("process failed handler not installed: {error}");
        }

        let download_handler =
            DownloadStartingEventHandler::create(Box::new(move |_sender, args| {
                let Some(args) = args else { return Ok(()) };
                let operation = unsafe { args.DownloadOperation() }.ok();
                let url = download_url(operation.as_ref());
                let disposition = operation.as_ref().and_then(|operation| {
                    read_wide(|path| unsafe { operation.ContentDisposition(path) })
                });
                let default_path = read_wide(|path| unsafe { args.ResultFilePath(path) });
                if let Some(path) = &default_path {
                    log::info!("WebView2 default download path: {path}");
                }
                let suggested = disposition
                    .as_deref()
                    .and_then(name_from_content_disposition)
                    .or_else(|| default_path.as_deref().and_then(suggested_name));
                let name = cleaned_or_default(
                    &suggested
                        .or_else(|| url.as_ref().map(file_name_from_url))
                        .unwrap_or_default(),
                );
                let target = live_target(&download_label, &downloads_dir, &name);
                let wide: Vec<u16> = OsStr::new(&target)
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                if let Err(error) = unsafe { args.SetResultFilePath(PCWSTR(wide.as_ptr())) } {
                    log::warn!("could not set the download target: {error}");
                }
                if let Err(error) = unsafe { args.SetHandled(true) } {
                    log::warn!("could not mark the download handled: {error}");
                }
                log::info!("download starting, saving to {}", target.display());
                crate::downloads::download_started(&download_label);
                notify::toast(
                    &download_app,
                    "Download started",
                    &format!("{name} is downloading to your Downloads folder."),
                );
                tray::set_tooltip(&download_app, &format!("Downloading {name}"));
                if let Some(operation) = operation {
                    watch_download(&download_app, &download_label, &operation, &name, target);
                } else {
                    // Nothing can report this download's end, so it must not hold
                    // the window alive forever.
                    log::warn!("download has no operation to watch, its finish is not logged");
                    crate::downloads::download_finished(&download_label);
                    release(&download_label, &target);
                }
                Ok(())
            }));
        let mut token = 0i64;
        match core.cast::<ICoreWebView2_4>() {
            Ok(core4) => {
                if let Err(error) =
                    unsafe { core4.add_DownloadStarting(&download_handler, &mut token) }
                {
                    log::warn!("download handler not installed: {error}");
                }
            }
            Err(error) => log::warn!("download handler not installed, no core webview 4: {error}"),
        }
    });

    if let Err(error) = result {
        log::warn!("webview hooks not installed, the Tauri fallback stays: {error}");
    }
}

fn install_click_forwarding(core: &ICoreWebView2, oled_black: bool) {
    let script: Vec<u16> = page_script(oled_black)
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let registered =
        AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|error_code, _id| {
            if error_code.is_ok() {
                log::info!("click forwarding script registered for every new document");
            } else {
                log::warn!("click forwarding script not registered: {error_code:?}");
            }
            Ok(())
        }));
    if let Err(error) =
        unsafe { core.AddScriptToExecuteOnDocumentCreated(PCWSTR(script.as_ptr()), &registered) }
    {
        log::warn!("click forwarding script not registered: {error}");
    }

    let executed = ExecuteScriptCompletedHandler::create(Box::new(|error_code, _result| {
        if error_code.is_ok() {
            log::info!("click forwarding script injected into the current page");
        } else {
            log::warn!("click forwarding script not injected: {error_code:?}");
        }
        Ok(())
    }));
    if let Err(error) = unsafe { core.ExecuteScript(PCWSTR(script.as_ptr()), &executed) } {
        log::warn!("click forwarding script not injected: {error}");
    }
}

/// Reads a WebView2 owned wide string and frees it. Every `PWSTR` the API hands
/// back is allocated with `CoTaskMemAlloc`; reading it without freeing leaks
/// once per event, and these events fire for every download and new window.
pub(crate) fn read_wide(
    get: impl FnOnce(&mut PWSTR) -> windows::core::Result<()>,
) -> Option<String> {
    let mut value = PWSTR::null();
    get(&mut value).ok()?;
    if value.is_null() {
        return None;
    }
    let text = unsafe { value.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(value.0 as *const std::ffi::c_void)) };
    text.filter(|text| !text.is_empty())
}

fn download_url(operation: Option<&ICoreWebView2DownloadOperation>) -> Option<Url> {
    let operation = operation?;
    read_wide(|uri| unsafe { operation.Uri(uri) })?.parse().ok()
}

/// Toasts when the download completes or fails. The Tauri finished event no
/// longer exists for these downloads, so the state change carries both.
fn watch_download(
    app: &AppHandle,
    label: &str,
    operation: &ICoreWebView2DownloadOperation,
    name: &str,
    target: PathBuf,
) {
    let app = app.clone();
    let label = label.to_string();
    let name = name.to_string();
    // The handler owns the target and label it is given, so the
    // failed-registration branch below releases its own copies
    // (N8, 1.1.4).
    let reserved = target.clone();
    let handler_label = label.clone();
    let handler = StateChangedEventHandler::create(Box::new(move |sender, _args| {
        let Some(operation) = sender else {
            // The event fired, so this download is over either way. Without the
            // operation its state cannot be read, but the counter and the
            // reservation must not stick (N8, 1.1.4).
            log::warn!("download state changed without an operation, its finish is not logged");
            release(&handler_label, &target);
            crate::downloads::download_finished(&handler_label);
            return Ok(());
        };
        let mut state = COREWEBVIEW2_DOWNLOAD_STATE(0);
        if let Err(error) = unsafe { operation.State(&mut state) } {
            // Same: the end happened, only its kind is unknown (N8, 1.1.4).
            log::warn!("could not read the download state: {error}");
            release(&handler_label, &target);
            crate::downloads::download_finished(&handler_label);
            return Ok(());
        }
        if state.0 == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED.0 {
            log::info!("download finished: {name}");
            release(&handler_label, &target);
            crate::downloads::download_finished(&handler_label);
            notify::toast(
                &app,
                "Download complete",
                &format!("{name} is in your Downloads folder."),
            );
            tray::set_tooltip(&app, &format!("Download complete: {name}"));
            tray::restore_tooltip_after(&app, DOWNLOAD_NOTICE);
            offer_download_dialog(&app, &handler_label, &name);
        } else if state.0 == COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED.0 {
            log::warn!("download failed: {name}");
            release(&handler_label, &target);
            crate::downloads::download_finished(&handler_label);
            notify::toast(&app, "Download failed", &format!("{name} was not saved."));
            tray::set_tooltip(&app, &format!("Download failed: {name}"));
            tray::restore_tooltip_after(&app, DOWNLOAD_NOTICE);
        }
        Ok(())
    }));
    let mut token = 0i64;
    if let Err(error) = unsafe { operation.add_StateChanged(&handler, &mut token) } {
        // Nothing can report this download's end, so it must not hold the
        // window alive or keep its name reserved (N8, 1.1.4).
        log::warn!("download state handler not installed: {error}");
        release(&label, &reserved);
        crate::downloads::download_finished(&label);
    }
}

/// The guaranteed report that a download finished. Windows can refuse a toast,
/// this dialog cannot be refused, so it runs on its own thread, names the file
/// and offers the folder. Silence when the tray option is off or a dialog is
/// already up.
fn offer_download_dialog(app: &AppHandle, label: &str, name: &str) {
    let Some(core) = app.try_state::<AppCore>() else {
        return;
    };
    // The dialog and quiet choices belong to the profile whose
    // window downloaded the file, not to the primary profile.
    let Some(config) = core.config_snapshot_for_label(label) else {
        return;
    };
    if !config.download_complete_dialog || config.notifications_quiet {
        return;
    }
    let folder = core.downloads_dir.to_string_lossy().to_string();
    let app = app.clone();
    let name = name.to_string();
    thread::spawn(move || match dialogs::download_complete(&name, &folder) {
        Some(DownloadAnswer::OpenFolder) => {
            if let Err(error) =
                tauri_plugin_opener::OpenerExt::opener(&app).open_path(folder, None::<&str>)
            {
                log::warn!("could not open the downloads folder: {error}");
            }
        }
        Some(DownloadAnswer::Close) => {}
        None => log::info!("a download dialog is already open, nothing new to show"),
    });
}

/// Name cleaning is shared with the Tauri fallback name logic; test it here so
/// both callers stay honest.
pub fn cleaned_or_default(name: &str) -> String {
    let cleaned = clean_file_name(name);
    if cleaned.is_empty() {
        "download".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn hook_flags_are_isolated_per_window_label() {
        let mut flags = HookFlags::default();
        flags.muse_loaded.insert("profile-work".to_string());
        flags.offline_shown.insert("profile-work".to_string());
        flags.reload_owed.insert("profile-work".to_string());
        flags
            .suspend_on_first_load
            .insert("profile-work".to_string());
        assert!(!flags.muse_loaded.contains("main"));
        assert!(!flags.offline_shown.contains("main"));
        assert!(!flags.reload_owed.contains("main"));
        assert!(!flags.suspend_on_first_load.contains("main"));
        // Rebuilding the primary window resets only its own flags.
        flags.reset_window("main");
        assert!(flags.muse_loaded.contains("profile-work"));
        assert!(flags.reload_owed.contains("profile-work"));
        // Rebuilding the secondary window clears its page flags but
        // keeps an armed suspend retry for the rebuild itself.
        flags.reset_window("profile-work");
        assert!(!flags.muse_loaded.contains("profile-work"));
        assert!(!flags.offline_shown.contains("profile-work"));
        assert!(!flags.reload_owed.contains("profile-work"));
        assert!(flags.suspend_on_first_load.contains("profile-work"));
    }

    #[test]
    fn the_same_uri_inside_the_window_is_a_duplicate() {
        let now = Instant::now();
        assert!(!is_recent_duplicate(None, "https://x/", now));
        assert!(is_recent_duplicate(
            Some(("https://x/", now)),
            "https://x/",
            now
        ));
        assert!(!is_recent_duplicate(
            Some(("https://x/", now)),
            "https://y/",
            now
        ));
    }

    #[test]
    fn the_same_uri_after_the_window_is_new_again() {
        let now = Instant::now();
        let later = now + DEDUPE_WINDOW;
        assert!(!is_recent_duplicate(
            Some(("https://x/", now)),
            "https://x/",
            later
        ));
    }

    #[test]
    fn a_clock_that_went_back_is_not_a_duplicate() {
        let now = Instant::now();
        assert!(!is_recent_duplicate(
            Some(("https://x/", now + DEDUPE_WINDOW)),
            "https://x/",
            now
        ));
    }

    fn hosts_in_script(script: &str, marker: &str) -> Vec<String> {
        let start = script
            .find(marker)
            .expect("the script declares its host list");
        let rest = &script[start + marker.len()..];
        let end = rest.find(']').expect("the host list ends");
        rest[..end]
            .split(',')
            .map(|entry| entry.trim().trim_matches('"').to_string())
            .filter(|entry| !entry.is_empty())
            .collect()
    }

    #[test]
    fn click_script_and_the_rust_muse_hosts_agree_in_both_directions() {
        let script = click_forward_script();
        let mut generated = hosts_in_script(&script, "const museHosts = [");
        let mut rust: Vec<String> = crate::navigation::MUSE_HOSTS
            .iter()
            .map(|host| host.to_string())
            .collect();
        generated.sort();
        rust.sort();
        assert_eq!(
            generated, rust,
            "the injected host list must be generated from the Rust constant"
        );
        for host in &rust {
            assert!(
                script.contains(&format!("\"{host}\"")),
                "the script must keep {host} inside"
            );
        }
        assert!(script.contains("__museExternalLinks"));
        assert!(script.contains("window.open(anchor.href, \"_blank\")"));
        // The partner hosts are deliberately absent: they leave through the same
        // forwarding as any other outside link (B10, 1.1.4).
        for partner in ["facebook.com", "meta.com", "instagram.com"] {
            assert!(
                !crate::navigation::MUSE_HOSTS.contains(&partner),
                "{partner} must not be a muse host"
            );
        }
    }

    #[test]
    fn oled_black_stays_out_of_the_script_unless_switched_on() {
        let off = page_script(false);
        assert!(off.contains("__museExternalLinks"));
        assert!(
            !off.contains("__museOledBlack"),
            "no recolouring script may ship while the switch is off"
        );
        let on = page_script(true);
        assert!(on.contains("__museExternalLinks"));
        assert!(on.contains("__museOledBlack"));
        assert!(on.contains("backgroundColor = \"#000\""));
    }

    #[test]
    fn the_script_decision_matches_the_shell_decision() {
        // Both sides of the parity: whatever the script forwards, the pure
        // decision in navigation.rs also sends to the browser, and the reverse.
        let script = click_forward_script();
        assert!(script.contains("if (!here || !isMuse(here)) return;"));
        for (document, target, forwarded) in [
            ("muse.ai", "https://www.facebook.com/plan", true),
            ("muse.ai", "https://facebook.com/", true),
            ("muse.ai", "https://meta.com/", true),
            ("muse.ai", "https://instagram.com/", true),
            ("muse.ai", "https://github.com/x/y", true),
            ("muse.ai", "https://muse.ai/watch/abc", false),
            ("muse.ai", "https://sub.muse.ai/", false),
            ("www.facebook.com", "https://www.facebook.com/help", false),
            ("www.facebook.com", "https://github.com/x/y", false),
            ("tauri.localhost", "https://github.com/x/y", false),
        ] {
            assert_eq!(
                crate::navigation::click_opens_in_browser(document, &target.parse().unwrap()),
                forwarded,
                "{document} to {target}"
            );
        }
    }

    #[test]
    fn cleaned_names_fall_back_to_download() {
        assert_eq!(cleaned_or_default("clip.mp4"), "clip.mp4");
        assert_eq!(cleaned_or_default("  ..  "), "download");
        assert_eq!(cleaned_or_default("a/b\\c:d"), "abcd");
    }

    #[test]
    fn the_first_load_suspend_retry_covers_hidden_and_minimized_only() {
        // P4: a minimized rebuild gets the same retry as a hidden one, and a
        // summon that landed during the load is never frozen.
        assert!(suspend_retry_applies(Phase::HiddenSuspended));
        assert!(suspend_retry_applies(Phase::Minimized));
        assert!(!suspend_retry_applies(Phase::Visible));
        assert!(!suspend_retry_applies(Phase::Destroying));
        assert!(!suspend_retry_applies(Phase::Destroyed));
    }

    #[test]
    fn the_reload_dialog_waits_while_the_window_is_out_of_sight() {
        // P7: no topmost dialog over other work while Muse is in the tray.
        assert!(reload_dialog_now(Phase::Visible));
        for phase in [
            Phase::Minimized,
            Phase::HiddenSuspended,
            Phase::Destroying,
            Phase::Destroyed,
        ] {
            assert!(!reload_dialog_now(phase), "{phase:?} defers the dialog");
        }
    }
}
