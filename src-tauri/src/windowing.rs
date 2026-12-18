use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use tauri::{
    AppHandle, Manager, RunEvent, Url, WebviewUrl, WebviewWindowBuilder, Window, WindowEvent,
};

use crate::config::{self, Config, WindowState};
use crate::state::{
    rebuild_target, Action, AppCore, Event, Paths, Phase, RebuildTarget, AUTOSTART_ARG, START_URL,
    WINDOW_LABEL,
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

/// Set once the threshold has been held back by a running download, so that line
/// appears once per hidden period instead of every fifteen seconds (N8).
static HOLD_LOGGED: AtomicBool = AtomicBool::new(false);

pub fn setup(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let local = app.path().app_local_data_dir()?;
    std::fs::create_dir_all(&local)?;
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
    if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
        if let Err(error) = window.set_always_on_top(wanted) {
            log::warn!("could not set always on top to {wanted}: {error}");
        }
    }
}

/// Repaints the live window frame from the current config and active
/// profile accent, after an accent change that needs no restart.
pub fn repaint_window_frame(app: &AppHandle) {
    let Some(window) = app.get_webview_window(WINDOW_LABEL) else {
        return;
    };
    let core = app.state::<AppCore>();
    let registry = core.registry_snapshot();
    let accent = profiles::active_profile(&registry)
        .and_then(|profile| profiles::parse_accent(&profile.accent));
    crate::webview_windows::paint_window_frame(&window, core.config_snapshot().oled_black, accent);
}

pub fn create_window(app: &AppHandle) -> tauri::Result<()> {
    create_window_in(app, RebuildTarget::Visible)
}

/// Builds the window and leaves it in the state the caller asks for. A normal
/// start and a summon show it; a rebuild restores what the window was before it
/// was lost, so a window the user had hidden does not appear (N2).
pub fn create_window_in(app: &AppHandle, target: RebuildTarget) -> tauri::Result<()> {
    let created_at = std::time::Instant::now();
    let core = app.state::<AppCore>();
    // The slot owns the label this window is built under. Today that
    // is always `main`; a secondary profile window will be built
    // under its own slot label by the same rule (issue #7).
    let label = core.primary_label();
    if app.get_webview_window(&label).is_some() {
        log::warn!("a window already exists, not creating a second one");
        return Ok(());
    }
    core.set_destroy_allowed(false);
    let (config, data_directory, downloads_dir) = {
        let config = core.config_snapshot();
        let paths = core.primary_paths();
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
        .last_muse_url()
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
    let active_profile = profiles::active_profile(&registry);
    // The title names the account, so the taskbar and Alt+Tab say
    // which profile a window belongs to, not only the border colour.
    let title = match active_profile {
        Some(profile) => format!("Ruse - {}", profile.name),
        None => "Ruse".to_string(),
    };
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

    clear_mini(app);
    let window = builder.build()?;
    log::info!("window built in {} ms", created_at.elapsed().as_millis());
    crate::webview_windows::paint_window_frame(
        &window,
        config.oled_black,
        active_profile.and_then(|profile| profiles::parse_accent(&profile.accent)),
    );
    permissions::install(&window);
    webview_hooks::install(&window, app, &downloads_dir, config.oled_black);
    // Before the first paint: a window rebuilt after a destroy comes back at the
    // zoom the user last chose, not at 100 percent.
    zoom::install_keys(&window, app);
    shell_chrome::install_keys(&window, app);
    command_palette::install_keys(&window, app);
    hotkeys::install_profile_keys(&window, app);
    zoom::apply(app, config.zoom_factor, "window created");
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
            // focused comes back without taking focus. A summon clears this.
            if REBUILD_WITHOUT_FOCUS.swap(false, Ordering::SeqCst) {
                log::info!("rebuilt on screen without taking focus");
            } else {
                window.set_focus()?;
            }
            core.set_phase(Phase::Visible);
        }
        // Minimize before showing, so the restored window never flashes on screen
        // first, and suspend: a minimized shell is meant to be at the suspended
        // level (M3, B8).
        RebuildTarget::Minimized => {
            window.minimize()?;
            window.show()?;
            // P4, 1.1.5: the same first-load retry as a hidden rebuild.
            crate::webview_hooks::arm_hidden_suspend();
            crate::webview_windows::suspend(&window);
            core.set_phase(Phase::Minimized);
        }
        // The window has to be hidden before TrySuspend is requested, and the
        // hidden clock starts again from now, not from before the rebuild. The
        // first TrySuspend can land while the page is still loading, so the
        // navigation handler suspends again on the first completed load (M4).
        RebuildTarget::Hidden => {
            let _ = window.hide();
            crate::webview_hooks::arm_hidden_suspend();
            crate::webview_windows::suspend(&window);
            core.set_phase(Phase::HiddenSuspended);
            core.rearm_hidden();
        }
    }
    log::info!(
        "window created in {} ms, target {target:?}",
        created_at.elapsed().as_millis()
    );
    // Compact shell strips follow the window they overlay. With the
    // mode off this is a no-op and the stock window stands alone.
    shell_chrome::sync(app);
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

