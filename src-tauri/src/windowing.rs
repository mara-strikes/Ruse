use std::thread;
use std::time::{Duration, Instant};

use tauri::{
    AppHandle, Manager, RunEvent, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Window,
    WindowEvent,
};

use crate::config::{self, Config, WindowState};
use crate::state::{
    rebuild_target, Action, AppCore, Event, Paths, Phase, RebuildTarget, AUTOSTART_ARG, START_URL,
};
use crate::{
    command_palette, downloads, hotkeys, logging, navigation, notify, permissions, profiles,
    screenshot, shell_chrome, tray, webview_hooks, zoom,
};

/// The browser arguments every window is built with. Any argument string
/// replaces Wry's own default, so Wry's default disable-features list (the
/// ms* entries) is repeated here in full, extended with switches of our own:
/// the renderer process limit, which caps the extra renderers site isolation
/// spawns for the sign in hosts (steady chat already runs in one renderer),
/// SpareRendererForSitePerProcess off, because this shell never navigates
/// cross site in the window, so a warm spare renderer is pure waste, and
/// BackForwardCache off, because frozen copies of navigated away pages are
/// memory this window does not need to keep.
const BROWSER_ARGS: &str =
    "--renderer-process-limit=1 --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,SpareRendererForSitePerProcess,BackForwardCache";

pub fn setup(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let local = app.path().app_local_data_dir()?;
    std::fs::create_dir_all(&local)?;
    // Startup recovery for temporary chats (issue #77): a quit, crash
    // or kill while a temporary chat was open never ran its Destroyed
    // handler, so its folder survived. This runs before any temporary
    // slot can register in this process, and the single instance
    // plugin (registered first in main) keeps a second launch from
    // running setup while another instance holds a live temporary
    // chat, so no folder removed here can belong to a live window.
    let recovered = recover_orphaned_temporary_chats(&local, &[]);
    if recovered > 0 {
        log::info!("removed {recovered} orphaned temporary chat folder(s) at startup");
    }
    let log_dir = local.join("logs");
    // main() has already pointed the logger at the per-user log directory. Init
    // again now that the folder certainly exists; the same folder is used, so
    // the start up lines and the setup lines are one file.
    logging::init(&log_dir);

    // Profile registry first: it decides which config file and WebView2
    // directories this start uses. A missing registry seeds the default
    // profile, which resolves to the legacy root paths exactly, so an
    // upgraded install moves and copies nothing.
    let mut registry = profiles::load_or_migrate(&local);
    let active_id = registry.active_id.clone();
    if let Some(active) = registry.profiles.iter_mut().find(|p| p.id == active_id) {
        active.last_used = profiles::now();
    }
    if let Err(error) = profiles::save(&local, &registry) {
        log::warn!("could not write the profile registry: {error}");
    }
    let profile_paths = profiles::resolve_paths(&local, &active_id);
    if let Some(profile_dir) = profile_paths.config_file.parent() {
        if let Err(error) = std::fs::create_dir_all(profile_dir) {
            log::warn!("could not create the profile folder: {error}");
        }
    }
    log::info!("active profile: {active_id}");

    let config_file = profile_paths.config_file.clone();
    let config = config::load(&config_file);
    if !config_file.exists() {
        if let Err(error) = config::save(&config_file, &config) {
            log::warn!("could not write the default config: {error}");
        }
    }

    let gpu_profile = &profile_paths.webview_gpu_off;
    if !config.gpu_acceleration {
        log::info!(
            "gpu acceleration off, separate profile at {}",
            gpu_profile.display()
        );
        if needs_gpu_sign_in_notice(config.gpu_acceleration, gpu_profile.exists()) {
            notify::toast(
                app,
                "Ruse: GPU acceleration is off",
                "This mode keeps its own profile, so sign in to muse.ai once here.",
            );
        }
    }

    let downloads_dir = app
        .path()
        .download_dir()
        .unwrap_or_else(|_| local.join("Downloads"));
    if let Err(error) = std::fs::create_dir_all(&downloads_dir) {
        log::warn!("could not create the downloads folder: {error}");
    }

    let started_by_windows = std::env::args().any(|argument| argument == AUTOSTART_ARG);

    // The primary window slot carries the active profile's paths,
    // config and state. It is the only slot today; a second profile
    // window gets its own slot, label, paths and config, loaded from
    // its own config file, from the same registry (issue #7).
    let primary_label = crate::windows::label_for_profile(&active_id, true)
        .expect("the primary label always resolves");
    let core = AppCore::new(
        Paths {
            registry_file: local.join("profiles.json"),
            root: local,
        },
        downloads_dir,
        registry,
        crate::windows::WindowSlot::new(
            active_id,
            primary_label,
            profile_paths,
            config.clone(),
            if started_by_windows {
                Phase::Destroyed
            } else {
                Phase::Visible
            },
            false,
        ),
    );
    app.manage(core);

    let registered = hotkeys::register(app);
    app.manage(registered);
    tray::build(app)?;
    shell_chrome::install(app);
    command_palette::install(app);

    // After the tray exists: the tick in the menu is set here from what Windows
    // really has, and before the tray is built the write is silently dropped
    // (N4).
    sync_autostart(app, &config);
    if started_by_windows {
        log::info!("started by Windows, staying in the tray until summoned");
    } else if let Err(error) = create_window(app) {
        log::error!("could not create the window: {error}");
    }

    start_threshold_watch(app.clone());
    // The memory line refreshes on menu open and on a slow timer only.
    crate::ram::start_watch(app.clone());
    Ok(())
}

/// The GPU-off mode keeps its own WebView2 profile, so the first start in that
/// mode begins signed out. That is worth one toast, once.
pub fn needs_gpu_sign_in_notice(gpu_acceleration: bool, profile_exists: bool) -> bool {
    !gpu_acceleration && !profile_exists
}

fn sync_autostart(app: &AppHandle, config: &Config) {
    use tauri_plugin_autostart::ManagerExt;
    match app.autolaunch().is_enabled() {
        Ok(enabled) if enabled == config.start_with_windows => {}
        Ok(enabled) => {
            let result = if config.start_with_windows {
                app.autolaunch().enable()
            } else {
                app.autolaunch().disable()
            };
            match result {
                Ok(()) => log::info!(
                    "start with windows aligned to the config: {} (was {enabled})",
                    config.start_with_windows
                ),
                Err(error) => log::warn!(
                    "could not align start with windows to {}: {error}",
                    config.start_with_windows
                ),
            }
        }
        Err(error) => log::warn!("could not read the autostart state: {error}"),
    }
    // Whatever happened above, the menu shows what Windows actually has. A
    // failed enable must not leave a tick on an entry that does not exist
    // (B13).
    if let Ok(actual) = app.autolaunch().is_enabled() {
        crate::tray::sync_start_with_windows(app, actual);
    }
}

/// Applies the always-on-top choice to the live window, if one exists.
/// Recreated windows pick the persisted value up in the builder, so this
/// only covers the immediate toggle. Focus is not touched.
pub fn apply_always_on_top(app: &AppHandle, wanted: bool) {
    // Tray-driven, so it means the primary window. The tray
    // toggles stay primary-addressed in gate 4; only the summon
    // rule and the profile rows are per window.
    let label = app.state::<AppCore>().primary_label();
    if let Some(window) = app.get_webview_window(&label) {
        if let Err(error) = window.set_always_on_top(wanted) {
            log::warn!("could not set always on top to {wanted}: {error}");
        }
    }
}

/// Repaints the live window frame from the current config and active
/// profile accent, after an accent change that needs no restart.
pub fn repaint_window_frame(app: &AppHandle) {
    // Tray-driven, so it means the primary window, whose accent
    // the tray edits. A secondary window keeps the frame it was
    // built with until it is rebuilt.
    let label = app.state::<AppCore>().primary_label();
    let Some(window) = app.get_webview_window(&label) else {
        return;
    };
    let core = app.state::<AppCore>();
    let registry = core.registry_snapshot();
    let config = core.config_snapshot();
    let border = profiles::native_frame_border_color(
        &config.window_border,
        profiles::active_profile(&registry),
    );
    crate::webview_windows::paint_window_frame(&window, config.oled_black, border);
}

pub fn create_window(app: &AppHandle) -> tauri::Result<()> {
    let label = app.state::<AppCore>().primary_label();
    create_window_for(app, &label)
}

/// The window title for a profile. A missing name falls back to the
/// bare app name, and a temporary chat carries the clear suffix so it
/// can never be mistaken for a saved conversation. Pure so both the
/// window builder and a rename can use the same rule.
pub fn profile_window_title(name: Option<&str>, is_temporary: bool) -> String {
    let base = match name {
        Some(name) => format!("Ruse - {name}"),
        None => "Ruse".to_string(),
    };
    if is_temporary {
        format!("{base}{}", crate::windows::TEMPORARY_TITLE_SUFFIX)
    } else {
        base
    }
}

/// Retitles the live window that belongs to `profile_id` after that
/// profile was renamed. The title names the account (see
/// `create_window_in_for`), so a rename must show without a rebuild.
/// A temporary chat keeps its suffix. Does nothing when the profile
/// has no live window or the window cannot be found.
pub fn refresh_title_for_profile(app: &AppHandle, profile_id: &str) {
    let core = app.state::<AppCore>();
    let Some(label) = core.label_for_profile_id(profile_id) else {
        return;
    };
    let registry = core.registry_snapshot();
    let Some(profile) = registry.profiles.iter().find(|p| p.id == profile_id) else {
        return;
    };
    let Some(window) = app.get_webview_window(&label) else {
        return;
    };
    let title = profile_window_title(Some(&profile.name), core.temporary_chat_for(&label));
    let _ = window.set_title(&title);
}

/// The fresh per-profile paths one temporary chat uses (issue #77):
/// its own config file and WebView2 directories under a unique
/// `temporary-chat-<n>/` folder, never a saved profile's folder and
/// never another temporary chat's folder. A converted chat keeps its
/// folder, so the next temporary chat can never wipe it.
pub fn temporary_paths_for(root: &std::path::Path, id: &str) -> crate::profiles::ProfilePaths {
    let dir = root.join(id);
    crate::profiles::ProfilePaths {
        config_file: dir.join("config.json"),
        webview_gpu_on: dir.join("webview2"),
        webview_gpu_off: dir.join("webview2-gpu-off"),
    }
}

