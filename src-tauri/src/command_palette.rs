//! Command palette (issue 78, shell slice).
//!
//! A centered overlay window (`shell-palette`) opened with Ctrl+K
//! inside the main window, or from a compact shell strip. It lists
//! shell owned entries only: profiles, shell actions and settings
//! toggles. Chat search is page owned and lands with the native
//! renderer; nothing here reads, injects into or restyles the hosted
//! page, and the search query never leaves the palette page.
//!
//! The palette page holds no Tauri API access, exactly like the
//! compact shell strips. It renders a catalog built in Rust and
//! sent as JSON, filters it locally, and asks for one entry by id
//! over the cancelled `ruse-shell://action/palette-activate/<id>`
//! navigation. Activation revalidates the id against a freshly
//! built catalog before anything acts, so the page can only ever
//! name an entry the shell itself offered, never a path, a command
//! or config text. Profile names reach the page as JSON and are
//! inserted with `textContent`.
//!
//! Ctrl+K is an in-window accelerator on the main and palette controllers,
//! never a global shortcut, so it cannot steal the combination
//! from other applications. The `command_palette_enabled` config
//! switch, on by default, is the kill switch: while it is off the
//! key handler claims nothing and Ctrl+K reaches the page
//! untouched, which restores the stock keyboard exactly.
//!
//! Cost, stated plainly: the palette is one more WebView2 window
//! while it exists. It is created lazily on first open, hidden on
//! close so reopening is immediate, and closed when the main
//! window is destroyed, so a stock start creates nothing and the
//! memory returns with the page webview.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde::Serialize;
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, Position, Size, Url, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder,
};

use crate::config::Config;
use crate::profiles::{Registry, ACCENT_PRESETS};
use crate::shell_chrome::{self, Action, Rect};
use crate::state::{AppCore, Phase, WINDOW_LABEL};
use crate::{hotkeys, profiles, tray};

pub const PALETTE_LABEL: &str = "shell-palette";

/// One row of the palette. Built in Rust, filtered in the page.
/// `id` is the only thing activation sends back, and it is checked
/// against a fresh catalog before dispatch.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaletteEntry {
    pub id: String,
    pub kind: &'static str,
    pub group: &'static str,
    pub title: String,
    pub subtitle: Option<String>,
    pub keywords: Vec<&'static str>,
    pub shortcut: Option<String>,
    pub accent: Option<String>,
    pub checked: Option<bool>,
    pub enabled: bool,
    pub disabled_reason: Option<String>,
}

impl PaletteEntry {
    fn new(id: String, kind: &'static str, group: &'static str, title: &str) -> Self {
        Self {
            id,
            kind,
            group,
            title: title.to_string(),
            subtitle: None,
            keywords: Vec::new(),
            shortcut: None,
            accent: None,
            checked: None,
            enabled: true,
            disabled_reason: None,
        }
    }
}

/// The JSON the palette page renders from. Field names are
/// camelCase for the page; everything in it is shell owned state.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PaletteState {
    entries: Vec<PaletteEntry>,
    compact_enabled: bool,
    oled_black: bool,
    settings_only: bool,
}