/// Set by a crash rebuild of a visible window that did not have focus (P8).
static REBUILD_WITHOUT_FOCUS: AtomicBool = AtomicBool::new(false);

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

pub fn summon(app: &AppHandle) {
    REBUILD_WITHOUT_FOCUS.store(false, Ordering::SeqCst);
    let actions = app.state::<AppCore>().dispatch(Event::Summon);
    for action in actions {
        apply(app, action);
    }
    // P7: a renderer failure out of sight asks its reload question now.
    crate::webview_hooks::offer_owed_reload(app);
}

pub fn toggle_from_tray(app: &AppHandle) {
    // A tray click moves focus before this runs, so a window that is visible is
    // treated as shown even when it is not the focused one any more (B22). A
    // minimized or hidden window is always summoned.
    if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
        let visible = window.is_visible().unwrap_or(false);
        let minimized = window.is_minimized().unwrap_or(false);
        if visible && !minimized && app.state::<AppCore>().phase_now() == Phase::Visible {
            hide_to_tray(app);
            return;
        }
    }
    summon(app);
}

pub fn toggle(app: &AppHandle) {
    let phase = app.state::<AppCore>().phase_now();
    if phase == Phase::Visible {
        if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
            let visible = window.is_visible().unwrap_or(false);
            let focused = window.is_focused().unwrap_or(false);
            let minimized = window.is_minimized().unwrap_or(false);
            if visible && focused && !minimized {
                hide_to_tray(app);
                return;
            }
        }
    }
    summon(app);
}

/// Mini mode: the window collapsed to the 200 by 120 minimum as a status
/// strip. The pre-collapse geometry lives here, in memory only, and mini
/// geometry is never written to the config, so the saved normal geometry
/// cannot be overwritten by the strip. Mini mode does not hide, suspend, or
/// start any destroy clock: the page keeps running exactly as it was.
static MINI_RESTORE: Mutex<Option<WindowState>> = Mutex::new(None);

pub fn mini_active() -> bool {
    MINI_RESTORE
        .lock()
        .map(|state| state.is_some())
        .unwrap_or(false)
}

/// The geometry expand returns to. Pure, so the save and restore split is
/// tested without a window: collapse stores the normal geometry, expand
/// hands back exactly that geometry, maximized included.
pub fn mini_expand_geometry(restore: &WindowState) -> WindowState {
    restore.clone()
}

pub fn toggle_mini(app: &AppHandle) {
    if mini_active() {
        expand_mini(app);
    } else {
        collapse_mini(app);
    }
}