/// Allocates a fresh directory name for a new temporary chat. The
/// name is unique per process run: a counter plus a timestamp suffix,
/// so a converted chat's folder and a new temporary chat never
/// collide. The caller creates the folder.
pub fn allocate_temporary_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let count = COUNTER.fetch_add(1, Ordering::SeqCst);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    format!("temporary-chat-{now}-{count}")
}

/// The marker file written inside a disposable temporary chat
/// folder at creation. Its presence, with the exact contents below,
/// is the only proof a `temporary-chat-*` folder is still disposable:
/// conversion removes it, so a converted folder, which keeps the
/// same prefixed name by design, is never swept. Folders left by
/// builds from before the marker existed carry no marker and are
/// therefore kept too: recovery deletes only what it can prove is
/// disposable.
pub const TEMPORARY_MARKER_FILE: &str = ".ruse-temporary-chat";
pub const TEMPORARY_MARKER_CONTENTS: &str = "disposable\n";

/// Writes the disposable marker into a temporary chat folder.
pub fn write_disposable_marker(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::write(dir.join(TEMPORARY_MARKER_FILE), TEMPORARY_MARKER_CONTENTS)
}

/// Removes the disposable marker from a folder, on conversion to a
/// kept chat. A marker that is already gone is success.
pub fn clear_disposable_marker(dir: &std::path::Path) -> std::io::Result<()> {
    match std::fs::remove_file(dir.join(TEMPORARY_MARKER_FILE)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Whether `dir` is a temporary chat folder that is provably still
/// disposable: a real directory (never a symlink), named
/// `temporary-chat-<something>`, holding a marker file with the
/// exact expected contents. Anything else is not proof.
pub fn is_disposable_temporary_folder(dir: &std::path::Path) -> bool {
    let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let Some(suffix) = name.strip_prefix("temporary-chat-") else {
        return false;
    };
    if suffix.is_empty() {
        return false;
    }
    match std::fs::symlink_metadata(dir) {
        Ok(metadata) => {
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return false;
            }
        }
        Err(_) => return false,
    }
    std::fs::read_to_string(dir.join(TEMPORARY_MARKER_FILE))
        .map(|text| text.trim() == TEMPORARY_MARKER_CONTENTS.trim())
        .unwrap_or(false)
}

/// Removes orphaned disposable temporary chat folders under `root`
/// and returns how many were removed. A folder is removed only when
/// `is_disposable_temporary_folder` proves it disposable and it is
/// not in `live`, the folders of temporary chats live in this
/// process. Converted folders (marker removed), markerless folders,
/// folders with a corrupt marker, non-temporary folders and plain
/// files are all kept. Failures are logged and skipped, never fatal.
pub fn recover_orphaned_temporary_chats(
    root: &std::path::Path,
    live: &[std::path::PathBuf],
) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let dir = entry.path();
        if live.iter().any(|held| held == &dir) {
            continue;
        }
        if !is_disposable_temporary_folder(&dir) {
            continue;
        }
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => removed += 1,
            Err(error) => {
                log::warn!(
                    "could not remove the orphaned temporary chat folder {}: {error}",
                    dir.display()
                );
            }
        }
    }
    removed
}

/// Creates the folder at `dir` and writes the disposable marker into
/// it. Returns whether both steps succeeded. On failure the folder is
/// left exactly as it is, never wiped: an unmarked folder is kept by
/// startup recovery, which is the safe direction for data, and the
/// caller fails closed instead of opening a chat recovery cannot
/// prove disposable.
fn prepare_disposable_folder(dir: &std::path::Path) -> bool {
    if let Err(error) = std::fs::create_dir_all(dir) {
        log::warn!("could not create the temporary chat folder: {error}");
        return false;
    }
    if let Err(error) = write_disposable_marker(dir) {
        log::warn!("could not mark the temporary chat folder as disposable: {error}");
        return false;
    }
    true
}

/// Creates the fresh data directory for a new temporary chat and
/// returns its paths. Each temporary chat gets an empty folder, so it
/// starts signed out and with no chat history from an earlier one.
/// Fail closed: returns `None` when the folder or its disposable
/// marker cannot be established, so no temporary window ever opens
/// on storage a crash could strand unmarked.
pub fn create_temporary_storage(root: &std::path::Path) -> Option<crate::profiles::ProfilePaths> {
    let id = allocate_temporary_id();
    let paths = temporary_paths_for(root, &id);
    let parent = paths.config_file.parent()?;
    if !prepare_disposable_folder(parent) {
        return None;
    }
    Some(paths)
}

/// Opens the disposable temporary chat (issue #77): a second WebView2
/// window on muse.ai with its own fresh profile data, titled with the
/// temporary chat suffix. Only one temporary chat exists at a time, so
/// a second request focuses the existing window instead of building a
/// second disposable one. The page is never read or injected into.
/// Returns the temporary chat window that is open.
pub fn create_temporary_chat_window(app: &AppHandle) -> Option<WebviewWindow> {
    let core = app.state::<AppCore>();
    // One temporary chat at a time: focus the live one.
    if let Some(label) = core.temporary_label() {
        let live = core.temporary_chat();
        log::info!("temporary chat already exists ({label}), focusing it");
        if live {
            summon_for(app, &label);
            return app.get_webview_window(&label);
        }
        // A destroyed temporary slot carries stale paths whose folder
        // was already cleared. Drop it and build a fresh one below.
        core.unregister_destroyed_temporary();
    }
    let root = core.paths.root.clone();
    // Fail closed before any window exists: without a disposable
    // marker, a crash would strand this chat's folder unmarked.
    let Some(paths) = create_temporary_storage(&root) else {
        log::warn!("temporary chat refused: disposable storage could not be established");
        return None;
    };
    let mut config = crate::config::load(&paths.config_file);
    // The temporary chat does not persist its window geometry into a
    // saved profile; start at the primary window's geometry so it lands
    // somewhere sensible.
    let primary_geometry = core.config_snapshot().active_window();
    config.record_active_window(primary_geometry);
    let _ = crate::config::save(&paths.config_file, &config);
    let label = match core.register_temporary_slot(paths, config) {
        Ok(label) => label,
        Err(error) => {
            log::warn!("could not register the temporary chat window: {error}");
            return None;
        }
    };
    match create_window_in_for(app, &label, RebuildTarget::Visible) {
        Ok(()) => {
            log::info!("temporary chat window opened ({label})");
            core.mark_unsaved_input();
            app.get_webview_window(&label)
        }
        Err(error) => {
            log::warn!("could not create the temporary chat window: {error}");
            core.set_phase_for(&label, Phase::Destroyed);
            core.unregister_destroyed_temporary();
            None
        }
    }
}

/// Converts the temporary chat into a saved chat by clearing its
/// disposable flag once the user confirms. The page is not touched or
/// read; conversion only changes how the shell treats the window, so
/// closing it afterwards no longer warns about discarding a temporary
/// chat. Returns whether a conversion happened.
pub fn convert_temporary_chat(app: &AppHandle) -> bool {
    let core = app.state::<AppCore>();
    let Some(label) = core.temporary_label() else {
        log::info!("convert temporary chat refused: no temporary chat is open");
        return false;
    };
    if !core.temporary_chat_for(&label) {
        log::info!("convert temporary chat refused: the temporary chat is not live");
        return false;
    }
    let body = "Keep this temporary window? Ruse will retain its local browser data instead of treating it as disposable. This does not save a conversation on Muse or guarantee that it can be restored.";
    let confirmed = crate::dialogs::confirm("Ruse temporary chat", body);
    if !confirmed {
        log::info!("temporary chat conversion was cancelled");
        return false;
    }
    // The disposable marker goes first, while the folder is still
    // provably this window's: if it cannot be removed, the folder
    // would still look disposable to startup recovery after a crash,
    // so the conversion is refused instead of risking kept data.
    if let Some(paths) = core.paths_for_label(&label) {
        if let Some(dir) = paths.config_file.parent() {
            if let Err(error) = clear_disposable_marker(dir) {
                log::warn!(
                    "could not clear the temporary chat marker, conversion refused: {error}"
                );
                return false;
            }
        }
    }
    core.clear_unsaved_input();
    core.set_temporary_chat(false);
    if let Some(window) = app.get_webview_window(&label) {
        let registry = core.registry_snapshot();
        let name = registry
            .profiles
            .iter()
            .find(|profile| profile.id == registry.active_id)
            .map(|profile| profile.name.as_str())
            .unwrap_or("Ruse");
        let _ = window.set_title(&format!("Ruse - {name}"));
    }
    log::info!("temporary window marked for local retention ({label})");
    true
}

/// Builds the window addressed by `label` in the state the caller
/// asks for (issue #7, gate 2a). The slot owns the label, paths,
/// config, recorded pages, phase and mini state this window is
/// built from, so a rebuild of one profile's window can never
/// build another profile's window on its data directory.
pub fn create_window_for(app: &AppHandle, label: &str) -> tauri::Result<()> {
    create_window_in_for(app, label, RebuildTarget::Visible)
}