/// Builds the catalog from one registry and config snapshot plus
/// the page navigation state. Pure given its inputs, so the
/// contents are unit testable without a window. It is rebuilt on
/// every open and again at activation; there is no cached catalog
/// to go stale. Group order is fixed: Profiles, Actions, Settings.
pub fn catalog(registry: &Registry, config: &Config, nav: (bool, bool)) -> Vec<PaletteEntry> {
    let mut entries = Vec::new();
    let direct_keys = hotkeys::direct_hotkeys_enabled(config.profile_direct_hotkeys.as_deref());
    for (index, profile) in registry.profiles.iter().enumerate() {
        let position = index + 1;
        let active = profile.id == registry.active_id;
        let mut entry = PaletteEntry::new(
            format!("profile:{}", profile.id),
            "profile",
            "Profiles",
            &profile.name,
        );
        entry.subtitle = Some(
            if active {
                "Active"
            } else {
                "Switching restarts Ruse"
            }
            .to_string(),
        );
        entry.keywords = vec!["profile", "account", "switch"];
        // Only print a shortcut that exists: positions past 9 have
        // none, and the direct keys can be turned off in the config.
        if direct_keys && position <= 9 {
            entry.shortcut = Some(format!("Ctrl+Shift+{position}"));
        }
        // The raw registry accent never reaches CSS. An invalid
        // stored colour falls back to the preset for this position.
        entry.accent = Some(
            profiles::normalize_accent(&profile.accent)
                .unwrap_or_else(|| ACCENT_PRESETS[index % ACCENT_PRESETS.len()].to_string()),
        );
        entries.push(entry);
    }

    let action = |name: &str, title: &str, keywords: Vec<&'static str>| {
        let mut entry = PaletteEntry::new(format!("action:{name}"), "action", "Actions", title);
        entry.keywords = keywords;
        entry
    };
    let mut back = action("back", "Back", vec!["navigation", "previous", "history"]);
    if !nav.0 {
        back.enabled = false;
        back.disabled_reason = Some("Nothing to go back to".to_string());
    }
    entries.push(back);
    let mut forward = action("forward", "Forward", vec!["navigation", "next", "history"]);
    if !nav.1 {
        forward.enabled = false;
        forward.disabled_reason = Some("Nothing to go forward to".to_string());
    }
    entries.push(forward);
    entries.push(action("reload", "Reload", vec!["refresh", "page"]));
    entries.push(action("home", "Home", vec!["start", "muse"]));
    entries.push(action(
        "screenshot",
        "Screenshot to clipboard",
        vec!["capture", "copy", "image"],
    ));
    entries.push(action(
        "downloads",
        "Downloads folder",
        vec!["files", "folder", "open"],
    ));
    entries.push(action("zoom-in", "Zoom in", vec!["bigger", "text"]));
    entries.push(action("zoom-out", "Zoom out", vec!["smaller", "text"]));
    entries.push(action("zoom-reset", "Zoom reset", vec!["100", "default"]));
    entries.push(action(
        "add-profile",
        "Add profile",
        vec!["account", "new", "create"],
    ));
    entries.push(action(
        "new-temporary-chat",
        "New temporary chat",
        vec!["temporary", "disposable", "window", "new"],
    ));
    entries.push(action(
        "convert-temporary-chat",
        "Keep temporary window data",
        vec!["temporary", "save", "keep", "convert"],
    ));
    // Pin rows mean nothing while compact mode is off, so they are
    // only offered while it is on.
    if config.experimental_compact_shell {
        let mut pin_left = action("pin-left", "Pin sidebar", vec!["compact", "left", "panel"]);
        pin_left.checked =
            Some(config.compact_left_mode == crate::config::CompactLeftMode::Expanded);
        entries.push(pin_left);
        let mut pin_right = action(
            "pin-right",
            "Pin inspector",
            vec!["compact", "right", "panel"],
        );
        pin_right.checked = Some(config.compact_right_pinned);
        entries.push(pin_right);
    }

    // Settings toggles dispatch through the tray menu handler, so
    // the config file, the tray check marks and this list cannot
    // drift apart. Config file only settings are not rows here.
    let setting = |name: &str, title: &str, checked: bool, keywords: Vec<&'static str>| {
        let mut entry = PaletteEntry::new(format!("setting:{name}"), "setting", "Settings", title);
        entry.checked = Some(checked);
        entry.subtitle = Some((if checked { "On" } else { "Off" }).to_string());
        entry.keywords = keywords;
        entry
    };
    entries.push(setting(
        "oled-black",
        "OLED black (next window launch)",
        config.oled_black,
        vec!["appearance", "dark", "background"],
    ));
    entries.push(setting(
        "always-on-top",
        "Always on top",
        config.always_on_top,
        vec!["window", "above"],
    ));
    entries.push(setting(
        "quiet-notifications",
        "Quiet notifications",
        config.notifications_quiet,
        vec!["mute", "toast", "profile"],
    ));
    entries.push(setting(
        "download-dialog",
        "Download completion dialog",
        config.download_complete_dialog,
        vec!["downloads", "finished"],
    ));
    entries.push(setting(
        "update-checks",
        "Automatic update checks",
        config.update_check_enabled,
        vec!["updates", "version"],
    ));
    entries.push(setting(
        "destroy-when-hidden",
        "Destroy window when hidden",
        config.destroy_enabled,
        vec!["memory", "tray", "threshold"],
    ));
    entries.push(setting(
        "start-with-windows",
        "Start with Windows",
        config.start_with_windows,
        vec!["sign in", "autostart", "login"],
    ));
    let mut delay = PaletteEntry::new(
        "setting:destroy-delay".to_string(),
        "setting",
        "Settings",
        "Hidden-window memory recovery delay",
    );
    delay.subtitle = Some(format!(
        "{} min · current profile",
        config.hidden_threshold_minutes
    ));
    delay.keywords = vec!["destroy", "timer", "ram", "memory"];
    entries.push(delay);
    let mut border = PaletteEntry::new(
        "setting:window-border".to_string(),
        "setting",
        "Settings",
        "Native window border",
    );
    border.subtitle = Some(config.window_border.clone());
    border.keywords = vec![
        "border",
        "outline",
        "accent",
        "appearance",
        "color",
        "theme",
    ];
    entries.push(border);
    if let Some(active) = profiles::active_profile(registry) {
        let mut rename = PaletteEntry::new(
            "setting:rename-profile".to_string(),
            "setting",
            "Settings",
            "Rename current profile",
        );
        rename.subtitle = Some(active.name.clone());
        rename.keywords = vec!["account", "muse", "name"];
        entries.push(rename);
        let mut accent = PaletteEntry::new(
            "setting:profile-accent".to_string(),
            "setting",
            "Settings",
            "Change current profile accent",
        );
        accent.subtitle = profiles::normalize_accent(&active.accent);
        accent.keywords = vec!["account", "muse", "colour", "color", "theme"];
        entries.push(accent);
    }
    entries.push(setting(
        "compact-shell",
        "Compact shell",
        config.experimental_compact_shell,
        vec!["experimental", "strips", "sidebar", "inspector"],
    ));
    entries
}

