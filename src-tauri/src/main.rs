#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app_identity;
mod command_palette;
mod config;
mod dialogs;
mod downloads;
mod hotkeys;
mod hud;
mod logging;
mod navigation;
mod notify;
// Palette constants also serve the HTML pages, which repeat the
// hex values by hand, so not every constant has a Rust caller yet.
#[allow(dead_code)]
mod palette;
mod permissions;
// Profile registry module; wired into setup in the next slice.
#[allow(dead_code)]
mod profiles;
mod ram;
mod report;
mod screenshot;
mod shell_chrome;
#[allow(clippy::all)]
mod state;
#[allow(clippy::all)]
mod tray;
mod updater;
mod webview_hooks;
mod webview_windows;
#[allow(clippy::all)]
mod windowing;
#[allow(clippy::all)]
mod windows;
mod zoom;

fn main() {
    // The logger and the panic hook come before anything that can fail or
    // panic, so a broken start still leaves a log and a crash trace (B2, B3).
    logging::install_panic_hook();
    let log_dir = logging::default_log_dir();
    logging::init(&log_dir);
    log::info!("Ruse {} starting", env!("CARGO_PKG_VERSION"));

    tauri::Builder::default()
        // The single instance plugin has to be first so a second launch reaches it.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            log::info!("second launch detected, summoning the window");
            windowing::summon(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![state::AUTOSTART_ARG]),
        ))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    hotkeys::on_shortcut(app, shortcut, event);
                })
                .build(),
        )
        .setup(|app| {
            app_identity::install(app.handle());
            windowing::setup(app.handle())?;
            updater::start(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            windowing::on_window_event(window, event);
        })
        // Shell chrome context menu picks share the app menu handler.
        // The chrome ids are prefixed, so tray rows pass through here
        // untouched and are handled by the tray itself.
        .on_menu_event(|app, event| {
            shell_chrome::on_menu_event(app, event.id().as_ref());
        })
        .build(tauri::generate_context!())
        .expect("failed to build the Ruse application")
        .run(|app, event| {
            windowing::on_run_event(app, &event);
        });
}