/// Builds the window and leaves it in the state the caller asks for. A normal
/// start and a summon show it; a rebuild restores what the window was before it
/// was lost, so a window the user had hidden does not appear (N2).
pub fn create_window_in_for(
    app: &AppHandle,
    label: &str,
    target: RebuildTarget,
) -> tauri::Result<()> {
    let created_at = std::time::Instant::now();
    let core = app.state::<AppCore>();
    let label = label.to_string();
    if app.get_webview_window(&label).is_some() {
        log::warn!("a window already exists, not creating a second one");
        return Ok(());
    }
    core.set_destroy_allowed_for(&label, false);
    let (config, data_directory, downloads_dir) = {
        let Some(config) = core.config_snapshot_for_label(&label) else {
            log::warn!("no window slot is registered for label {label}, not creating");
            return Ok(());
        };
        let Some(paths) = core.paths_for_label(&label) else {
            log::warn!("no window slot is registered for label {label}, not creating");
            return Ok(());
        };
        let data_directory = if config.gpu_acceleration {
            paths.webview_gpu_on
        } else {
            paths.webview_gpu_off
        };
        (config, data_directory, core.downloads_dir.clone())
    };

    // No reachability probe before the window. A DNS lookup plus a TCP connect
    // ran on this thread and pushed the first paint back by seconds on a slow
    // network. The window is built straight away on the real URL and a failed
    // first load is swapped for the offline page by the navigation handler.
    //
    // N2: a rebuild goes back to the last muse.ai page the webview completed, so
    // a crash while tray resident does not lose the chat. Only completed muse.ai
    // loads are recorded, so a first start and a crash before any load honestly
    // land on the home page.
    let start = core
        .last_muse_url_for(&label)
        .and_then(|text| text.parse::<Url>().ok())
        .filter(crate::state::is_restorable_muse_url)
        .unwrap_or_else(|| START_URL.parse().expect("the start url is valid"));
    if start.as_str() == START_URL {
        log::info!("no recorded muse.ai page, starting at the home page");
    } else {
        log::info!(
            "starting on the last recorded page origin={}",
            navigation::origin_label(&start)
        );
    }
    let url = WebviewUrl::External(start);

    let saved_window = config.active_window();
    let registry = core.registry_snapshot();
    // The profile this slot belongs to, not whichever profile is
    // active: with two windows live those differ, and the title
    // and frame must name this window's account.
    let is_temporary = core.temporary_chat_for(&label);
    let slot_profile_id = core.profile_id_for_label(&label);
    let active_profile = slot_profile_id
        .as_deref()
        .and_then(|id| registry.profiles.iter().find(|profile| profile.id == id));
    // The title names the account, so the taskbar and Alt+Tab say
    // which profile a window belongs to, not only the border colour.
    // The temporary chat carries a clear suffix so it can never be
    // mistaken for a saved conversation.
    let title = profile_window_title(
        active_profile.map(|profile| profile.name.as_str()),
        is_temporary,
    );
    let mut builder = WebviewWindowBuilder::new(app, &label, url)
        .title(&title)
        .inner_size(saved_window.width as f64, saved_window.height as f64)
        .min_inner_size(
            config::MIN_WINDOW_WIDTH as f64,
            config::MIN_WINDOW_HEIGHT as f64,
        )
        .visible(false)
        .always_on_top(config.always_on_top)
        .data_directory(data_directory)
        // The page script is also set as the builder's initialization
        // script, so it runs on the very first document rather than only after
        // the WebView2 hook has installed it (B24). It is the same script, from
        // the same templates, never a separately built one.
        .initialization_script(crate::webview_hooks::page_script(config.oled_black))
        // Tauri's own drag and drop handler has to be off for HTML5 file drops.
        .disable_drag_drop_handler()
        .on_navigation(move |url| {
            if navigation::is_allowed(url) || navigation::is_own_page(url) {
                return true;
            }
            // A blocked navigation is only a log line. Opening the target in the
            // default browser here let redirected navigations, subframes and ads
            // launch the browser without a click; real clicks reach the browser
            // through the click forwarder instead.
            log::info!("blocked navigation to {}", navigation::origin_label(url));
            false
        });

    // With OLED black on, the window background is true black before
    // the first paint, so a rebuild never flashes a lighter surface.
    if config.oled_black {
        builder = builder.background_color(tauri::window::Color(
            crate::palette::BLACK.0,
            crate::palette::BLACK.1,
            crate::palette::BLACK.2,
            255,
        ));
    }

    // Every window gets our browser arguments; GPU off mode only adds
    // --disable-gpu on top. Different browser arguments mean a different
    // profile directory, which is why the GPU off switch uses its own folder.
    let browser_args = if config.gpu_acceleration {
        BROWSER_ARGS.to_string()
    } else {
        format!("--disable-gpu {BROWSER_ARGS}")
    };
    builder = builder.additional_browser_args(&browser_args);

    // N2: a rebuild that lands hidden or minimized must not take focus from
    // whatever the user is doing.
    if target != RebuildTarget::Visible {
        builder = builder.focused(false);
    }

    if let (Some(x), Some(y)) = (saved_window.x, saved_window.y) {
        if position_is_on_screen(x, y, app) {
            builder = builder.position(x as f64, y as f64);
        } else {
            log::info!("the saved window position is off screen, centering instead");
        }
    }
    if saved_window.maximized {
        builder = builder.maximized(true);
    }

    clear_mini(app, &label);
    let window = builder.build()?;
    log::info!("window built in {} ms", created_at.elapsed().as_millis());
    crate::webview_windows::paint_window_frame(
        &window,
        config.oled_black,
        profiles::native_frame_border_color(&config.window_border, active_profile),
    );
    // Every handler is installed on this window and captures its
    // label (issue #7, gate 2b), so zoom, downloads, permissions,
    // webview hooks and the profile keys act on the window they
    // were invoked for and read that profile's config.
    permissions::install(&window, &label);
    webview_hooks::install(&window, app, &label, &downloads_dir, config.oled_black);
    // Before the first paint: a window rebuilt after a destroy comes back at the
    // zoom the user last chose, not at 100 percent.
    zoom::install_keys(&window, app);
    shell_chrome::install_keys(&window, app);
    command_palette::install_keys(&window, app);
    hotkeys::install_profile_keys(&window, app);
    // Ctrl+Shift+N: an in-window shortcut on every shell window, so it
    // opens or focuses the temporary chat from whichever window has
    // focus (issue #77).
    hotkeys::install_temporary_chat_key(&window, app);
    zoom::apply_for(app, &label, config.zoom_factor, "window created");
    // The core exists by the time a window is built, and the phase has to match
    // the window that is really there: a window built during a rebuild is
    // created while the phase still says Destroying.
    let core = app.state::<AppCore>();
    match target {
        // A summon resumes before the window appears, so the page is not shown
        // frozen for the frame or two a resume takes (M3).
        RebuildTarget::Visible => {
            crate::webview_windows::resume(&window);
            window.show()?;
            // P8, 1.1.5: a crash rebuild of a window that was on screen but not
            // focused comes back without taking focus. A summon of this
            // window clears its own flag (gate 3); another window's
            // rebuild never consumes it.
            if core.take_rebuild_without_focus_for(&label) {
                log::info!("rebuilt on screen without taking focus");
            } else {
                window.set_focus()?;
                core.note_window_used(&label);
            }
            core.set_phase_for(&label, Phase::Visible);
        }
        // Minimize before showing, so the restored window never flashes on screen
        // first, and suspend: a minimized shell is meant to be at the suspended
        // level (M3, B8).
        RebuildTarget::Minimized => {
            window.minimize()?;
            window.show()?;
            // P4, 1.1.5: the same first-load retry as a hidden rebuild.
            crate::webview_hooks::arm_hidden_suspend_for(&label);
            crate::webview_windows::suspend(&window);
            core.set_phase_for(&label, Phase::Minimized);
        }
        // The window has to be hidden before TrySuspend is requested, and the
        // hidden clock starts again from now, not from before the rebuild. The
        // first TrySuspend can land while the page is still loading, so the
        // navigation handler suspends again on the first completed load (M4).
        RebuildTarget::Hidden => {
            let _ = window.hide();
            crate::webview_hooks::arm_hidden_suspend_for(&label);
            crate::webview_windows::suspend(&window);
            core.set_phase_for(&label, Phase::HiddenSuspended);
            core.rearm_hidden_for(&label);
        }
    }
    log::info!(
        "window created in {} ms, target {target:?}",
        created_at.elapsed().as_millis()
    );
    // The tray profile rows name this window live now (gate 4).
    crate::tray::sync_profile_states(app);
    // Compact shell strips follow the window they overlay. With the
    // mode off this is a no-op and the stock window stands alone.
    // The strips overlay the primary window only, so syncing a
    // secondary window is a no-op inside `sync_for` (gate 2b).
    shell_chrome::sync_for(app, &label);
    Ok(())
}

fn position_is_on_screen(x: i32, y: i32, app: &AppHandle) -> bool {
    let Ok(monitors) = app.available_monitors() else {
        return false;
    };
    // Saved positions are logical pixels, monitor rects are physical. Divide
    // each monitor's rect by its own scale factor before comparing, otherwise
    // every good position on a display above 100 percent scale is rejected and
    // the window gets centred (B20).
    let screens: Vec<(i32, i32, u32, u32)> = monitors
        .iter()
        .map(|monitor| {
            let scale = monitor.scale_factor();
            let position = monitor.position();
            let size = monitor.size();
            monitor_rect_in_logical(position.x, position.y, size.width, size.height, scale)
        })
        .collect();
    bounds_are_on_screen(x, y, &screens)
}

/// One monitor's physical rect in the logical pixels window positions are saved
/// in.
pub fn monitor_rect_in_logical(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale: f64,
) -> (i32, i32, u32, u32) {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    (
        (x as f64 / scale).round() as i32,
        (y as f64 / scale).round() as i32,
        (width as f64 / scale).round() as u32,
        (height as f64 / scale).round() as u32,
    )
}

/// The title bar corner plus a slice of the window must land on a real screen.
pub fn bounds_are_on_screen(x: i32, y: i32, screens: &[(i32, i32, u32, u32)]) -> bool {
    const REACH: i32 = 120;
    screens.iter().any(|(left, top, width, height)| {
        x + REACH >= *left
            && x <= *left + *width as i32 - 40
            && y >= *top - 10
            && y + 40 <= *top + *height as i32
    })
}

/// The target a rebuild really builds: the one captured at the crash, unless a
/// summon landed while the rebuild waited and moved the phase to Visible (P5,
/// 1.1.5).
pub fn effective_rebuild_target(captured: RebuildTarget, phase: Phase) -> RebuildTarget {
    if phase == Phase::Visible {
        RebuildTarget::Visible
    } else {
        captured
    }
}

/// Summons the most recently used live window (issue #7,
/// gate 4). Tray, hotkey and single-instance callers all mean
/// the window the user used last; a destroyed most-recent
/// window is skipped for the next live one, and with no live
/// window the primary window is recreated, exactly as the
/// single-window shell behaved.
pub fn summon(app: &AppHandle) {
    let label = app.state::<AppCore>().summon_target_label();
    summon_for(app, &label);
}