/// Whether a bridge entry id names an entry in this catalog. The
/// dispatch-time check: a stale or hand-crafted navigation cannot
/// act on an entry the shell is not offering right now.
pub fn catalog_contains(entries: &[PaletteEntry], entry_id: &str) -> bool {
    entries.iter().any(|entry| entry.id == entry_id)
}

const VK_K: u32 = 0x4B;

/// Ctrl+K exactly: no Shift, and no Alt, because AltGr arrives as
/// Ctrl plus Alt on many layouts and belongs to the page. This is
/// the same rule the profile and compact keys follow.
pub fn is_palette_key(virtual_key: u32, ctrl: bool, shift: bool, alt: bool) -> bool {
    virtual_key == VK_K && ctrl && !shift && !alt
}

/// Where the palette sits over a main window inner rectangle:
/// centered, near the top, never past the inner rect, and never
/// resizing the page webview. At the 200 by 120 minimum this is
/// 168 by 88, room for the input and one scrolling row, with Esc
/// and the arrows still working.
pub fn palette_rect(inner_x: f64, inner_y: f64, inner_width: f64, inner_height: f64) -> Rect {
    let width = (inner_width - 32.0)
        .clamp(44.0, 540.0)
        .min(inner_width.max(1.0));
    let height = (inner_height - 32.0)
        .clamp(88.0, 480.0)
        .min(inner_height.max(1.0));
    let x = inner_x + ((inner_width - width) / 2.0).max(0.0);
    let top = (inner_height * 0.12).max(24.0);
    let y = inner_y + top.min((inner_height - height).max(0.0));
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Live palette state. The window itself is the expensive part and
/// is created lazily; this struct is only flags and the label of
/// the window focus returns to on close.
pub struct CommandPalette {
    open: AtomicBool,
    creating: AtomicBool,
    settings_only: AtomicBool,
    return_focus: Mutex<Option<String>>,
}

impl CommandPalette {
    fn set_return_focus(&self, label: &str) {
        if let Ok(mut value) = self.return_focus.lock() {
            *value = Some(label.to_string());
        }
    }

    fn take_return_focus(&self) -> Option<String> {
        self.return_focus.lock().ok().and_then(|mut v| v.take())
    }
}

/// Registers the palette state. Called once during setup; no
/// window is created here, so a stock start stays a stock start.
pub fn install(app: &AppHandle) {
    app.manage(CommandPalette {
        open: AtomicBool::new(false),
        creating: AtomicBool::new(false),
        settings_only: AtomicBool::new(false),
        return_focus: Mutex::new(None),
    });
}

fn is_open(app: &AppHandle) -> bool {
    match app.try_state::<CommandPalette>() {
        Some(palette) => palette.open.load(Ordering::SeqCst),
        None => false,
    }
}

fn state_script(app: &AppHandle) -> String {
    let core = app.state::<AppCore>();
    let config = core.config_snapshot();
    let state = PaletteState {
        entries: catalog(
            &core.registry_snapshot(),
            &config,
            shell_chrome::navigation_state(app),
        ),
        compact_enabled: config.experimental_compact_shell,
        oled_black: config.oled_black,
        settings_only: app
            .try_state::<CommandPalette>()
            .map(|palette| palette.settings_only.load(Ordering::SeqCst))
            .unwrap_or(false),
    };
    let json = serde_json::to_string(&state).unwrap_or_else(|_| {
        "{\"entries\":[],\"compactEnabled\":false,\"oledBlack\":false}".to_string()
    });
    format!("window.__RUSE_PALETTE__ = {json};")
}

/// Installs Ctrl+K on the primary window's controller. While
/// disabled, the page keeps the key. The palette overlays the
/// primary window only (issue #7, gate 2b), so on any other
/// window nothing is installed and that page keeps Ctrl+K. The
/// focused palette has its own controller, so it also needs a
/// native handler to catch WebView2 accelerators.
pub fn install_keys(window: &WebviewWindow, app: &AppHandle) {
    if !app.state::<AppCore>().is_primary_label(window.label()) {
        return;
    }
    install_palette_key(window, app, false);
}

fn install_palette_key(window: &WebviewWindow, app: &AppHandle, dismiss_only: bool) {
    let handle = app.clone();
    let label = window.label().to_string();
    crate::webview_windows::install_key_handler(window, "command palette", move |press| {
        if !is_palette_key(press.virtual_key, press.ctrl, press.shift, press.alt) {
            return false;
        }
        if !dismiss_only
            && !handle
                .state::<AppCore>()
                .config_snapshot_for_label(&label)
                .is_some_and(|config| config.command_palette_enabled)
        {
            return false;
        }
        // Consume repeats on both windows: holding K must not close
        // the newly focused palette or reopen it after focus returns.
        if !press.repeat {
            let app = handle.clone();
            let label = label.clone();
            // Leave the accelerator callback before moving focus or
            // calling the WebView2 controller.
            if let Err(error) = handle.run_on_main_thread(move || {
                if dismiss_only {
                    close(&app);
                } else {
                    toggle(&app, &label);
                }
            }) {
                log::warn!("could not queue the command palette shortcut: {error}");
            }
        }
        true
    });
}

/// Opens the palette, or closes it if it is already open. The
/// caller names the window focus should return to: the main window
/// for Ctrl+K, a strip label for the strip key path.
pub fn toggle(app: &AppHandle, from_label: &str) {
    if is_open(app) {
        close(app);
    } else {
        open(app, from_label);
    }
}

/// The strip key path: Ctrl+K while a compact strip has focus.
/// Focus returns to that strip, or to the main window if neither
/// strip reports focus.
fn focused_shell_label(app: &AppHandle) -> &'static str {
    [shell_chrome::LEFT_LABEL, shell_chrome::RIGHT_LABEL]
        .into_iter()
        .find(|label| {
            app.get_webview_window(label)
                .and_then(|window| window.is_focused().ok())
                .unwrap_or(false)
        })
        .unwrap_or(WINDOW_LABEL)
}