fn collapse_mini(app: &AppHandle) {
    let Some(window) = app.get_webview_window(WINDOW_LABEL) else {
        // No live window to collapse. Summoning is the honest action; the
        // next toggle collapses the window that appears.
        log::info!("mini mode asked for with no window, summoning instead");
        summon(app);
        return;
    };
    if window.is_minimized().unwrap_or(false) || !window.is_visible().unwrap_or(false) {
        summon(app);
    }
    // Save first, while the normal geometry is still on screen. From here the
    // mini guard in save_window_state keeps the strip geometry out of the
    // config.
    save_window_state(app);
    let restore = app.state::<AppCore>().config_snapshot().active_window();
    if let Ok(mut state) = MINI_RESTORE.lock() {
        *state = Some(restore.clone());
    }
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
    crate::tray::sync_mini(app, true);
    log::info!("mini mode on");
}

fn expand_mini(app: &AppHandle) {
    let restore = MINI_RESTORE.lock().ok().and_then(|mut state| state.take());
    let Some(restore) = restore else {
        return;
    };
    let geometry = mini_expand_geometry(&restore);
    if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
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
    crate::tray::sync_mini(app, false);
    log::info!("mini mode off");
}

/// A destroyed or rebuilt window comes back at normal geometry, so any mini
/// state from the lost window is dropped rather than applied to the new one.
fn clear_mini(app: &AppHandle) {
    if mini_active() {
        if let Ok(mut state) = MINI_RESTORE.lock() {
            *state = None;
        }
        crate::tray::sync_mini(app, false);
    }
}

pub fn hide_to_tray(app: &AppHandle) {
    save_window_state(app);
    let actions = app.state::<AppCore>().dispatch(Event::Hide);
    for action in actions {
        apply(app, action);
    }
}

fn apply(app: &AppHandle, action: Action) {
    let window = app.get_webview_window(WINDOW_LABEL);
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
            shell_chrome::hide_overlays(app);
            command_palette::hide(app);
            if let Some(window) = &window {
                if let Err(error) = window.hide() {
                    log::warn!("could not hide the window: {error}");
                }
            } else {
                log::warn!("hide asked for, but there is no window");
            }
        }
        Action::Destroy => destroy_window(app),
        Action::Recreate => recreate_window(app),
    }
    if matches!(action, Action::Show | Action::Focus) {
        shell_chrome::sync(app);
    }
}

fn destroy_window(app: &AppHandle) {
    clear_mini(app);
    let core = app.state::<AppCore>();
    let Some(window) = app.get_webview_window(WINDOW_LABEL) else {
        // Nothing to close, so the phase can move straight on.
        core.set_phase(Phase::Destroyed);
        return;
    };
    // A suspended controller cannot be resumed once it is gone, and TrySuspend
    // has already been asked for by the Hide transition. Hiding here covers the
    // path where the process was started hidden.
    shell_chrome::hide_overlays(app);
    command_palette::hide(app);
    let _ = window.hide();
    core.set_destroy_allowed(true);
    log::info!("destroying the window after the hidden threshold");
    if let Err(error) = window.close() {
        // The window is alive and visible enough to be closed later, so the
        // phase must not claim it is gone, and the hidden clock starts again so
        // the destroy is retried after another full threshold instead of on the
        // next tick (B11).
        log::warn!("could not close the window: {error}");
        core.clear_destroy_allowed();
        core.set_phase(Phase::HiddenSuspended);
        core.rearm_hidden();
        // P6, 1.1.5: a summon that waited for this destroy is still owed, and
        // must not make a later destroy rebuild a window nobody asked for.
        if core.take_summon_pending() {
            log::info!("the destroy failed, showing the window the summon asked for");
            summon(app);
        }
    }
}

/// Tray: Destroy now. The same path as the hidden threshold, on demand. The
/// tray greys this item out while destroy is disabled, and checks the flag
/// again here, so a stale menu cannot destroy a protected window.
pub fn destroy_now(app: &AppHandle) {
    let core = app.state::<AppCore>();
    if let Some(reason) = core.destroy_now_refusal() {
        log::info!("destroy now ignored: {reason}");
        return;
    }
    save_window_state(app);
    if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
        crate::webview_windows::suspend(&window);
    }
    core.begin_destroy();
    destroy_window(app);
}