/// Summons the window addressed by `label` (issue #7, gate 2a):
/// the event runs on that slot and the actions land on that
/// window, never on the primary by default.
pub fn summon_for(app: &AppHandle, label: &str) {
    let core = app.state::<AppCore>();
    core.note_window_used(label);
    // A summon asks for focus, so this window's pending
    // rebuild-without-focus choice no longer applies (P8). Only
    // this slot's flag clears (gate 3).
    core.take_rebuild_without_focus_for(label);
    let actions = core.dispatch_for(label, Event::Summon);
    for action in actions {
        apply(app, label, action);
    }
    // P7: a renderer failure of this window out of sight asks its
    // reload question now that this window is summoned.
    crate::webview_hooks::offer_owed_reload_for(app, label);
}

pub fn toggle_from_tray(app: &AppHandle) {
    // A tray click toggles the most recently used live window,
    // the same window a summon would bring forward (gate 4).
    let label = app.state::<AppCore>().summon_target_label();
    toggle_from_tray_for(app, &label);
}

pub fn toggle_from_tray_for(app: &AppHandle, label: &str) {
    // A tray click moves focus before this runs, so a window that is visible is
    // treated as shown even when it is not the focused one any more (B22). A
    // minimized or hidden window is always summoned.
    if let Some(window) = app.get_webview_window(label) {
        let visible = window.is_visible().unwrap_or(false);
        let minimized = window.is_minimized().unwrap_or(false);
        if visible
            && !minimized
            && app.state::<AppCore>().phase_now_for(label) == Some(Phase::Visible)
        {
            hide_to_tray_for(app, label);
            return;
        }
    }
    summon_for(app, label);
}

pub fn toggle(app: &AppHandle) {
    // The global hotkey toggles the most recently used live
    // window, like the tray click (gate 4).
    let label = app.state::<AppCore>().summon_target_label();
    toggle_for(app, &label);
}

pub fn toggle_for(app: &AppHandle, label: &str) {
    let phase = app.state::<AppCore>().phase_now_for(label);
    if phase == Some(Phase::Visible) {
        if let Some(window) = app.get_webview_window(label) {
            let visible = window.is_visible().unwrap_or(false);
            let focused = window.is_focused().unwrap_or(false);
            let minimized = window.is_minimized().unwrap_or(false);
            if visible && focused && !minimized {
                hide_to_tray_for(app, label);
                return;
            }
        }
    }
    summon_for(app, label);
}

/// Mini mode: the window collapsed to the 200 by 120 minimum as a status
/// strip. The pre-collapse geometry lives in the window's slot, in
/// memory only (issue #7, gate 2a), and mini geometry is never
/// written to the config, so the saved normal geometry cannot be
/// overwritten by the strip. Mini mode does not hide, suspend, or
/// start any destroy clock: the page keeps running exactly as it was.
/// The tray item means the primary window, so the un-suffixed
/// entry points route to the primary label.
pub fn mini_active(app: &AppHandle) -> bool {
    let label = app.state::<AppCore>().primary_label();
    mini_active_for(app, &label)
}

pub fn mini_active_for(app: &AppHandle, label: &str) -> bool {
    app.state::<AppCore>().mini_active_for(label)
}

/// The geometry expand returns to. Pure, so the save and restore split is
/// tested without a window: collapse stores the normal geometry, expand
/// hands back exactly that geometry, maximized included.
pub fn mini_expand_geometry(restore: &WindowState) -> WindowState {
    restore.clone()
}

pub fn toggle_mini(app: &AppHandle) {
    let label = app.state::<AppCore>().primary_label();
    toggle_mini_for(app, &label);
}

pub fn toggle_mini_for(app: &AppHandle, label: &str) {
    if mini_active_for(app, label) {
        expand_mini(app, label);
    } else {
        collapse_mini(app, label);
    }
}

fn collapse_mini(app: &AppHandle, label: &str) {
    let Some(window) = app.get_webview_window(label) else {
        // No live window to collapse. Summoning is the honest action; the
        // next toggle collapses the window that appears.
        log::info!("mini mode asked for with no window, summoning instead");
        summon_for(app, label);
        return;
    };
    if window.is_minimized().unwrap_or(false) || !window.is_visible().unwrap_or(false) {
        summon_for(app, label);
    }
    // Save first, while the normal geometry is still on screen. From here the
    // mini guard in save_window_state_for keeps the strip geometry out of
    // that profile's config.
    save_window_state_for(app, label);
    let core = app.state::<AppCore>();
    let Some(restore) = core
        .config_snapshot_for_label(label)
        .map(|config| config.active_window())
    else {
        return;
    };
    core.set_mini_restore_for(label, Some(restore.clone()));
    if window.is_maximized().unwrap_or(false) {
        if let Err(error) = window.unmaximize() {
            log::warn!("could not unmaximize for mini mode: {error}");
        }
    }
    if let (Some(x), Some(y)) = (restore.x, restore.y) {
        if let Err(error) = window.set_position(tauri::LogicalPosition::new(x as f64, y as f64)) {
            log::warn!("could not place the mini strip: {error}");
        }
    }
    if let Err(error) = window.set_size(tauri::LogicalSize::new(
        config::MIN_WINDOW_WIDTH as f64,
        config::MIN_WINDOW_HEIGHT as f64,
    )) {
        log::warn!("could not collapse to mini mode: {error}");
    }
    let _ = window.show();
    let _ = window.set_focus();
    if core.is_primary_label(label) {
        crate::tray::sync_mini(app, true);
    }
    log::info!("mini mode on");
}

fn expand_mini(app: &AppHandle, label: &str) {
    let core = app.state::<AppCore>();
    let Some(restore) = core.take_mini_restore_for(label) else {
        return;
    };
    let geometry = mini_expand_geometry(&restore);
    if let Some(window) = app.get_webview_window(label) {
        if let (Some(x), Some(y)) = (geometry.x, geometry.y) {
            if position_is_on_screen(x, y, app) {
                if let Err(error) =
                    window.set_position(tauri::LogicalPosition::new(x as f64, y as f64))
                {
                    log::warn!("could not restore the window position: {error}");
                }
            }
        }
        if let Err(error) = window.set_size(tauri::LogicalSize::new(
            geometry.width as f64,
            geometry.height as f64,
        )) {
            log::warn!("could not restore the window size: {error}");
        }
        if geometry.maximized {
            if let Err(error) = window.maximize() {
                log::warn!("could not restore the maximized window: {error}");
            }
        }
        let _ = window.show();
        let _ = window.set_focus();
    }
    if core.is_primary_label(label) {
        crate::tray::sync_mini(app, false);
    }
    log::info!("mini mode off");
}

/// A destroyed or rebuilt window comes back at normal geometry, so any mini
/// state from the lost window is dropped rather than applied to the new one.
/// Only that window's slot is cleared.
fn clear_mini(app: &AppHandle, label: &str) {
    let core = app.state::<AppCore>();
    if core.clear_mini_restore_for(label) && core.is_primary_label(label) {
        crate::tray::sync_mini(app, false);
    }
}

pub fn hide_to_tray_for(app: &AppHandle, label: &str) {
    save_window_state_for(app, label);
    let actions = app.state::<AppCore>().dispatch_for(label, Event::Hide);
    for action in actions {
        apply(app, label, action);
    }
}

/// Carries out one state machine action on the window addressed
/// by `label` (issue #7, gate 2a). Compact shell overlays and
/// the command palette belong to the primary window, so their
/// side effects stay primary-only here (gate 2b).
fn apply(app: &AppHandle, label: &str, action: Action) {
    let is_primary = app.state::<AppCore>().is_primary_label(label);
    let window = app.get_webview_window(label);
    match action {
        Action::Show => {
            if let Some(window) = &window {
                if let Err(error) = window.show() {
                    log::warn!("could not show the window: {error}");
                }
            } else {
                log::warn!("show asked for, but there is no window");
            }
        }
        Action::Focus => {
            if let Some(window) = &window {
                if let Err(error) = window.unminimize() {
                    log::warn!("could not unminimize the window: {error}");
                }
                if let Err(error) = window.show() {
                    log::warn!("could not show the window: {error}");
                }
                if let Err(error) = window.set_focus() {
                    log::warn!("could not focus the window: {error}");
                }
            }
        }
        Action::Resume => {
            if let Some(window) = &window {
                crate::webview_windows::resume(window);
            }
        }
        Action::Suspend => {
            if let Some(window) = &window {
                crate::webview_windows::suspend(window);
            }
        }
        Action::HideWindow => {
            if is_primary {
                shell_chrome::hide_overlays(app);
                command_palette::hide(app);
            }
            if let Some(window) = &window {
                if let Err(error) = window.hide() {
                    log::warn!("could not hide the window: {error}");
                }
            } else {
                log::warn!("hide asked for, but there is no window");
            }
        }
        Action::Destroy => destroy_window(app, label),
        Action::Recreate => recreate_window(app, label),
    }
    if matches!(action, Action::Show | Action::Focus) {
        // No-op for a secondary window: the strips are primary-only.
        shell_chrome::sync_for(app, label);
    }
}

fn destroy_window(app: &AppHandle, label: &str) {
    clear_mini(app, label);
    let core = app.state::<AppCore>();
    let Some(window) = app.get_webview_window(label) else {
        // Nothing to close, so the phase can move straight on.
        core.set_phase_for(label, Phase::Destroyed);
        return;
    };
    // A suspended controller cannot be resumed once it is gone, and TrySuspend
    // has already been asked for by the Hide transition. Hiding here covers the
    // path where the process was started hidden.
    if core.is_primary_label(label) {
        shell_chrome::hide_overlays(app);
        command_palette::hide(app);
    }
    let _ = window.hide();
    core.set_destroy_allowed_for(label, true);
    log::info!("destroying the window after the hidden threshold");
    if let Err(error) = window.close() {
        // The window is alive and visible enough to be closed later, so the
        // phase must not claim it is gone, and the hidden clock starts again so
        // the destroy is retried after another full threshold instead of on the
        // next tick (B11).
        log::warn!("could not close the window: {error}");
        core.clear_destroy_allowed_for(label);
        core.set_phase_for(label, Phase::HiddenSuspended);
        core.rearm_hidden_for(label);
        // P6, 1.1.5: a summon that waited for this destroy is still owed, and
        // must not make a later destroy rebuild a window nobody asked for.
        if core.take_summon_pending_for(label) {
            log::info!("the destroy failed, showing the window the summon asked for");
            summon_for(app, label);
        }
    }
}