pub fn toggle_from_shell(app: &AppHandle) {
    toggle(app, focused_shell_label(app));
}

/// The visible settings button opens the existing catalog directly filtered
/// to Settings, sharing its window, storage and dispatch path.
pub fn open_settings_from_shell(app: &AppHandle) {
    open_with_mode(app, focused_shell_label(app), true);
}

pub fn open(app: &AppHandle, from_label: &str) {
    open_with_mode(app, from_label, false);
}

fn open_with_mode(app: &AppHandle, from_label: &str, settings_only: bool) {
    let Some(palette) = app.try_state::<CommandPalette>() else {
        return;
    };
    let config = app.state::<AppCore>().config_snapshot();
    if !config.command_palette_enabled {
        return;
    }
    let Some(main) = app.get_webview_window(WINDOW_LABEL) else {
        return;
    };
    let visible = main.is_visible().unwrap_or(false) && !main.is_minimized().unwrap_or(false);
    if app.state::<AppCore>().phase_now() != Phase::Visible || !visible {
        return;
    }
    palette.set_return_focus(from_label);
    palette.settings_only.store(settings_only, Ordering::SeqCst);
    if app.get_webview_window(PALETTE_LABEL).is_some() {
        show(app, &main);
        return;
    }
    // Creation is deferred to the main thread, and the flag keeps
    // a burst of key presses from queueing it twice.
    if palette.creating.swap(true, Ordering::SeqCst) {
        return;
    }
    let handle = app.clone();
    let from_label = from_label.to_string();
    let queued = app.run_on_main_thread(move || {
        if let Err(error) = create_window(&handle) {
            log::warn!("could not create the command palette: {error}");
        }
        if let Some(palette) = handle.try_state::<CommandPalette>() {
            palette.creating.store(false, Ordering::SeqCst);
        }
        open_with_mode(&handle, &from_label, settings_only);
    });
    if let Err(error) = queued {
        palette.creating.store(false, Ordering::SeqCst);
        log::warn!("could not queue command palette creation: {error}");
    }
}