/// WebView2's browser process died (failure kind 0). The window cannot show a
/// page again, so it is destroyed and rebuilt on the last recorded muse.ai page
/// (N2, 1.1.4), with the window state saved first (B7). The download counter and
/// reservations are cleared here: the page that owned them is gone and no
/// completion callback can ever run (N8, 1.1.4).
pub fn rebuild_after_process_failure(app: &AppHandle) {
    let core = app.state::<AppCore>();
    save_window_state(app);
    let previous = core.phase_now();
    core.clear_destroy_allowed();
    core.set_summon_pending(false);
    core.set_rebuild_pending(false);
    downloads::window_destroyed();
    if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
        let unfocused = previous == Phase::Visible && !window.is_focused().unwrap_or(true);
        REBUILD_WITHOUT_FOCUS.store(unfocused, Ordering::SeqCst);
        if let Err(error) = window.destroy() {
            // The failed window may take itself away; the rebuild waits for it
            // either way.
            log::warn!("could not destroy the failed window: {error}");
        }
    }
    core.set_phase(Phase::Destroying);
    rebuild_window(app, rebuild_target(previous));
}

/// Builds the window again once the old one has really gone, and leaves it in
/// `target`. A fixed sleep was the wrong instrument: `create_window` returns
/// early while a window with the label is still registered, so the rebuild is
/// what actually waits and the phase must not say Visible before it can (N3).
fn rebuild_window(app: &AppHandle, target: RebuildTarget) {
    let handle = app.clone();
    let spawned = thread::Builder::new()
        .name("muse-rebuild".to_string())
        .spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while handle.get_webview_window(WINDOW_LABEL).is_some() {
                if std::time::Instant::now() > deadline {
                    log::warn!("the old window is still registered, so the rebuild stops");
                    return;
                }
                thread::sleep(Duration::from_millis(25));
            }
            let creator = handle.clone();
            let queued = handle.run_on_main_thread(move || {
                let phase = creator.state::<AppCore>().phase_now();
                let target = effective_rebuild_target(target, phase);
                if let Err(error) = create_window_in(&creator, target) {
                    log::error!("could not rebuild the window: {error}");
                    creator.state::<AppCore>().set_phase(Phase::Destroyed);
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

/// Shows the live window, or rebuilds it once an in flight destroy has finished.
fn recreate_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
        let core = app.state::<AppCore>();
        if core.destroy_in_flight() {
            // Keep the window hidden, leave the flag set, and hand the summon to
            // the destroyed event, which builds the window once the old one has
            // really gone. Rebuilding here would find the closing window still
            // registered and return without building anything (B12, N1).
            core.set_summon_pending(true);
            log::info!("a summon arrived while the destroy was in flight");
            return;
        }
        // A destroy may already be in flight for this window. Showing it without
        // clearing the flag would let that close land while the user is looking
        // at it. Cleared under the phase lock (B12).
        core.clear_destroy_allowed();
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        crate::webview_windows::resume(&window);
        return;
    }
    let handle = app.clone();
    thread::spawn(move || {
        let creator = handle.clone();
        let queued = handle.run_on_main_thread(move || {
            if let Err(error) = create_window(&creator) {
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

/// Changes and writes the config as one locked step.
pub fn change_config(app: &AppHandle, change: impl FnOnce(&mut Config)) {
    let core = app.state::<AppCore>();
    let (_, saved) = core.update_config(change);
    if let Err(error) = saved {
        log::warn!("could not save the config: {error}");
    }
}

pub fn save_window_state(app: &AppHandle) {
    // Mini geometry never overwrites the saved normal geometry.
    if mini_active() {
        return;
    }
    let Some(window) = app.get_webview_window(WINDOW_LABEL) else {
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

    change_config(app, |config| {
        let next = config.active_window().observed(maximized, size, position);
        config.record_active_window(next);
    });
}

/// Move and resize events arrive in bursts during a drag. Geometry is saved
/// once the burst settles, at most one config write per settle window, with
/// the final geometry kept. That is what makes geometry survive a hard kill
/// or a crash before any hide, not just a clean quit.
const SETTLE_WINDOW: Duration = Duration::from_millis(500);
static SETTLE_GENERATION: AtomicU64 = AtomicU64::new(0);
static SETTLE_WORKER: AtomicBool = AtomicBool::new(false);

/// The trailing edge rule as a pure function: write only when no newer move
/// or resize arrived during the settle window.
pub fn settle_should_write(scheduled_generation: u64, current_generation: u64) -> bool {
    scheduled_generation == current_generation
}

fn schedule_settled_save(app: &AppHandle) {
    if mini_active() {
        return;
    }
    SETTLE_GENERATION.fetch_add(1, Ordering::SeqCst);
    if SETTLE_WORKER.swap(true, Ordering::SeqCst) {
        return;
    }
    let handle = app.clone();
    let spawned = thread::Builder::new()
        .name("muse-window-settle".to_string())
        .spawn(move || loop {
            let seen = SETTLE_GENERATION.load(Ordering::SeqCst);
            thread::sleep(SETTLE_WINDOW);
            if !settle_should_write(seen, SETTLE_GENERATION.load(Ordering::SeqCst)) {
                continue;
            }
            let creator = handle.clone();
            if let Err(error) = handle.run_on_main_thread(move || {
                save_window_state(&creator);
            }) {
                log::warn!("could not queue the settled window save: {error}");
            }
            if settle_should_write(seen, SETTLE_GENERATION.load(Ordering::SeqCst)) {
                SETTLE_WORKER.store(false, Ordering::SeqCst);
                // A move that landed while the worker was finishing saw the
                // worker flag up and did not spawn. Pick it up here instead
                // of losing the final geometry.
                if !settle_should_write(seen, SETTLE_GENERATION.load(Ordering::SeqCst)) {
                    schedule_settled_save(&handle);
                }
                break;
            }
        });
    if let Err(error) = spawned {
        SETTLE_WORKER.store(false, Ordering::SeqCst);
        log::warn!("could not start the window settle thread: {error}");
    }
}

pub fn on_window_event(window: &Window, event: &WindowEvent) {
    let app = window.app_handle();
    // Only the primary window is handled here. A secondary profile
    // window must not fall into these handlers, which operate on the
    // primary slot, until they take the window's own slot (issue #7,
    // docs/multi-window.md).
    if window.label() != app.state::<AppCore>().primary_label() {
        return;
    }
    match event {
        WindowEvent::CloseRequested { api, .. } => {
            let core = app.state::<AppCore>();
            if core.take_destroy_allowed() {
                save_window_state(app);
                core.set_phase(Phase::Destroyed);
                log::info!("window destroyed");
                // The page and any download it was running go with the window, so
                // the counter that holds a destroy cannot outlive it (N8).
                crate::downloads::window_destroyed();
                HOLD_LOGGED.store(false, Ordering::SeqCst);
                if core.take_summon_pending() {
                    log::info!(
                        "a summon waited for this destroy, rebuilding once the window is gone"
                    );
                    // Building here would find the closing window still
                    // registered and return without a window (B12, N1).
                    core.set_rebuild_target(Some(RebuildTarget::Visible));
                    core.set_rebuild_pending(true);
                    core.set_phase(Phase::Destroying);
                }
                return;
            }
            api.prevent_close();
            first_hide_notice(app);
            hide_to_tray(app);
        }
        WindowEvent::Destroyed => {
            // The strips overlay this window and own nothing of their
            // own, so they go with it. A rebuild recreates them.
            shell_chrome::close_overlays(app);
            command_palette::close_window(app);
            let core = app.state::<AppCore>();
            if core.take_rebuild_pending() {
                let target = core.take_rebuild_target().unwrap_or(RebuildTarget::Visible);
                log::info!("the window is gone, rebuilding it as {target:?}");
                rebuild_window(app, target);
            }
        }
        WindowEvent::Resized(_) if window.is_minimized().unwrap_or(false) => {
            shell_chrome::hide_overlays(app);
            command_palette::hide(app);
            let core = app.state::<AppCore>();
            if core.phase_now() == Phase::Visible {
                log::info!("window minimized, suspending the webview");
                let actions = core.dispatch(Event::Minimize);
                for action in actions {
                    apply(app, action);
                }
            }
        }
        WindowEvent::Moved(_) => {
            schedule_settled_save(app);
            // The strips track the window they overlay. Sync is a
            // no-op while compact mode is off.
            shell_chrome::sync(app);
            command_palette::sync(app);
        }
        WindowEvent::Resized(_) => {
            // Double clicking the strip title bar maximises it. That is the
            // shell-only expand gesture: a click on the page itself cannot
            // be seen without injecting a script, which this project does
            // not do for window management.
            if mini_active() && window.is_maximized().unwrap_or(false) {
                expand_mini(app);
                return;
            }
            schedule_settled_save(app);
            // Restored from the taskbar without a summon: the webview was
            // suspended on the way down and needs to come back (B8).
            let core = app.state::<AppCore>();
            if core.phase_now() == Phase::Minimized {
                log::info!("window restored, resuming the webview");
                let actions = core.dispatch(Event::Summon);
                for action in actions {
                    apply(app, action);
                }
            }
            shell_chrome::sync(app);
            command_palette::sync(app);
        }
        WindowEvent::Focused(true) => {
            // The main window taking focus while the palette is
            // open means the user clicked the page: dismiss it.
            command_palette::on_main_focused(app);
            shell_chrome::sync(app);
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

fn first_hide_notice(app: &AppHandle) {
    let core = app.state::<AppCore>();
    first_hide_notice_steps(
        core.config_snapshot().first_hide_notice_shown,
        || change_config(app, |config| config.first_hide_notice_shown = true),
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

fn start_threshold_watch(app: AppHandle) {
    thread::spawn(move || loop {
        thread::sleep(Duration::from_secs(15));
        {
            let core = app.state::<AppCore>();
            let config = core.config_snapshot();
            if !config.destroy_enabled || core.phase_now() != Phase::HiddenSuspended {
                HOLD_LOGGED.store(false, Ordering::SeqCst);
                continue;
            }
            let since = core.hidden_since();
            let Some(since) = since else {
                continue;
            };
            let threshold = Duration::from_secs(u64::from(config.hidden_threshold_minutes) * 60);
            if since.elapsed() < threshold {
                continue;
            }
            // A download in flight is a user waiting on the window that will
            // run the page's completion callback. Destroying it loses the
            // download (B23). The line is written once per hidden period, not
            // every fifteen seconds for the length of a large download (N8).
            if crate::downloads::downloads_in_flight() {
                if !HOLD_LOGGED.swap(true, Ordering::SeqCst) {
                    log::info!("threshold reached, but a download is still running");
                }
                continue;
            }
            HOLD_LOGGED.store(false, Ordering::SeqCst);
            log::info!(
                "hidden for {} minutes, destroying the webview",
                config.hidden_threshold_minutes
            );
            let actions = core.dispatch(Event::Threshold);
            for action in actions {
                apply(&app, action);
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
                WINDOW_LABEL.to_string(),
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
            ),
        );
        core.rearm_hidden();
        let actions = core.dispatch(Event::Threshold);
        assert_eq!(actions, vec![Action::Destroy]);
        // The flag is already up the instant dispatch returns. A summon at this
        // point must queue instead of showing the closing window.
        assert!(core.destroy_in_flight());
        assert_eq!(core.phase_now(), Phase::Destroying);
        assert!(core.take_destroy_allowed());
        assert!(!core.destroy_in_flight());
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
}