/// Tray: Destroy now. The same path as the hidden threshold, on demand. The
/// tray greys this item out while destroy is disabled, and checks the flag
/// again here, so a stale menu cannot destroy a protected window. The
/// tray item means the primary window; `destroy_now_for` is the
/// label-routed path.
pub fn destroy_now(app: &AppHandle) {
    let label = app.state::<AppCore>().primary_label();
    destroy_now_for(app, &label);
}

pub fn destroy_now_for(app: &AppHandle, label: &str) {
    let core = app.state::<AppCore>();
    if let Some(reason) = core.destroy_now_refusal_for(label) {
        log::info!("destroy now ignored: {reason}");
        return;
    }
    if !crate::dialogs::confirm(
        "Ruse: destroy window",
        "Destroy this window to reclaim memory? Unsent drafts or active replies may be lost. Ruse cannot verify whether the page has unfinished work.",
    ) {
        return;
    }
    // The confirmation can outlive the original lifecycle state.
    if let Some(reason) = core.destroy_now_refusal_for(label) {
        log::info!("destroy now ignored after confirmation: {reason}");
        return;
    }
    save_window_state_for(app, label);
    if let Some(window) = app.get_webview_window(label) {
        crate::webview_windows::suspend(&window);
    }
    core.begin_destroy_for(label);
    destroy_window(app, label);
}

/// WebView2's browser process died (failure kind 0) in the window
/// addressed by `label`. That window cannot show a page again, so
/// it is destroyed and rebuilt on its slot's last recorded muse.ai
/// page (N2, 1.1.4), with the window state saved first (B7). The
/// download counter and reservations are cleared here: the page
/// that owned them is gone and no completion callback can ever
/// run (N8, 1.1.4). Only this window's downloads are cleared;
/// another window's downloads keep running (gate 2b).
pub fn rebuild_after_process_failure_for(app: &AppHandle, label: &str) {
    let core = app.state::<AppCore>();
    save_window_state_for(app, label);
    let previous = core.phase_now_for(label).unwrap_or(Phase::Destroyed);
    core.clear_destroy_allowed_for(label);
    core.set_summon_pending_for(label, false);
    core.set_rebuild_pending_for(label, false);
    downloads::window_destroyed(label);
    if let Some(window) = app.get_webview_window(label) {
        let unfocused = previous == Phase::Visible && !window.is_focused().unwrap_or(true);
        core.set_rebuild_without_focus_for(label, unfocused);
        if let Err(error) = window.destroy() {
            // The failed window may take itself away; the rebuild waits for it
            // either way.
            log::warn!("could not destroy the failed window: {error}");
        }
    }
    core.set_phase_for(label, Phase::Destroying);
    rebuild_window(app, label, rebuild_target(previous));
}

/// Builds the window addressed by `label` again once the old one
/// has really gone, and leaves it in `target`. A fixed sleep was
/// the wrong instrument: `create_window_in_for` returns early
/// while a window with the label is still registered, so the
/// rebuild is what actually waits and the phase must not say
/// Visible before it can (N3). The wait is on that label only, so
/// one window's rebuild never waits on, or builds, another's.
fn rebuild_window(app: &AppHandle, label: &str, target: RebuildTarget) {
    let handle = app.clone();
    let label = label.to_string();
    let spawned = thread::Builder::new()
        .name("muse-rebuild".to_string())
        .spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while handle.get_webview_window(&label).is_some() {
                if std::time::Instant::now() > deadline {
                    log::warn!("the old window is still registered, so the rebuild stops");
                    return;
                }
                thread::sleep(Duration::from_millis(25));
            }
            let creator = handle.clone();
            let queued = handle.run_on_main_thread(move || {
                let core = creator.state::<AppCore>();
                let phase = core.phase_now_for(&label).unwrap_or(Phase::Destroyed);
                let target = effective_rebuild_target(target, phase);
                if let Err(error) = create_window_in_for(&creator, &label, target) {
                    log::error!("could not rebuild the window: {error}");
                    core.set_phase_for(&label, Phase::Destroyed);
                }
            });
            if let Err(error) = queued {
                log::error!("could not queue the window rebuild: {error}");
            }
        });
    if let Err(error) = spawned {
        log::error!("could not start the rebuild thread: {error}");
    }
}

/// Shows the live window addressed by `label`, or rebuilds it once
/// an in flight destroy of that window has finished.
fn recreate_window(app: &AppHandle, label: &str) {
    if let Some(window) = app.get_webview_window(label) {
        let core = app.state::<AppCore>();
        if core.destroy_in_flight_for(label) {
            // Keep the window hidden, leave the flag set, and hand the summon to
            // the destroyed event, which builds the window once the old one has
            // really gone. Rebuilding here would find the closing window still
            // registered and return without building anything (B12, N1).
            core.set_summon_pending_for(label, true);
            log::info!("a summon arrived while the destroy was in flight");
            return;
        }
        // A destroy may already be in flight for this window. Showing it without
        // clearing the flag would let that close land while the user is looking
        // at it. Cleared under the phase lock (B12).
        core.clear_destroy_allowed_for(label);
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        crate::webview_windows::resume(&window);
        return;
    }
    let handle = app.clone();
    let label = label.to_string();
    thread::spawn(move || {
        let creator = handle.clone();
        let queued = handle.run_on_main_thread(move || {
            if let Err(error) = create_window_for(&creator, &label) {
                log::error!("could not recreate the window: {error}");
            }
        });
        if let Err(error) = queued {
            log::error!("could not queue the window recreation: {error}");
        }
    });
}

pub fn screenshot_to_clipboard(app: &AppHandle) {
    match screenshot::capture_primary_to_clipboard() {
        Ok(()) => {
            log::info!("screenshot copied to the clipboard");
            notify::toast(
                app,
                "Screenshot copied",
                "The screen is on the clipboard. Press Ctrl+V to paste it.",
            );
        }
        Err(error) => {
            log::warn!("screenshot failed: {error}");
            notify::toast(app, "Screenshot failed", &error);
        }
    }
    summon(app);
}

pub fn quit(app: &AppHandle) {
    save_window_state(app);
    log::info!("quitting");
    app.exit(0);
}

/// Changes and writes the primary profile's config as one locked step.
pub fn change_config(app: &AppHandle, change: impl FnOnce(&mut Config)) {
    let core = app.state::<AppCore>();
    let (_, saved) = core.update_config(change);
    if let Err(error) = saved {
        log::warn!("could not save the config: {error}");
    }
}

/// Changes and writes the config of the profile that owns the
/// window addressed by `label`, as one locked step. An
/// unregistered label changes nothing.
pub fn change_config_for(app: &AppHandle, label: &str, change: impl FnOnce(&mut Config)) {
    let core = app.state::<AppCore>();
    let Some(profile_id) = core.profile_id_for_label(label) else {
        return;
    };
    if let Some((_, Err(error))) = core.update_config_for(&profile_id, change) {
        log::warn!("could not save the config: {error}");
    }
}

pub fn save_window_state(app: &AppHandle) {
    let label = app.state::<AppCore>().primary_label();
    save_window_state_for(app, &label);
}

/// Saves the geometry of the window addressed by `label` into
/// that profile's own config (issue #7, gate 2a). The mini guard
/// reads that slot, so one window's strip never blocks, or is
/// written over, another window's saved geometry.
pub fn save_window_state_for(app: &AppHandle, label: &str) {
    // Mini geometry never overwrites the saved normal geometry.
    if mini_active_for(app, label) {
        return;
    }
    let Some(window) = app.get_webview_window(label) else {
        return;
    };
    // A minimized window reports the restore size it does not have yet, so
    // saving here would overwrite good geometry with a placeholder (N6).
    if window.is_minimized().unwrap_or(false) {
        return;
    }
    let scale = window.scale_factor().unwrap_or(1.0);
    let maximized = window.is_maximized().ok();
    let size = window.inner_size().ok().map(|size| {
        let size = size.to_logical::<f64>(scale);
        (size.width, size.height)
    });
    let position = window.outer_position().ok().map(|position| {
        let position = position.to_logical::<f64>(scale);
        (position.x.round() as i32, position.y.round() as i32)
    });

    change_config_for(app, label, |config| {
        let next = config.active_window().observed(maximized, size, position);
        config.record_active_window(next);
    });
}

/// Move and resize events arrive in bursts during a drag. Geometry is saved
/// once the burst settles, at most one config write per settle window, with
/// the final geometry kept. That is what makes geometry survive a hard kill
/// or a crash before any hide, not just a clean quit.
const SETTLE_WINDOW: Duration = Duration::from_millis(500);

/// The trailing edge rule as a pure function: write only when no newer move
/// or resize arrived during the settle window.
pub fn settle_should_write(scheduled_generation: u64, current_generation: u64) -> bool {
    scheduled_generation == current_generation
}

/// Schedules the trailing-edge geometry save for the window
/// addressed by `label`. Generation and worker state live in
/// that window's slot, so a move burst on one window neither
/// cancels nor is saved by another window's worker.
fn schedule_settled_save(app: &AppHandle, label: &str) {
    if mini_active_for(app, label) {
        return;
    }
    let core = app.state::<AppCore>();
    if core.bump_settle_generation_for(label).is_none() {
        return;
    }
    if !core.claim_settle_worker_for(label) {
        return;
    }
    let handle = app.clone();
    let label = label.to_string();
    let label_for_thread = label.clone();
    let spawned = thread::Builder::new()
        .name("muse-window-settle".to_string())
        .spawn(move || {
            let label = label_for_thread;
            loop {
                let core = handle.state::<AppCore>();
                let Some(seen) = core.settle_generation_for(&label) else {
                    core.release_settle_worker_for(&label);
                    break;
                };
                thread::sleep(SETTLE_WINDOW);
                if !settle_should_write(seen, core.settle_generation_for(&label).unwrap_or(seen)) {
                    continue;
                }
                let creator = handle.clone();
                let save_label = label.clone();
                if let Err(error) = handle.run_on_main_thread(move || {
                    save_window_state_for(&creator, &save_label);
                }) {
                    log::warn!("could not queue the settled window save: {error}");
                }
                if settle_should_write(seen, core.settle_generation_for(&label).unwrap_or(seen)) {
                    core.release_settle_worker_for(&label);
                    // A move that landed while the worker was finishing saw the
                    // worker flag up and did not spawn. Pick it up here instead
                    // of losing the final geometry.
                    if !settle_should_write(
                        seen,
                        core.settle_generation_for(&label).unwrap_or(seen),
                    ) {
                        schedule_settled_save(&handle, &label);
                    }
                    break;
                }
            }
        });
    if let Err(error) = spawned {
        app.state::<AppCore>().release_settle_worker_for(&label);
        log::warn!("could not start the window settle thread: {error}");
    }
}