fn create_window(app: &AppHandle) -> tauri::Result<()> {
    let Some(main) = app.get_webview_window(WINDOW_LABEL) else {
        return Ok(());
    };
    if app.get_webview_window(PALETTE_LABEL).is_some() {
        return Ok(());
    }
    let handle = app.clone();
    // The same shared data directory and reduced browser arguments
    // as the compact strips: one small shell profile, no GPU
    // process, and the page profile and its sign-in untouched.
    let data_directory = app
        .path()
        .app_local_data_dir()?
        .join("shell-chrome-webview2");
    let builder = WebviewWindowBuilder::new(
        app,
        PALETTE_LABEL,
        WebviewUrl::App("command-palette.html".into()),
    )
    .title("Ruse command palette")
    .inner_size(540.0, 480.0)
    .decorations(false)
    .resizable(false)
    .skip_taskbar(true)
    .focused(false)
    .visible(false)
    .shadow(false)
    .always_on_top(app.state::<AppCore>().config_snapshot().always_on_top)
    .parent(&main)?
    .data_directory(data_directory)
    .additional_browser_args(
        "--disable-gpu --renderer-process-limit=1 \
         --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,\
         SpareRendererForSitePerProcess,BackForwardCache",
    )
    .disable_drag_drop_handler()
    .initialization_script(state_script(app))
    .on_navigation(move |url| {
        // The one bridge out of the palette page, the same as the
        // strips: a fixed action name or a validated entry id in a
        // cancelled navigation. Anything else is refused, so the
        // palette can never become a browser.
        if let Some(request) = shell_chrome::parse_shell_url(url) {
            shell_chrome::handle_shell_request(&handle, request);
        } else if !is_palette_page(url) {
            log::info!("command palette navigation refused");
        }
        is_palette_page(url)
    });
    let window = builder.build()?;
    crate::webview_windows::round_palette_window(&window);
    install_palette_key(&window, app, true);
    log::info!("command palette window created");
    Ok(())
}

/// The palette page itself, served from the app assets. The
/// initial load and nothing else may proceed.
fn is_palette_page(url: &Url) -> bool {
    matches!(
        (url.scheme(), url.host_str()),
        ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost"))
    ) && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/command-palette.html"
}

fn place(app: &AppHandle, main: &WebviewWindow) -> Option<WebviewWindow> {
    let window = app.get_webview_window(PALETTE_LABEL)?;
    let scale = main.scale_factor().unwrap_or(1.0);
    let position = main.inner_position().ok()?.to_logical::<f64>(scale);
    let size = main.inner_size().ok()?.to_logical::<f64>(scale);
    let rect = palette_rect(position.x, position.y, size.width, size.height);
    if let Err(error) = window.set_position(Position::Logical(LogicalPosition::new(rect.x, rect.y)))
    {
        log::warn!("could not place the command palette: {error}");
    }
    if let Err(error) = window.set_size(Size::Logical(LogicalSize::new(rect.width, rect.height))) {
        log::warn!("could not size the command palette: {error}");
    }
    Some(window)
}

fn show(app: &AppHandle, main: &WebviewWindow) {
    let Some(window) = place(app, main) else {
        return;
    };
    // Fresh catalog and a reset query on every open, so profiles,
    // settings and navigation state are never stale.
    let script = format!(
        "{} window.__rusePaletteRender && window.__rusePaletteRender(true);",
        state_script(app)
    );
    if let Err(error) = window.eval(&script) {
        log::debug!("could not refresh the command palette: {error}");
    }
    if let Some(palette) = app.try_state::<CommandPalette>() {
        palette.open.store(true, Ordering::SeqCst);
    }
    if let Err(error) = window.show() {
        log::warn!("could not show the command palette: {error}");
        return;
    }
    if let Err(error) = window.set_focus() {
        log::warn!("could not focus the command palette: {error}");
    }
}