pub fn on_window_event(window: &Window, event: &WindowEvent) {
    let app = window.app_handle();
    let label = window.label().to_string();
    let core = app.state::<AppCore>();
    // Events are routed by the invoking window's label (issue #7,
    // gate 2a): each profile window's events act on its own slot.
    // Windows with no slot, such as the compact shell overlays,
    // are not profile windows and are ignored here.
    if !core.has_slot_for_label(&label) {
        return;
    }
    let is_primary = core.is_primary_label(&label);
    match event {
        WindowEvent::CloseRequested { api, .. } => {
            if core.take_destroy_allowed_for(&label) {
                save_window_state_for(app, &label);
                core.set_phase_for(&label, Phase::Destroyed);
                log::info!("window destroyed");
                // The page and any download it was running go with the
                // window, so the counter that holds a destroy cannot
                // outlive it (N8). Only this window's downloads are
                // cleared (gate 2b).
                crate::downloads::window_destroyed(&label);
                core.clear_threshold_hold_logged_for(&label);
                // The tray row for this profile reads destroyed
                // from here on (gate 4).
                crate::tray::sync_profile_states(app);
                if core.take_summon_pending_for(&label) {
                    log::info!(
                        "a summon waited for this destroy, rebuilding once the window is gone"
                    );
                    // Building here would find the closing window still
                    // registered and return without a window (B12, N1).
                    core.set_rebuild_target_for(&label, Some(RebuildTarget::Visible));
                    core.set_rebuild_pending_for(&label, true);
                    core.set_phase_for(&label, Phase::Destroying);
                }
                return;
            }
            // Issue #77: closing a temporary chat with unsaved input
            // asks before discarding. The shell never reads the page,
            // so the flag is set when the temporary chat is created and
            // cleared only when it is converted to a saved chat.
            if core.temporary_chat_for(&label) {
                if core.has_unsaved_input_for(&label) {
                    let body = "Close this temporary window? Local browser data will be cleared when possible. Unsent work may be lost. Muse may retain conversations or other server-side data.";
                    if !crate::dialogs::confirm("Ruse temporary chat", body) {
                        log::info!("temporary chat close cancelled, window kept");
                        api.prevent_close();
                        return;
                    }
                }
                log::info!("temporary chat discarded");
                // A temporary chat is disposable: let the close land
                // outright instead of hiding to the tray. No
                // prevent_close here; the Destroyed event drops the
                // slot and its fresh data directory.
                core.set_phase_for(&label, Phase::Destroyed);
                return;
            }
            api.prevent_close();
            first_hide_notice(app, &label);
            hide_to_tray_for(app, &label);
        }
        WindowEvent::Destroyed => {
            if core.is_temporary_profile_label(&label) {
                log::info!("temporary chat window is gone, dropping its slot");
                // A converted chat keeps its data folder; only a still
                // disposable temporary chat is cleared on the way out.
                let disposable = core.temporary_chat_for(&label);
                let paths = core.paths_for_label(&label);
                core.set_phase_for(&label, Phase::Destroyed);
                crate::downloads::window_destroyed(&label);
                core.unregister_destroyed_temporary();
                if disposable {
                    if let Some(paths) = paths {
                        if let Some(dir) = paths.config_file.parent() {
                            if let Err(error) = std::fs::remove_dir_all(dir) {
                                if error.kind() != std::io::ErrorKind::NotFound {
                                    log::warn!(
                                        "could not clear the temporary chat folder: {error}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
            if is_primary {
                // The strips overlay this window and own nothing of their
                // own, so they go with it. A rebuild recreates them.
                shell_chrome::close_overlays(app);
                command_palette::close_window(app);
            }
            if core.take_rebuild_pending_for(&label) {
                let target = core
                    .take_rebuild_target_for(&label)
                    .unwrap_or(RebuildTarget::Visible);
                log::info!("the window is gone, rebuilding it as {target:?}");
                rebuild_window(app, &label, target);
            }
        }
        WindowEvent::Resized(_) if window.is_minimized().unwrap_or(false) => {
            if is_primary {
                shell_chrome::hide_overlays(app);
                command_palette::hide(app);
            }
            if core.phase_now_for(&label) == Some(Phase::Visible) {
                log::info!("window minimized, suspending the webview");
                let actions = core.dispatch_for(&label, Event::Minimize);
                for action in actions {
                    apply(app, &label, action);
                }
            }
        }
        WindowEvent::Moved(_) => {
            schedule_settled_save(app, &label);
            if is_primary {
                // The strips track the window they overlay. Sync is a
                // no-op while compact mode is off.
                shell_chrome::sync_for(app, &label);
                command_palette::sync(app);
            }
        }
        WindowEvent::Resized(_) => {
            // Double clicking the strip title bar maximises it. That is the
            // shell-only expand gesture: a click on the page itself cannot
            // be seen without injecting a script, which this project does
            // not do for window management.
            if mini_active_for(app, &label) && window.is_maximized().unwrap_or(false) {
                expand_mini(app, &label);
                return;
            }
            schedule_settled_save(app, &label);
            // Restored from the taskbar without a summon: the webview was
            // suspended on the way down and needs to come back (B8).
            if core.phase_now_for(&label) == Some(Phase::Minimized) {
                log::info!("window restored, resuming the webview");
                let actions = core.dispatch_for(&label, Event::Summon);
                for action in actions {
                    apply(app, &label, action);
                }
            }
            if is_primary {
                shell_chrome::sync_for(app, &label);
                command_palette::sync(app);
            }
        }
        WindowEvent::Focused(true) => {
            // Focus is what makes a window the most recently used
            // one for the summon rule (gate 4), whichever profile
            // it belongs to.
            core.note_window_used(&label);
            if is_primary {
                // The main window taking focus while the palette is
                // open means the user clicked the page: dismiss it.
                command_palette::on_main_focused(app);
                shell_chrome::sync_for(app, &label);
            }
        }
        _ => {}
    }
}

/// The "still running" hint is worth one toast per profile. The flag is written
/// before the toast, so a failing notification channel cannot make the hint
/// appear again on every close (B1).
pub fn should_show_hide_notice(already_shown: bool) -> bool {
    !already_shown
}

fn first_hide_notice(app: &AppHandle, label: &str) {
    let core = app.state::<AppCore>();
    let already_shown = core
        .config_snapshot_for_label(label)
        .map(|config| config.first_hide_notice_shown)
        .unwrap_or(true);
    first_hide_notice_steps(
        already_shown,
        || change_config_for(app, label, |config| config.first_hide_notice_shown = true),
        || {
            notify::toast(
                app,
                "Ruse is still running",
                "Ruse is in the notification area. Right click the tray icon and choose Quit Ruse to close it.",
            );
        },
    );
}

/// The two steps in the order they must run: the flag is recorded before the
/// toast is sent, so a failing notification channel cannot make the hint
/// appear again on every close (B1). Returns whether the hint fired.
fn first_hide_notice_steps(
    already_shown: bool,
    record: impl FnOnce(),
    toast: impl FnOnce(),
) -> bool {
    if !should_show_hide_notice(already_shown) {
        return false;
    }
    record();
    toast();
    true
}

pub fn on_run_event(app: &AppHandle, event: &RunEvent) {
    if let RunEvent::ExitRequested { api, code, .. } = event {
        save_window_state(app);
        if exit_is_prevented(code.is_none(), system_is_shutting_down()) {
            api.prevent_exit();
        }
    }
}

/// Windows is logging off, restarting or shutting down. Hiding to the tray then
/// would make the shutdown wait on us, so the exit is allowed through (B21).
fn system_is_shutting_down() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

/// The exit rule as a pure function, so the two reasons to let Windows have its
/// way are covered by tests.
pub fn exit_is_prevented(code_is_none: bool, system_shutting_down: bool) -> bool {
    code_is_none && !system_shutting_down
}

/// What one threshold-watch tick decides for one slot. Pure, so
/// the per-slot rules are tested without a window: a slot is
/// destroyed only by its own hidden clock, its own profile's
/// destroy choice and threshold, and its own running downloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThresholdCheck {
    /// Destroy is off for this profile, or this window is not
    /// hidden. Its hold line may be written again next hidden
    /// period, so the flag clears.
    ResetHold,
    /// Hidden, but this slot's own threshold has not run out, or
    /// it has no hidden clock. Nothing changes, hold flag included.
    Wait,
    /// The threshold ran out while this window has a download in
    /// flight. The destroy waits; the line is written once.
    HoldForDownload,
    /// The threshold ran out and nothing holds this window.
    Destroy,
}

pub fn threshold_check(
    slot: &crate::state::ThresholdSlot,
    now: Instant,
    download_in_flight: bool,
) -> ThresholdCheck {
    if !slot.destroy_enabled || slot.phase != Phase::HiddenSuspended {
        return ThresholdCheck::ResetHold;
    }
    if !crate::state::hidden_threshold_elapsed(
        slot.hidden_since,
        slot.hidden_threshold_minutes,
        now,
    ) {
        return ThresholdCheck::Wait;
    }
    // A download in flight is a user waiting on the window that will
    // run the page's completion callback. Destroying it loses the
    // download (B23).
    if download_in_flight {
        return ThresholdCheck::HoldForDownload;
    }
    ThresholdCheck::Destroy
}

/// The hidden-threshold watch (issue #7, gate 3): every fifteen
/// seconds it iterates the live slots and checks each one against
/// its own profile's destroy choice and threshold, its own hidden
/// clock, and its own downloads. With a second window open
/// (gate 4), hiding one profile can never destroy the other, and
/// a visible window is never destroyed by another slot's clock.
/// The snapshot is taken under one lock and released before any
/// dispatch, and dispatch re-reads the phase under the lock, so a
/// summon that lands mid-tick still wins.
fn start_threshold_watch(app: AppHandle) {
    thread::spawn(move || loop {
        thread::sleep(Duration::from_secs(15));
        let core = app.state::<AppCore>();
        for slot in core.live_threshold_slots() {
            let now = Instant::now();
            // Downloads are only consulted for a slot whose own
            // threshold has run out, and only that slot's label.
            let download_in_flight = threshold_check(&slot, now, false) == ThresholdCheck::Destroy
                && crate::downloads::downloads_in_flight_for(&slot.label);
            match threshold_check(&slot, now, download_in_flight) {
                ThresholdCheck::ResetHold => {
                    core.clear_threshold_hold_logged_for(&slot.label);
                }
                ThresholdCheck::Wait => {}
                ThresholdCheck::HoldForDownload => {
                    // The line is written once per hidden period for
                    // this window, not every fifteen seconds for the
                    // length of a large download (N8).
                    if core.swap_threshold_hold_logged_for(&slot.label) == Some(false) {
                        log::info!("threshold reached, but a download is still running");
                    }
                }
                ThresholdCheck::Destroy => {
                    core.clear_threshold_hold_logged_for(&slot.label);
                    let actions = core.dispatch_for(&slot.label, Event::Threshold);
                    if actions.contains(&Action::Destroy) {
                        log::info!("hidden threshold reached, destroying the webview");
                    }
                    for action in actions {
                        apply(&app, &slot.label, action);
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_positions_stay_inside_a_screen() {
        let screens = [(0, 0, 1680, 1050)];
        assert!(bounds_are_on_screen(100, 100, &screens));
        assert!(bounds_are_on_screen(-100, 0, &screens));
        assert!(!bounds_are_on_screen(-5000, 100, &screens));
        assert!(!bounds_are_on_screen(100, 2000, &screens));
    }

    #[test]
    fn a_second_screen_counts_too() {
        let screens = [(0, 0, 1680, 1050), (1680, 0, 1920, 1080)];
        assert!(bounds_are_on_screen(2000, 100, &screens));
    }

    #[test]
    fn a_saved_position_on_a_scaled_display_is_still_on_screen() {
        // A 1920 by 1080 screen at 150 percent is 1280 by 720 logical pixels.
        // The old check compared the saved logical position with the physical
        // rect and rejected a good position (B20). A zero scale must not divide
        // by zero: it falls back to 1.0.
        let screen = monitor_rect_in_logical(0, 0, 1920, 1080, 1.5);
        assert_eq!(screen, (0, 0, 1280, 720));
        assert!(bounds_are_on_screen(900, 500, &[screen]));
        assert!(!bounds_are_on_screen(1300, 500, &[screen]));
        assert_eq!(
            monitor_rect_in_logical(0, 0, 1920, 1080, 0.0),
            (0, 0, 1920, 1080)
        );
        // A second screen to the right keeps its own scale.
        let second = monitor_rect_in_logical(1920, 0, 2560, 1440, 1.0);
        assert!(bounds_are_on_screen(2000, 300, &[screen, second]));
    }

    #[test]
    fn a_summon_waits_for_a_destroy_in_flight() {
        // M1: the flag and the phase move together inside begin_destroy, so the
        // window a summon takes back can no longer be closed underneath the
        // user. The ordering property is what the test pins: after a threshold
        // dispatch, a summon sees the flag before anything else can run.
        let core = AppCore::new(
            crate::state::Paths {
                root: std::path::PathBuf::new(),
                registry_file: std::path::PathBuf::new(),
            },
            std::path::PathBuf::new(),
            crate::profiles::Registry::default(),
            crate::windows::WindowSlot::new(
                crate::profiles::DEFAULT_ID.to_string(),
                crate::state::WINDOW_LABEL.to_string(),
                crate::profiles::ProfilePaths {
                    config_file: std::path::PathBuf::new(),
                    webview_gpu_on: std::path::PathBuf::new(),
                    webview_gpu_off: std::path::PathBuf::new(),
                },
                Config {
                    destroy_enabled: true,
                    ..Config::default()
                },
                Phase::HiddenSuspended,
                false,
            ),
        );
        core.rearm_hidden_for(crate::state::WINDOW_LABEL);
        let since = core
            .hidden_since_for(crate::state::WINDOW_LABEL)
            .unwrap()
            .unwrap();
        let actions = core.dispatch_threshold_at(
            crate::state::WINDOW_LABEL,
            since + Duration::from_secs(31 * 60),
        );
        assert_eq!(actions, vec![Action::Destroy]);
        // The flag is already up the instant dispatch returns. A summon at this
        // point must queue instead of showing the closing window.
        assert!(core.destroy_in_flight_for(crate::state::WINDOW_LABEL));
        assert_eq!(core.phase_now(), Phase::Destroying);
        assert!(core.take_destroy_allowed_for(crate::state::WINDOW_LABEL));
        assert!(!core.destroy_in_flight_for(crate::state::WINDOW_LABEL));
    }

    fn threshold_slot(
        label: &str,
        phase: Phase,
        destroy_enabled: bool,
        hidden_threshold_minutes: u32,
        hidden_since: Option<Instant>,
    ) -> crate::state::ThresholdSlot {
        crate::state::ThresholdSlot {
            label: label.to_string(),
            phase,
            destroy_enabled,
            hidden_threshold_minutes,
            hidden_since,
        }
    }

    #[test]
    fn the_threshold_check_reads_only_the_slots_own_clock_and_settings() {
        // Time is moved forwards from a base instant, so the test
        // never depends on how long the machine has been running.
        let long_ago = Instant::now();
        let now = long_ago + Duration::from_secs(46 * 60);
        // Hidden past its own 45 minute threshold: destroy, unless
        // its own download holds it.
        let hidden = threshold_slot(
            "profile-work",
            Phase::HiddenSuspended,
            true,
            45,
            Some(long_ago),
        );
        assert_eq!(
            threshold_check(&hidden, now, false),
            ThresholdCheck::Destroy
        );
        assert_eq!(
            threshold_check(&hidden, now, true),
            ThresholdCheck::HoldForDownload
        );
        // The same clock on a visible window destroys nothing: a
        // visible slot is never destroyed by a hidden clock, its
        // own stale one included.
        let visible = threshold_slot("main", Phase::Visible, true, 30, Some(long_ago));
        assert_eq!(
            threshold_check(&visible, now, false),
            ThresholdCheck::ResetHold
        );
        // Minimized is not hidden, and destroy off for this profile
        // wins over any clock.
        let minimized = threshold_slot("main", Phase::Minimized, true, 30, Some(long_ago));
        assert_eq!(
            threshold_check(&minimized, now, false),
            ThresholdCheck::ResetHold
        );
        let protected = threshold_slot(
            "profile-work",
            Phase::HiddenSuspended,
            false,
            45,
            Some(long_ago),
        );
        assert_eq!(
            threshold_check(&protected, now, false),
            ThresholdCheck::ResetHold
        );
        // Hidden but inside its own threshold, or with no clock:
        // wait, and leave the hold flag alone.
        let recent = threshold_slot(
            "profile-work",
            Phase::HiddenSuspended,
            true,
            45,
            Some(long_ago + Duration::from_secs(36 * 60)),
        );
        assert_eq!(threshold_check(&recent, now, false), ThresholdCheck::Wait);
        let no_clock = threshold_slot("profile-work", Phase::HiddenSuspended, true, 45, None);
        assert_eq!(threshold_check(&no_clock, now, false), ThresholdCheck::Wait);
    }

    #[test]
    fn the_watch_dispatches_the_threshold_for_the_hidden_slot_only() {
        // Gate 3: one tick over two live slots. The primary is
        // visible with a stale, expired clock; the work slot is
        // hidden past its own threshold. Only the work slot is
        // dispatched, and the visible primary is untouched.
        let paths = |id: &str| crate::profiles::ProfilePaths {
            config_file: std::path::PathBuf::from(format!("/data/profiles/{id}/config.json")),
            webview_gpu_on: std::path::PathBuf::from(format!("/data/profiles/{id}/webview2")),
            webview_gpu_off: std::path::PathBuf::from(format!(
                "/data/profiles/{id}/webview2-gpu-off"
            )),
        };
        let core = AppCore::new(
            crate::state::Paths {
                root: std::path::PathBuf::new(),
                registry_file: std::path::PathBuf::new(),
            },
            std::path::PathBuf::new(),
            crate::profiles::Registry::default(),
            crate::windows::WindowSlot::new(
                crate::profiles::DEFAULT_ID.to_string(),
                crate::state::WINDOW_LABEL.to_string(),
                paths("default"),
                Config {
                    destroy_enabled: true,
                    hidden_threshold_minutes: 30,
                    ..Config::default()
                },
                Phase::Visible,
                false,
            ),
        );
        core.windows
            .lock()
            .expect("windows lock")
            .register(crate::windows::WindowSlot::new(
                "work".to_string(),
                "profile-work".to_string(),
                paths("work"),
                Config {
                    destroy_enabled: true,
                    hidden_threshold_minutes: 45,
                    ..Config::default()
                },
                Phase::HiddenSuspended,
                false,
            ))
            .expect("secondary slot registers");
        let hidden_since = Instant::now();
        let now = hidden_since + Duration::from_secs(46 * 60);
        {
            let mut windows = core.windows.lock().expect("windows lock");
            windows
                .get_by_label_mut(crate::state::WINDOW_LABEL)
                .expect("primary slot")
                .hidden_since = Some(hidden_since);
            windows
                .get_by_label_mut("profile-work")
                .expect("work slot")
                .hidden_since = Some(hidden_since);
        }

        let mut dispatched = Vec::new();
        for slot in core.live_threshold_slots() {
            if threshold_check(&slot, now, false) == ThresholdCheck::Destroy {
                dispatched.push(slot.label.clone());
                assert_eq!(
                    core.dispatch_threshold_at(&slot.label, now),
                    vec![Action::Destroy]
                );
            }
        }
        assert_eq!(dispatched, vec!["profile-work".to_string()]);
        assert_eq!(core.phase_now(), Phase::Visible);
        assert!(!core.destroy_in_flight_for(crate::state::WINDOW_LABEL));
        assert_eq!(core.phase_now_for("profile-work"), Some(Phase::Destroying));
        assert!(core.destroy_in_flight_for("profile-work"));
    }

    #[test]
    fn a_summon_during_a_crash_rebuild_wins_over_the_captured_target() {
        // P5: the hotkey pressed while the rebuild waited is never lost.
        for captured in [
            RebuildTarget::Hidden,
            RebuildTarget::Minimized,
            RebuildTarget::Visible,
        ] {
            assert_eq!(
                effective_rebuild_target(captured, Phase::Visible),
                RebuildTarget::Visible
            );
            assert_eq!(
                effective_rebuild_target(captured, Phase::Destroying),
                captured
            );
        }
    }

    #[test]
    fn a_rebuilt_window_lands_where_it_was() {
        assert_eq!(
            crate::state::rebuild_target(Phase::Visible),
            RebuildTarget::Visible
        );
        assert_eq!(
            crate::state::rebuild_target(Phase::Minimized),
            RebuildTarget::Minimized
        );
        assert_eq!(
            crate::state::rebuild_target(Phase::HiddenSuspended),
            RebuildTarget::Hidden
        );
        assert_eq!(
            crate::state::rebuild_target(Phase::Destroying),
            RebuildTarget::Hidden
        );
        assert_eq!(
            crate::state::rebuild_target(Phase::Destroyed),
            RebuildTarget::Hidden
        );
    }

    #[test]
    fn windows_shutdown_is_never_held_back() {
        assert!(exit_is_prevented(true, false));
        assert!(!exit_is_prevented(true, true));
        assert!(!exit_is_prevented(false, false));
        assert!(!exit_is_prevented(false, true));
    }

    #[test]
    fn the_gpu_sign_in_notice_fires_only_on_the_first_gpu_off_start() {
        assert!(needs_gpu_sign_in_notice(false, false));
        assert!(!needs_gpu_sign_in_notice(false, true));
        assert!(!needs_gpu_sign_in_notice(true, false));
        assert!(!needs_gpu_sign_in_notice(true, true));
    }

    #[test]
    fn the_still_running_hint_fires_once_per_profile() {
        use std::cell::RefCell;
        let order = RefCell::new(Vec::new());
        let fired = first_hide_notice_steps(
            false,
            || order.borrow_mut().push("record"),
            || order.borrow_mut().push("toast"),
        );
        assert!(fired);
        assert_eq!(
            order.borrow().as_slice(),
            ["record", "toast"] as [&str; 2],
            "a failing notification channel cannot repeat the hint on every close (B1)"
        );
        let calls = RefCell::new(0);
        assert!(!first_hide_notice_steps(
            true,
            || *calls.borrow_mut() += 1,
            || *calls.borrow_mut() += 1
        ));
        assert_eq!(*calls.borrow(), 0, "nothing runs when the hint was shown");
    }
    #[test]
    fn a_move_burst_collapses_to_one_trailing_write() {
        // Generations 1 and 2 arrived during the settle window, so neither
        // writes. Only the final generation, with no newer event behind it,
        // writes, and it reads the final geometry when it runs.
        assert!(!settle_should_write(1, 3));
        assert!(!settle_should_write(2, 3));
        assert!(settle_should_write(3, 3));
    }
    #[test]
    fn mini_expand_returns_the_exact_pre_collapse_geometry() {
        for restore in [
            WindowState {
                width: 1400,
                height: 900,
                x: Some(120),
                y: Some(80),
                maximized: false,
            },
            // Collapse while maximized: the restore geometry under the flag
            // is what expand hands back, flag included.
            WindowState {
                width: 1000,
                height: 700,
                x: Some(30),
                y: Some(40),
                maximized: true,
            },
        ] {
            assert_eq!(mini_expand_geometry(&restore), restore);
        }
    }

    #[test]
    fn mini_geometry_is_the_configured_minimum() {
        assert_eq!(config::MIN_WINDOW_WIDTH, 200);
        assert_eq!(config::MIN_WINDOW_HEIGHT, 120);
    }

    #[test]
    fn temporary_chat_title_is_marked() {
        assert!(crate::windows::TEMPORARY_TITLE_SUFFIX.contains("Temporary chat"));
        // ASCII-only suffix: the project bans em dashes.
        assert!(crate::windows::TEMPORARY_TITLE_SUFFIX.is_ascii());
    }

    #[test]
    fn a_renamed_profile_keeps_the_same_title_rule_as_a_new_window() {
        assert_eq!(profile_window_title(Some("Work"), false), "Ruse - Work");
        assert_eq!(profile_window_title(None, false), "Ruse");
        assert_eq!(
            profile_window_title(Some("Work"), true),
            format!("Ruse - Work{}", crate::windows::TEMPORARY_TITLE_SUFFIX)
        );
        // A rename changes the name in the title and nothing else.
        assert_eq!(
            profile_window_title(Some("Renamed"), false),
            "Ruse - Renamed"
        );
    }

    #[test]
    fn each_temporary_chat_gets_a_distinct_fresh_directory() {
        let root = std::env::temp_dir().join(format!("ruse-temp-chat-dir-{}", std::process::id()));
        let first = create_temporary_storage(&root).expect("first temporary storage");
        let second = create_temporary_storage(&root).expect("second temporary storage");
        assert_ne!(
            first.config_file, second.config_file,
            "two temporary chats must never share one data folder"
        );
        let dir = first.config_file.parent().expect("parent");
        assert!(dir.exists(), "the fresh folder is created");
        assert!(dir.starts_with(&root));
        let _ = std::fs::remove_dir_all(&root);
    }

    fn recovery_root(name: &str) -> std::path::PathBuf {
        let root =
            std::env::temp_dir().join(format!("ruse-temp-recovery-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create recovery root");
        root
    }

    fn disposable_folder(root: &std::path::Path, name: &str) -> std::path::PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(dir.join("webview2")).expect("create folder");
        std::fs::write(dir.join("webview2").join("data"), "secret").expect("write data");
        write_disposable_marker(&dir).expect("write marker");
        dir
    }

    #[test]
    fn orphan_disposable_temporary_folder_is_removed_at_startup() {
        let root = recovery_root("orphan");
        let dir = disposable_folder(&root, "temporary-chat-111-0");
        assert_eq!(recover_orphaned_temporary_chats(&root, &[]), 1);
        assert!(!dir.exists(), "a provably disposable orphan is removed");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn converted_temporary_folder_without_marker_is_kept_at_startup() {
        let root = recovery_root("converted");
        // Conversion keeps the same prefixed folder and only removes
        // the marker, so this is exactly a converted chat on disk.
        let dir = disposable_folder(&root, "temporary-chat-222-0");
        clear_disposable_marker(&dir).expect("conversion clears the marker");
        assert_eq!(recover_orphaned_temporary_chats(&root, &[]), 0);
        assert!(dir.join("webview2").join("data").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn live_temporary_folder_is_not_removed_at_startup() {
        let root = recovery_root("live");
        let dir = disposable_folder(&root, "temporary-chat-333-0");
        assert_eq!(
            recover_orphaned_temporary_chats(&root, std::slice::from_ref(&dir)),
            0
        );
        assert!(dir.exists(), "a live temporary chat keeps its folder");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn folders_without_a_valid_disposable_marker_are_kept_at_startup() {
        let root = recovery_root("markers");
        // No marker at all: a folder left by a build from before the
        // marker existed, which recovery cannot prove disposable.
        let markerless = root.join("temporary-chat-444-0");
        std::fs::create_dir_all(&markerless).expect("create markerless");
        // Corrupt marker contents.
        let corrupt = disposable_folder(&root, "temporary-chat-555-0");
        std::fs::write(corrupt.join(TEMPORARY_MARKER_FILE), "kept").expect("corrupt marker");
        // A marker that is a directory, not a file.
        let dir_marker = root.join("temporary-chat-666-0");
        std::fs::create_dir_all(dir_marker.join(TEMPORARY_MARKER_FILE))
            .expect("create directory marker");
        // A valid marker in a folder that is not a temporary chat.
        let other = disposable_folder(&root, "work-profile");
        // A plain file carrying the temporary prefix.
        let file = root.join("temporary-chat-777-0");
        std::fs::write(&file, "not a folder").expect("write file");
        assert_eq!(recover_orphaned_temporary_chats(&root, &[]), 0);
        for kept in [&markerless, &corrupt, &dir_marker, &other, &file] {
            assert!(kept.exists(), "{} must be kept", kept.display());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn temporary_storage_writes_the_disposable_marker() {
        let root = recovery_root("storage");
        let paths = create_temporary_storage(&root).expect("temporary storage");
        let dir = paths.config_file.parent().expect("folder");
        assert!(is_disposable_temporary_folder(dir));
        // Clearing the marker is what conversion does, and clearing
        // it twice is still success.
        clear_disposable_marker(dir).expect("clear marker");
        assert!(!is_disposable_temporary_folder(dir));
        clear_disposable_marker(dir).expect("clearing a gone marker is success");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn temporary_storage_fails_closed_when_the_marker_cannot_be_written() {
        let root = recovery_root("failclosed");
        // A directory where the marker file belongs makes the marker
        // write fail while the folder itself can be created.
        let dir = root.join("temporary-chat-blocked-0");
        std::fs::create_dir_all(dir.join(TEMPORARY_MARKER_FILE))
            .expect("create blocking directory");
        std::fs::write(dir.join("kept.txt"), "user data").expect("write kept file");
        assert!(
            !prepare_disposable_folder(&dir),
            "a folder whose marker cannot be written is refused"
        );
        // Fail closed means refuse to open, never wipe: the folder and
        // its contents stay, and recovery keeps it like any other
        // unmarked folder.
        assert!(
            dir.join("kept.txt").exists(),
            "the refused folder is not wiped"
        );
        assert!(!is_disposable_temporary_folder(&dir));
        assert_eq!(recover_orphaned_temporary_chats(&root, &[]), 0);
        assert!(dir.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn temporary_chat_paths_are_isolated_from_saved_profiles() {
        let root = std::path::Path::new("/data");
        let paths = temporary_paths_for(root, "temporary-chat-1");
        assert!(paths.config_file.starts_with(root.join("temporary-chat-1")));
        assert!(paths
            .webview_gpu_on
            .starts_with(root.join("temporary-chat-1")));
    }
}