/// Hides the palette and returns focus to the window that opened
/// it. Focus return is at window granularity: the shell cannot
/// name the focused element inside the hosted page without
/// injecting into it. A second close is a no-op, so a blur event
/// trailing an activation cannot steal focus back.
pub fn close(app: &AppHandle) {
    let Some(palette) = app.try_state::<CommandPalette>() else {
        return;
    };
    if !palette.open.swap(false, Ordering::SeqCst) {
        return;
    }
    if let Some(window) = app.get_webview_window(PALETTE_LABEL) {
        let _ = window.hide();
    }
    let label = palette
        .take_return_focus()
        .unwrap_or_else(|| WINDOW_LABEL.to_string());
    if label == WINDOW_LABEL {
        shell_chrome::focus_main(app);
    } else if let Some(window) = app.get_webview_window(&label) {
        let _ = window.set_focus();
    } else {
        shell_chrome::focus_main(app);
    }
}

/// Hides the palette without touching focus, for the main window
/// hiding, minimizing or being destroyed under it.
pub fn hide(app: &AppHandle) {
    if let Some(palette) = app.try_state::<CommandPalette>() {
        palette.open.store(false, Ordering::SeqCst);
        drop(palette.take_return_focus());
    }
    if let Some(window) = app.get_webview_window(PALETTE_LABEL) {
        let _ = window.hide();
    }
}

/// Closes the palette window outright. The main window is being
/// destroyed, so the palette memory returns with the page webview
/// instead of lingering as a hidden overlay.
pub fn close_window(app: &AppHandle) {
    hide(app);
    if let Some(window) = app.get_webview_window(PALETTE_LABEL) {
        if let Err(error) = window.close() {
            log::warn!("could not close the command palette: {error}");
        }
    }
}

/// Keeps an open palette over the main window: repositioned on
/// move and resize, hidden with the main window. Called from the
/// same window event sites that sync the compact strips. It never
/// resizes the page webview, so there is no chat reflow.
pub fn sync(app: &AppHandle) {
    if !is_open(app) {
        return;
    }
    let Some(main) = app.get_webview_window(WINDOW_LABEL) else {
        hide(app);
        return;
    };
    let visible = main.is_visible().unwrap_or(false) && !main.is_minimized().unwrap_or(false);
    if app.state::<AppCore>().phase_now() != Phase::Visible || !visible {
        hide(app);
        return;
    }
    let _ = place(app, &main);
}

/// The main window took focus while the palette is open: the user
/// clicked the page, so the palette dismisses without a focus
/// fight. Opening and closing set the open flag before focus
/// moves, so this only fires for an outside click.
pub fn on_main_focused(app: &AppHandle) {
    if is_open(app) {
        hide(app);
    }
}

/// Activates one entry by id. The id is revalidated against a
/// fresh catalog, and a disabled entry refuses. The palette hides
/// and focus returns before dispatch, so a profile switch
/// confirmation is never parented to a hidden palette window.
pub fn activate(app: &AppHandle, entry_id: &str) -> bool {
    let core = app.state::<AppCore>();
    let config = core.config_snapshot();
    let registry = core.registry_snapshot();
    let entries = catalog(&registry, &config, shell_chrome::navigation_state(app));
    let Some(entry) = entries.iter().find(|entry| entry.id == entry_id) else {
        log::warn!("palette activation refused: no such entry");
        return false;
    };
    if !entry.enabled {
        log::info!("palette activation refused: entry is disabled");
        return false;
    }
    close(app);
    if let Some(profile_id) = entry_id.strip_prefix("profile:") {
        // The active profile just closes the palette. Any other
        // profile switches through the tray path, including its
        // draft confirmation and restart.
        if profile_id != registry.active_id {
            tray::switch_profile(app, profile_id);
        }
        return true;
    }
    match entry_id {
        "action:back" => shell_chrome::run_action(app, Action::Back),
        "action:forward" => shell_chrome::run_action(app, Action::Forward),
        "action:reload" => shell_chrome::run_action(app, Action::Reload),
        "action:home" => shell_chrome::run_action(app, Action::Home),
        "action:screenshot" => shell_chrome::run_action(app, Action::Screenshot),
        "action:downloads" => shell_chrome::run_action(app, Action::Downloads),
        "action:zoom-in" => shell_chrome::run_action(app, Action::ZoomIn),
        "action:zoom-out" => shell_chrome::run_action(app, Action::ZoomOut),
        "action:zoom-reset" => shell_chrome::run_action(app, Action::ZoomReset),
        "action:add-profile" => tray::new_profile_flow(app.clone()),
        "action:new-temporary-chat" => {
            let _ = crate::windowing::create_temporary_chat_window(app);
        }
        "action:convert-temporary-chat" => {
            crate::windowing::convert_temporary_chat(app);
        }
        "action:pin-left" => shell_chrome::run_action(app, Action::PinLeft),
        "action:pin-right" => shell_chrome::run_action(app, Action::PinRight),
        "setting:oled-black" => {
            crate::windowing::change_config(app, |config| {
                config.oled_black = !config.oled_black;
            });
        }
        "setting:compact-shell" => {
            shell_chrome::set_compact_enabled(app, !config.experimental_compact_shell)
        }
        // The remaining settings are tray toggles; dispatching the
        // tray menu id keeps config, check marks and side effects
        // on the one reviewed path.
        "setting:always-on-top" => tray::on_menu(app, "always-on-top"),
        "setting:quiet-notifications" => tray::on_menu(app, "notifications-quiet"),
        "setting:download-dialog" => tray::on_menu(app, "download-dialog"),
        "setting:update-checks" => tray::on_menu(app, "check-updates-auto"),
        "setting:destroy-when-hidden" => tray::on_menu(app, "destroy-enabled"),
        "setting:destroy-delay" => tray::edit_destroy_delay(app.clone()),
        "setting:window-border" => tray::edit_window_border(app.clone()),
        "setting:rename-profile" => {
            tray::rename_profile_flow(app.clone(), registry.active_id.clone())
        }
        "setting:profile-accent" => {
            tray::custom_accent_flow(app.clone(), registry.active_id.clone())
        }
        "setting:start-with-windows" => tray::on_menu(app, "start-with-windows"),
        _ => {
            log::warn!("palette activation refused: entry has no dispatch");
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::Profile;

    fn registry_with(names: &[(&str, &str, &str)], active: &str) -> Registry {
        Registry {
            version: 1,
            active_id: active.to_string(),
            profiles: names
                .iter()
                .map(|(id, name, accent)| Profile {
                    id: id.to_string(),
                    name: name.to_string(),
                    accent: accent.to_string(),
                    ..Profile::default()
                })
                .collect(),
        }
    }

    #[test]
    fn palette_key_is_ctrl_k_exactly() {
        assert!(is_palette_key(VK_K, true, false, false));
        assert!(!is_palette_key(VK_K, false, false, false));
        assert!(!is_palette_key(VK_K, true, true, false));
        // AltGr arrives as Ctrl plus Alt and is never ours.
        assert!(!is_palette_key(VK_K, true, false, true));
        assert!(!is_palette_key(0x4A, true, false, false));
    }

    #[test]
    fn palette_rect_centers_and_clamps() {
        let rect = palette_rect(100.0, 50.0, 1400.0, 900.0);
        assert_eq!(rect.width, 540.0);
        assert_eq!(rect.height, 480.0);
        assert_eq!(rect.x, 100.0 + 430.0);
        assert_eq!(rect.y, 50.0 + 108.0);
        // The 200 by 120 minimum: input plus one scrolling row,
        // still inside the window.
        let rect = palette_rect(0.0, 0.0, 200.0, 120.0);
        assert_eq!(rect.width, 168.0);
        assert_eq!(rect.height, 88.0);
        assert_eq!(rect.x, 16.0);
        assert!(rect.y + rect.height <= 120.0);
        // A short window clamps the top instead of overflowing.
        let rect = palette_rect(10.0, 20.0, 800.0, 300.0);
        assert!(rect.y >= 20.0);
        assert!(rect.y + rect.height <= 320.0);
        assert!(rect.x >= 10.0);
        assert!(rect.x + rect.width <= 810.0);
    }

    #[test]
    fn catalog_lists_profiles_actions_and_settings_in_order() {
        let registry = registry_with(
            &[
                ("default", "Default", "#4cc2ff"),
                ("work", "Work", "not-a-colour"),
            ],
            "default",
        );
        let config = Config::default();
        let entries = catalog(&registry, &config, (false, true));
        let groups: Vec<&str> = entries.iter().map(|entry| entry.group).collect();
        assert_eq!(groups.first(), Some(&"Profiles"));
        assert!(groups.windows(2).all(|pair| {
            let rank = |group: &str| match group {
                "Profiles" => 0,
                "Actions" => 1,
                _ => 2,
            };
            rank(pair[0]) <= rank(pair[1])
        }));
        let find = |id: &str| entries.iter().find(|entry| entry.id == id).expect(id);
        assert_eq!(find("profile:default").subtitle.as_deref(), Some("Active"));
        assert_eq!(
            find("profile:work").subtitle.as_deref(),
            Some("Switching restarts Ruse")
        );
        assert_eq!(
            find("profile:work").shortcut.as_deref(),
            Some("Ctrl+Shift+2")
        );
        // An invalid stored accent falls back to the position
        // preset; the raw registry text never reaches the page.
        assert_eq!(
            find("profile:work").accent.as_deref(),
            Some(ACCENT_PRESETS[1])
        );
        // Back with no history is a disabled row with a reason,
        // not a dead row. Forward with history is live.
        assert!(!find("action:back").enabled);
        assert_eq!(
            find("action:back").disabled_reason.as_deref(),
            Some("Nothing to go back to")
        );
        assert!(find("action:forward").enabled);
        // Pin rows only exist while compact mode is on.
        assert!(!catalog_contains(&entries, "action:pin-left"));
        // Settings carry their current state.
        assert_eq!(
            find("setting:destroy-delay").subtitle.as_deref(),
            Some("30 min · current profile")
        );
        assert_eq!(
            find("setting:rename-profile").subtitle.as_deref(),
            Some("Default")
        );
        assert_eq!(
            find("setting:profile-accent").subtitle.as_deref(),
            Some("#4cc2ff")
        );
        assert_eq!(
            find("setting:window-border").subtitle.as_deref(),
            Some("system")
        );
        assert_eq!(find("setting:window-border").checked, None);
        assert_eq!(find("setting:destroy-delay").checked, None);
        assert_eq!(find("setting:oled-black").checked, Some(true));
        assert_eq!(find("setting:always-on-top").checked, Some(false));
        assert_eq!(find("setting:update-checks").checked, Some(true));
        assert_eq!(find("setting:compact-shell").checked, Some(false));
        // No chat rows are faked; temporary chat rows are now wired.
        assert!(!entries.iter().any(|entry| entry.kind == "chat"));
        assert!(!catalog_contains(&entries, "action:new-side-chat"));
        assert!(catalog_contains(&entries, "action:new-temporary-chat"));
        assert!(catalog_contains(&entries, "action:convert-temporary-chat"));
    }

    #[test]
    fn catalog_shortcuts_follow_the_direct_key_switch() {
        let registry = registry_with(&[("default", "Default", "#4cc2ff")], "default");
        let config = Config {
            profile_direct_hotkeys: Some("off".to_string()),
            ..Config::default()
        };
        let entries = catalog(&registry, &config, (true, true));
        assert_eq!(entries[0].shortcut, None);
    }

    #[test]
    fn catalog_pin_rows_appear_with_compact_mode() {
        let registry = registry_with(&[("default", "Default", "#4cc2ff")], "default");
        let config = Config {
            experimental_compact_shell: true,
            compact_right_pinned: true,
            ..Config::default()
        };
        let entries = catalog(&registry, &config, (true, true));
        let pin_right = entries
            .iter()
            .find(|entry| entry.id == "action:pin-right")
            .expect("pin inspector row");
        assert_eq!(pin_right.checked, Some(true));
        let compact = entries
            .iter()
            .find(|entry| entry.id == "setting:compact-shell")
            .expect("compact shell row");
        assert_eq!(compact.checked, Some(true));
    }
}

#[cfg(test)]
mod bundled_navigation_tests {
    use super::*;

    #[test]
    fn only_exact_bundled_page_is_allowed() {
        for url in [
            "tauri://localhost/command-palette.html",
            "http://tauri.localhost/command-palette.html",
        ] {
            assert!(is_palette_page(&Url::parse(url).unwrap()));
        }
        for url in [
            "tauri://other/command-palette.html",
            "tauri://localhost/other/command-palette.html",
            "http://localhost:8080/command-palette.html",
            "http://tauri.localhost:8080/command-palette.html",
        ] {
            assert!(!is_palette_page(&Url::parse(url).unwrap()));
        }
    }
}
