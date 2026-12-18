use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use tauri::menu::{CheckMenuItem, Menu, MenuBuilder, MenuItem, PredefinedMenuItem, SubmenuBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_autostart::ManagerExt;

use crate::state::AppCore;
use crate::{dialogs, hud, profiles, ram, report, shell_chrome, updater, windowing, zoom};

const TRAY_ID: &str = "muse-tray";

pub struct TrayHandles {
    pub destroy_enabled: Mutex<CheckMenuItem<Wry>>,
    /// Greyed out while destroy is disabled.
    pub destroy_now: Mutex<MenuItem<Wry>>,
    pub start_with_windows: Mutex<CheckMenuItem<Wry>>,
    pub update_checks: Mutex<CheckMenuItem<Wry>>,
    pub download_dialog: Mutex<CheckMenuItem<Wry>>,
    pub quiet: Mutex<CheckMenuItem<Wry>>,
    /// Last measured memory for the tooltip, cleared on a failed read
    /// so the tooltip never carries a stale number.
    pub memory_bytes: Mutex<Option<u64>>,
    pub always_on_top: Mutex<CheckMenuItem<Wry>>,
    pub mini: Mutex<CheckMenuItem<Wry>>,
    /// Disabled line showing the last measured memory, or no number at all.
    pub memory: Mutex<MenuItem<Wry>>,
    /// Disabled line showing provider reachability, or why there is none.
    pub status: Mutex<MenuItem<Wry>>,
    /// One entry per zoom step, in menu order: the factor and its check item.
    pub zoom: Mutex<Vec<(f64, CheckMenuItem<Wry>)>>,
    /// One entry per profile, in menu order: id, display name, and the check
    /// item whose label gains the disk usage once it has been measured.
    pub profiles: Mutex<Vec<(String, String, CheckMenuItem<Wry>)>>,
}

/// Builds the whole tray menu and the handles that go with it. Profile
/// changes rebuild the menu from scratch and install it on the live tray
/// icon, because items cannot be inserted or removed in place.
fn build_menu(app: &AppHandle) -> tauri::Result<(Menu<Wry>, TrayHandles)> {
    let config = app.state::<AppCore>().config_snapshot();

    let open = MenuItem::with_id(app, "open", "Open Ruse", true, None::<&str>)?;
    let screenshot = MenuItem::with_id(
        app,
        "screenshot",
        "Screenshot to clipboard",
        true,
        None::<&str>,
    )?;
    let destroy_enabled = CheckMenuItem::with_id(
        app,
        "destroy-enabled",
        "Enable destroy",
        true,
        config.destroy_enabled,
        None::<&str>,
    )?;
    let start_with_windows = CheckMenuItem::with_id(
        app,
        "start-with-windows",
        "Start with Windows",
        true,
        config.start_with_windows,
        None::<&str>,
    )?;
    let check_updates = MenuItem::with_id(
        app,
        "check-updates",
        "Check for updates",
        true,
        None::<&str>,
    )?;
    let download_dialog = CheckMenuItem::with_id(
        app,
        "download-dialog",
        "Download complete dialog",
        true,
        config.download_complete_dialog,
        None::<&str>,
    )?;
    let quiet = CheckMenuItem::with_id(
        app,
        "notifications-quiet",
        "Quiet notifications (this profile)",
        true,
        config.notifications_quiet,
        None::<&str>,
    )?;
    let update_checks = CheckMenuItem::with_id(
        app,
        "check-updates-auto",
        "Check for updates automatically",
        true,
        config.update_check_enabled,
        None::<&str>,
    )?;
    let always_on_top = CheckMenuItem::with_id(
        app,
        "always-on-top",
        "Always on top",
        true,
        config.always_on_top,
        None::<&str>,
    )?;
    let mini = CheckMenuItem::with_id(
        app,
        "mini-mode",
        "Mini mode",
        true,
        windowing::mini_active(app),
        None::<&str>,
    )?;
    let send_log = MenuItem::with_id(app, "send-log", "Save log for support", true, None::<&str>)?;
    let downloads = MenuItem::with_id(
        app,
        "downloads-folder",
        "Open Downloads folder",
        true,
        None::<&str>,
    )?;
    let destroy_now = MenuItem::with_id(
        app,
        "destroy-now",
        "Destroy now",
        config.destroy_enabled,
        None::<&str>,
    )?;
    // No number is shown before the first successful read, and a failed
    // read clears it again, so the line never shows a stale figure.
    let memory = MenuItem::with_id(
        app,
        "memory",
        "Memory: not measured yet",
        false,
        None::<&str>,
    )?;
    let status = MenuItem::with_id(
        app,
        "status",
        if config.hud_status_endpoint.is_some() {
            "Status: not checked yet"
        } else {
            "Status: not configured"
        },
        false,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "Quit Ruse", true, None::<&str>)?;
    let first_separator = PredefinedMenuItem::separator(app)?;
    let second_separator = PredefinedMenuItem::separator(app)?;

    let mut zoom_items: Vec<(f64, CheckMenuItem<Wry>)> = Vec::new();
    let mut zoom_menu = SubmenuBuilder::new(app, "Zoom");
    for factor in zoom::STEPS {
        let item = CheckMenuItem::with_id(
            app,
            format!("zoom-{}", zoom::percent(factor)),
            format!("{}%", zoom::percent(factor)),
            true,
            zoom::is_current(config.zoom_factor, factor),
            None::<&str>,
        )?;
        zoom_menu = zoom_menu.item(&item);
        zoom_items.push((factor, item));
    }
    let zoom_menu = zoom_menu.build()?;

    let registry = app.state::<AppCore>().registry_snapshot();
    let mut profile_items: Vec<(String, String, CheckMenuItem<Wry>)> = Vec::new();
    let mut profiles_menu = SubmenuBuilder::new(app, "Profiles");
    for (index, profile) in registry.profiles.iter().enumerate() {
        let label = profiles::switcher_label(profile, &registry.active_id, index + 1);
        let item = CheckMenuItem::with_id(
            app,
            format!("profile-switch:{}", profile.id),
            &label,
            true,
            profile.id == registry.active_id,
            None::<&str>,
        )?;
        profiles_menu = profiles_menu.item(&item);
        profile_items.push((profile.id.clone(), label, item));
    }
    let profiles_separator = PredefinedMenuItem::separator(app)?;
    let profile_new = MenuItem::with_id(
        app,
        "profile-new",
        "Add account\u{2026}",
        true,
        None::<&str>,
    )?;
    let mut rename_items: Vec<MenuItem<Wry>> = Vec::new();
    let mut rename_menu = SubmenuBuilder::new(app, "Rename profile");
    for profile in &registry.profiles {
        let item = MenuItem::with_id(
            app,
            format!("profile-rename:{}", profile.id),
            &profile.name,
            true,
            None::<&str>,
        )?;
        rename_menu = rename_menu.item(&item);
        rename_items.push(item);
    }
    let rename_menu = rename_menu.build()?;
    let mut delete_items: Vec<MenuItem<Wry>> = Vec::new();
    let mut delete_menu = SubmenuBuilder::new(app, "Delete profile");
    for profile in registry
        .profiles
        .iter()
        .filter(|p| p.id != registry.active_id && p.id != profiles::DEFAULT_ID)
    {
        let item = MenuItem::with_id(
            app,
            format!("profile-delete:{}", profile.id),
            &profile.name,
            true,
            None::<&str>,
        )?;
        delete_menu = delete_menu.item(&item);
        delete_items.push(item);
    }
    let _delete_none = if delete_items.is_empty() {
        let item = MenuItem::with_id(
            app,
            "profile-delete-none",
            "No profiles to delete",
            false,
            None::<&str>,
        )?;
        delete_menu = delete_menu.item(&item);
        Some(item)
    } else {
        None
    };
    let delete_menu = delete_menu.build()?;
    // The accent picker edits the active profile only, and says so.
    // Presets carry their hex in the label, so the stored value is
    // never a surprise, and a custom hex goes through the same
    // validation as a hand edited registry.
    let active_accent = profiles::active_profile(&registry)
        .and_then(|profile| profiles::normalize_accent(&profile.accent));
    let mut accent_items: Vec<CheckMenuItem<Wry>> = Vec::new();
    let mut accent_menu = SubmenuBuilder::new(app, "Accent colour (active profile)");
    for (preset, name) in profiles::ACCENT_PRESETS
        .iter()
        .zip(profiles::ACCENT_PRESET_NAMES.iter())
    {
        let item = CheckMenuItem::with_id(
            app,
            format!("profile-accent:{preset}"),
            format!("{name} {preset}"),
            true,
            active_accent.as_deref() == Some(*preset),
            None::<&str>,
        )?;
        accent_menu = accent_menu.item(&item);
        accent_items.push(item);
    }
    let accent_separator = PredefinedMenuItem::separator(app)?;
    let accent_custom = MenuItem::with_id(
        app,
        "profile-accent-custom",
        "Custom hex\u{2026}",
        true,
        None::<&str>,
    )?;
    let accent_menu = accent_menu
        .item(&accent_separator)
        .item(&accent_custom)
        .build()?;
    let profiles_separator_two = PredefinedMenuItem::separator(app)?;
    let switch_note = MenuItem::with_id(
        app,
        "profile-switch-note",
        "Switching profiles restarts Ruse",
        false,
        None::<&str>,
    )?;
    let profiles_menu = profiles_menu
        .item(&profiles_separator)
        .item(&profile_new)
        .item(&rename_menu)
        .item(&delete_menu)
        .item(&accent_menu)
        .item(&profiles_separator_two)
        .item(&switch_note)
        .build()?;

    let menu = MenuBuilder::new(app)
        .items(&[
            &open,
            &screenshot,
            &first_separator,
            &destroy_enabled,
            &start_with_windows,
            &download_dialog,
            &quiet,
            &zoom_menu,
            &profiles_menu,
            &check_updates,
            &update_checks,
            &always_on_top,
            &mini,
            &send_log,
            &downloads,
            &memory,
            &status,
            &destroy_now,
            &second_separator,
            &quit,
        ])
        .build()?;

    Ok((
        menu,
        TrayHandles {
            destroy_enabled: Mutex::new(destroy_enabled),
            destroy_now: Mutex::new(destroy_now),
            start_with_windows: Mutex::new(start_with_windows),
            update_checks: Mutex::new(update_checks),
            download_dialog: Mutex::new(download_dialog),
            quiet: Mutex::new(quiet),
            memory_bytes: Mutex::new(None),
            always_on_top: Mutex::new(always_on_top),
            memory: Mutex::new(memory),
            zoom: Mutex::new(zoom_items),
            mini: Mutex::new(mini),
            status: Mutex::new(status),
            profiles: Mutex::new(profile_items),
        },
    ))
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let (menu, handles) = build_menu(app)?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(profile_tooltip(app, None))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            on_menu(app, event.id().as_ref());
        })
        .on_tray_icon_event(|tray, event| {
            match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } => {
                    windowing::toggle_from_tray(tray.app_handle());
                }
                TrayIconEvent::Click {
                    button: MouseButton::Right,
                    button_state: MouseButtonState::Up,
                    ..
                } => {
                    // Opening the menu refreshes the memory line. The read
                    // runs on a worker thread so the menu is not blocked,
                    // and the fresh number lands when the read finishes.
                    ram::refresh(tray.app_handle());
                    hud::refresh(tray.app_handle());
                }
                _ => {}
            }
        });

    if let Some(icon) = accent_icon(app) {
        builder = builder.icon(icon);
    } else if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    app.manage(handles);
    refresh_profile_sizes(app);
    Ok(())
}

/// Rebuilds the tray menu after a profile change and installs it on the
/// existing tray icon. Runs on the main thread, where menu construction
/// belongs; callers on dialog threads hand over through here.
pub fn refresh_profiles_menu(app: &AppHandle) {
    let app = app.clone();
    let _ = app.clone().run_on_main_thread(move || {
        let (menu, fresh) = match build_menu(&app) {
            Ok(pair) => pair,
            Err(error) => {
                log::warn!("could not rebuild the tray menu: {error}");
                return;
            }
        };
        match app.tray_by_id(TRAY_ID) {
            Some(tray) => {
                if let Err(error) = tray.set_menu(Some(menu)) {
                    log::warn!("could not install the rebuilt tray menu: {error}");
                    return;
                }
            }
            None => {
                log::warn!("no tray icon to install the rebuilt menu on");
                return;
            }
        }
        if let Some(handles) = app.try_state::<TrayHandles>() {
            *handles.destroy_enabled.lock().expect("tray lock") =
                fresh.destroy_enabled.into_inner().expect("tray lock");
            *handles.destroy_now.lock().expect("tray lock") =
                fresh.destroy_now.into_inner().expect("tray lock");
            *handles.start_with_windows.lock().expect("tray lock") =
                fresh.start_with_windows.into_inner().expect("tray lock");
            *handles.update_checks.lock().expect("tray lock") =
                fresh.update_checks.into_inner().expect("tray lock");
            *handles.download_dialog.lock().expect("tray lock") =
                fresh.download_dialog.into_inner().expect("tray lock");
            *handles.quiet.lock().expect("tray lock") =
                fresh.quiet.into_inner().expect("tray lock");
            *handles.always_on_top.lock().expect("tray lock") =
                fresh.always_on_top.into_inner().expect("tray lock");
            *handles.memory.lock().expect("tray lock") =
                fresh.memory.into_inner().expect("tray lock");
            *handles.zoom.lock().expect("tray lock") = fresh.zoom.into_inner().expect("tray lock");
            *handles.mini.lock().expect("tray lock") = fresh.mini.into_inner().expect("tray lock");
            *handles.status.lock().expect("tray lock") =
                fresh.status.into_inner().expect("tray lock");
            *handles.profiles.lock().expect("tray lock") =
                fresh.profiles.into_inner().expect("tray lock");
        }
        // The rebuilt menu starts with no memory number and the config's
        // view of autostart; put both back on what is actually true.
        ram::refresh(&app);
        hud::refresh(&app);
        if let Ok(actual) = app.autolaunch().is_enabled() {
            sync_start_with_windows(&app, actual);
        }
        refresh_profile_sizes(&app);
        // The account rail renders from the same registry, so a
        // profile change refreshes the strips beside the tray.
        // With compact mode off this closes nothing that exists
        // and the stock shell is untouched.
        shell_chrome::sync(&app);
    });
}

/// Measures each profile's disk usage on a worker thread and adds it to the
/// menu labels. A recursive walk of a WebView2 tree must not block the menu;
/// a failed walk simply leaves that label without a size.
fn refresh_profile_sizes(app: &AppHandle) {
    let app = app.clone();
    thread::spawn(move || {
        let core = app.state::<AppCore>();
        let root = core.paths.root.clone();
        let registry = core.registry_snapshot();
        let sizes: Vec<(String, Option<u64>)> = registry
            .profiles
            .iter()
            .map(|p| (p.id.clone(), profiles::disk_usage(&root, &p.id)))
            .collect();
        let Some(handles) = app.try_state::<TrayHandles>() else {
            return;
        };
        let Ok(items) = handles.profiles.lock() else {
            return;
        };
        for (id, name, item) in items.iter() {
            if let Some((_, Some(bytes))) = sizes.iter().find(|(size_id, _)| size_id == id) {
                let label = format!("{name} \u{2014} {}", profiles::human_size(*bytes));
                if let Err(error) = item.set_text(label) {
                    log::warn!("could not set a profile size label: {error}");
                }
            }
        }
    });
}

fn profile_name(app: &AppHandle, id: &str) -> Option<String> {
    app.state::<AppCore>()
        .registry_snapshot()
        .profiles
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.name.clone())
}

/// Asks before switching when a window is live, then switches. The
/// shell cannot see whether the page holds an unsent draft without
/// reading the page, which it never does, so the warning is honest
/// about the risk instead of claiming a draft exists. With no live
/// window there is no draft to lose and no dialog.
pub fn switch_profile(app: &AppHandle, id: &str) {
    let core = app.state::<AppCore>();
    let registry = core.registry_snapshot();
    if registry.active_id == id || !registry.profiles.iter().any(|p| p.id == id) {
        switch_profile_now(app, id);
        return;
    }
    if core.phase_now() == crate::state::Phase::Destroyed {
        switch_profile_now(app, id);
        return;
    }
    let target = profile_name(app, id).unwrap_or_else(|| id.to_string());
    let app = app.clone();
    let id = id.to_string();
    thread::spawn(move || {
        let confirmed = dialogs::confirm(
            "Ruse profiles",
            &format!(
                "Switch to \"{target}\"? Ruse will restart, and an unsent draft in the current profile will be lost."
            ),
        );
        if confirmed {
            let app = app.clone();
            let _ = app
                .clone()
                .run_on_main_thread(move || switch_profile_now(&app, &id));
        }
    });
}

/// Switches the active profile and restarts, so setup resolves the new
/// profile's paths from a clean state. The current config is saved first and
/// the registry change is persisted before the restart is requested.
pub fn switch_profile_now(app: &AppHandle, id: &str) {
    let core = app.state::<AppCore>();
    let registry = core.registry_snapshot();
    if registry.active_id == id {
        return;
    }
    if !registry.profiles.iter().any(|p| p.id == id) {
        log::warn!("switch to unknown profile {id} refused");
        return;
    }
    if let Err(error) =
        crate::config::save(&core.primary_paths().config_file, &core.config_snapshot())
    {
        log::warn!("could not save the config before switching profiles: {error}");
    }
    let id_owned = id.to_string();
    let (_, saved) = core.update_registry(|registry| {
        registry.active_id = id_owned.clone();
        if let Some(profile) = registry.profiles.iter_mut().find(|p| p.id == id_owned) {
            profile.last_used = profiles::now();
        }
    });
    if let Err(error) = saved {
        log::warn!("could not save the profile registry: {error}");
        dialogs::tell(
            "Ruse profiles",
            &format!("The profile switch could not be saved: {error}"),
        );
        return;
    }
    log::info!("switching to profile {id}, restarting");
    app.restart();
}

/// Cycles to the next profile, for the global hotkey. With one
/// profile there is nowhere to go and nothing happens.
pub fn cycle_profile(app: &AppHandle) {
    let registry = app.state::<AppCore>().registry_snapshot();
    match profiles::cycle_target(&registry) {
        Some(profile) => switch_profile(app, &profile.id),
        None => log::info!("profile cycle hotkey pressed with a single profile, nothing to do"),
    }
}

/// Switches to the profile at a one based position, for
/// Ctrl+Shift+1 to Ctrl+Shift+9 inside the window. A position with
/// no profile does nothing; the key handler leaves such keys
/// unhandled before this is reached.
pub fn switch_to_position(app: &AppHandle, position: usize) {
    let registry = app.state::<AppCore>().registry_snapshot();
    if let Some(profile) = profiles::profile_at_position(&registry, position) {
        switch_profile(app, &profile.id);
    }
}

pub fn new_profile_flow(app: AppHandle) {
    thread::spawn(move || {
        let Some(entered) = dialogs::ask_text("New profile", "Profile name:", "") else {
            return;
        };
        let name = entered.trim();
        if name.is_empty() {
            dialogs::tell("Ruse profiles", "A profile name cannot be empty.");
            return;
        }
        let core = app.state::<AppCore>();
        let seed = core.config_snapshot();
        let created = {
            let mut registry = core.registry.lock().expect("registry lock");
            profiles::create(&core.paths.root, &mut registry, name, &seed)
        };
        match created {
            Ok(profile) => {
                log::info!("created profile {} ({})", profile.name, profile.id);
                refresh_profiles_menu(&app);
                let switch = dialogs::confirm(
                    "Ruse profiles",
                    &format!(
                        "Profile \"{}\" was created. Switch to it now? Ruse will restart, an unsent draft in the current profile will be lost, and the new profile starts signed out.",
                        profile.name
                    ),
                );
                if switch {
                    let app = app.clone();
                    let id = profile.id.clone();
                    let _ = app
                        .clone()
                        .run_on_main_thread(move || switch_profile_now(&app, &id));
                }
            }
            Err(error) => {
                log::warn!("could not create profile {name}: {error}");
                dialogs::tell(
                    "Ruse profiles",
                    &format!("The profile could not be created: {error}"),
                );
            }
        }
    });
}

pub(crate) fn rename_profile_flow(app: AppHandle, id: String) {
    thread::spawn(move || {
        let Some(current) = profile_name(&app, &id) else {
            return;
        };
        let Some(entered) = dialogs::ask_text("Rename profile", "Profile name:", &current) else {
            return;
        };
        let name = entered.trim();
        if name.is_empty() {
            dialogs::tell("Ruse profiles", "A profile name cannot be empty.");
            return;
        }
        let core = app.state::<AppCore>();
        let (renamed, saved) =
            core.update_registry(|registry| profiles::rename(registry, &id, name));
        match (renamed, saved) {
            (Ok(()), Ok(())) => refresh_profiles_menu(&app),
            (Err(error), _) => dialogs::tell(
                "Ruse profiles",
                &format!("The profile could not be renamed: {error}"),
            ),
            (_, Err(error)) => dialogs::tell(
                "Ruse profiles",
                &format!("The new name could not be saved: {error}"),
            ),
        }
    });
}

pub(crate) fn delete_profile_flow(app: AppHandle, id: String) {
    thread::spawn(move || {
        let Some(name) = profile_name(&app, &id) else {
            return;
        };
        if !dialogs::confirm_delete_profile(&name) {
            return;
        }
        let core = app.state::<AppCore>();
        let deleted = {
            let mut registry = core.registry.lock().expect("registry lock");
            profiles::delete(&core.paths.root, &mut registry, &id)
        };
        match deleted {
            Ok(()) => {
                log::info!("deleted profile {name} ({id})");
                refresh_profiles_menu(&app);
            }
            Err(error) => {
                log::warn!("could not delete profile {name}: {error}");
                dialogs::tell(
                    "Ruse profiles",
                    &format!("The profile could not be deleted: {error}"),
                );
                refresh_profiles_menu(&app);
            }
        }
    });
}

/// Applies an accent colour to one profile, persists it, and
/// refreshes the tray menu and the account rail. The window border
/// and tray icon are repainted in place only when the profile is the
/// active one, since they paint the active profile. No restart: the
/// accent is shell paint, not profile data. The tray menu edits the
/// active profile through here; the rail menu names its own profile.
pub(crate) fn set_profile_accent(app: &AppHandle, id: &str, accent: &str) {
    let core = app.state::<AppCore>();
    let is_active = core.registry_snapshot().active_id == id;
    let (result, saved) =
        core.update_registry(|registry| profiles::set_accent(registry, id, accent));
    match (result, saved) {
        (Ok(()), Ok(())) => {
            log::info!("accent colour for profile {id} set to {accent}");
            if is_active {
                windowing::repaint_window_frame(app);
                refresh_accent_icon(app);
            }
            refresh_profiles_menu(app);
        }
        (Err(error), _) => dialogs::tell(
            "Ruse profiles",
            &format!("That accent colour was not accepted: {error}"),
        ),
        (_, Err(error)) => dialogs::tell(
            "Ruse profiles",
            &format!("The accent colour could not be saved: {error}"),
        ),
    }
}

pub(crate) fn custom_accent_flow(app: AppHandle, id: String) {
    thread::spawn(move || {
        let registry = app.state::<AppCore>().registry_snapshot();
        let Some(profile) = registry.profiles.iter().find(|profile| profile.id == id) else {
            return;
        };
        let current = profile.accent.clone();
        let prompt = format!("Hex colour for \"{}\", for example #4cc2ff:", profile.name);
        let Some(entered) = dialogs::ask_text("Accent colour", &prompt, &current) else {
            return;
        };
        let app = app.clone();
        let _ = app
            .clone()
            .run_on_main_thread(move || set_profile_accent(&app, &id, entered.trim()));
    });
}

/// Draws the accent as a filled square in the bottom right of the
/// tray icon, over a copy of the default icon pixels. Pure, so the
/// geometry is testable without a tray. A buffer that does not match
/// its dimensions is returned untouched rather than guessed at.
pub fn tint_icon_rgba(rgba: &mut [u8], width: u32, height: u32, accent: (u8, u8, u8)) {
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if width == 0 || height == 0 || rgba.len() != expected {
        return;
    }
    let side = (width.min(height) / 3).max(1);
    for y in (height - side)..height {
        for x in (width - side)..width {
            let index = ((y * width + x) * 4) as usize;
            rgba[index] = accent.0;
            rgba[index + 1] = accent.1;
            rgba[index + 2] = accent.2;
            rgba[index + 3] = 255;
        }
    }
}

/// The tray icon with the active profile accent drawn on it, or
/// `None` when there is no default icon or no valid accent, in which
/// case the plain icon is the honest fallback.
fn accent_icon(app: &AppHandle) -> Option<tauri::image::Image<'static>> {
    let registry = app.state::<AppCore>().registry_snapshot();
    let accent = profiles::active_profile(&registry)
        .and_then(|profile| profiles::parse_accent(&profile.accent))?;
    let icon = app.default_window_icon()?;
    let mut rgba = icon.rgba().to_vec();
    tint_icon_rgba(&mut rgba, icon.width(), icon.height(), accent);
    Some(tauri::image::Image::new_owned(
        rgba,
        icon.width(),
        icon.height(),
    ))
}

fn refresh_accent_icon(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    if let Err(error) = tray.set_icon(accent_icon(app)) {
        log::warn!("could not set the tray accent icon: {error}");
    }
}

/// Moves the checkmark to the factor in use, so the menu never shows two ticks
/// or none. Called from every zoom change, the tray itself included.
pub fn sync_zoom_checks(app: &AppHandle, factor: f64) {
    let Some(handles) = app.try_state::<TrayHandles>() else {
        return;
    };
    let Ok(items) = handles.zoom.lock() else {
        return;
    };
    for (step, item) in items.iter() {
        if let Err(error) = item.set_checked(zoom::is_current(factor, *step)) {
            log::warn!("could not move a zoom checkmark: {error}");
        }
    }
}

/// Updates the tray memory line. `None` clears any previous number, so a
/// failed read never leaves a stale figure in the menu.
pub fn set_memory_line(app: &AppHandle, bytes: Option<u64>) {
    let Some(handles) = app.try_state::<TrayHandles>() else {
        return;
    };
    let Ok(item) = handles.memory.lock() else {
        return;
    };
    let text = match bytes {
        Some(bytes) => format!("Memory: {} private working set", ram::format_mib(bytes)),
        None => "Memory: not measured yet".to_string(),
    };
    if let Err(error) = item.set_text(text) {
        log::warn!("could not update the tray memory line: {error}");
    }
    drop(item);
    if let Ok(mut stored) = handles.memory_bytes.lock() {
        *stored = bytes;
    }
    // The tooltip names the active profile and, once measured, the
    // memory. A failed read clears the number rather than leaving a
    // stale one on the tooltip.
    set_tooltip(app, &profile_tooltip(app, bytes));
}

/// The tray tooltip: the active profile, plus the measured memory
/// when there is a current number. Windows truncates long tooltips,
/// so the profile name is shortened to keep the whole line honest
/// instead of letting the memory fall off the end.
pub fn tooltip_text(profile_name: &str, position: Option<usize>, memory: Option<u64>) -> String {
    let shortcut = match position {
        Some(position) if (1..=9).contains(&position) => format!(" (Ctrl+Shift+{position})"),
        _ => String::new(),
    };
    let suffix = match memory {
        Some(bytes) => format!(" - {}", ram::format_mib(bytes)),
        None => String::new(),
    };
    let budget = 110usize.saturating_sub("Ruse - ".len() + shortcut.len() + suffix.len());
    let name: String = profile_name.chars().take(budget).collect();
    format!("Ruse - {name}{shortcut}{suffix}")
}

fn profile_tooltip(app: &AppHandle, memory: Option<u64>) -> String {
    let registry = app.state::<AppCore>().registry_snapshot();
    let name = profiles::active_profile(&registry)
        .map(|profile| profile.name.as_str())
        .unwrap_or("Default");
    let position = registry
        .profiles
        .iter()
        .position(|profile| profile.id == registry.active_id)
        .map(|index| index + 1);
    tooltip_text(name, position, memory)
}

/// Sets the tray tooltip. A missing tray or a refused call is logged, never
/// fatal: the tooltip is a courtesy, not part of the download itself.
pub fn set_tooltip(app: &AppHandle, text: &str) {
    match app.tray_by_id(TRAY_ID) {
        Some(tray) => {
            if let Err(error) = tray.set_tooltip(Some(text)) {
                log::warn!("could not set the tray tooltip: {error}");
            }
        }
        None => log::warn!("no tray icon to carry the tooltip: {text}"),
    }
}

/// Puts the profile tooltip back once a download notice has had its
/// run, with the last measured memory if there is one.
pub fn restore_tooltip_after(app: &AppHandle, delay: Duration) {
    let app = app.clone();
    thread::spawn(move || {
        thread::sleep(delay);
        let memory = app
            .try_state::<TrayHandles>()
            .and_then(|handles| handles.memory_bytes.lock().ok().and_then(|bytes| *bytes));
        set_tooltip(&app, &profile_tooltip(&app, memory));
    });
}

/// One tray menu pick. The command palette dispatches its
/// settings rows through here too, so a toggle has one path.
pub(crate) fn on_menu(app: &AppHandle, id: &str) {
    if let Some(profile_id) = id.strip_prefix("profile-switch:") {
        switch_profile(app, profile_id);
        return;
    }
    if let Some(profile_id) = id.strip_prefix("profile-rename:") {
        rename_profile_flow(app.clone(), profile_id.to_string());
        return;
    }
    if let Some(profile_id) = id.strip_prefix("profile-delete:") {
        delete_profile_flow(app.clone(), profile_id.to_string());
        return;
    }
    if let Some(accent) = id.strip_prefix("profile-accent:") {
        let active_id = app.state::<AppCore>().registry_snapshot().active_id;
        set_profile_accent(app, &active_id, accent);
        return;
    }
    match id {
        "profile-new" => new_profile_flow(app.clone()),
        "profile-accent-custom" => {
            let active_id = app.state::<AppCore>().registry_snapshot().active_id;
            custom_accent_flow(app.clone(), active_id);
        }
        "open" => windowing::summon(app),
        "screenshot" => windowing::screenshot_to_clipboard(app),
        "check-updates" => updater::check_from_menu(app),
        "check-updates-auto" => {
            let core = app.state::<AppCore>();
            let wanted = !core.config_snapshot().update_check_enabled;
            windowing::change_config(app, |config| config.update_check_enabled = wanted);
            log::info!("automatic update checks set to {wanted}");
            if let Some(handles) = app.try_state::<TrayHandles>() {
                if let Ok(item) = handles.update_checks.lock() {
                    let _ = item.set_checked(wanted);
                }
            }
        }
        "always-on-top" => {
            let core = app.state::<AppCore>();
            let wanted = !core.config_snapshot().always_on_top;
            windowing::change_config(app, |config| config.always_on_top = wanted);
            log::info!("always on top set to {wanted}");
            windowing::apply_always_on_top(app, wanted);
            if let Some(handles) = app.try_state::<TrayHandles>() {
                if let Ok(item) = handles.always_on_top.lock() {
                    let _ = item.set_checked(wanted);
                }
            }
        }
        "mini-mode" => windowing::toggle_mini(app),
        "send-log" => report::save_support_log(app),
        // The gate lives in `windowing::destroy_now` (AppCore::destroy_now_refusal).
        "destroy-now" => windowing::destroy_now(app),
        "destroy-enabled" => {
            let core = app.state::<AppCore>();
            let wanted = !core.config_snapshot().destroy_enabled;
            windowing::change_config(app, |config| config.destroy_enabled = wanted);
            log::info!("destroy enabled set to {wanted}");
            // The checkmark and Destroy now move together: greyed out and
            // unclickable while the window is protected.
            sync_destroy_items(app, wanted);
            if wanted && core.phase_now() == crate::state::Phase::HiddenSuspended {
                log::info!("destroy enabled; the threshold applies from its next tick");
            }
        }
        "start-with-windows" => {
            let core = app.state::<AppCore>();
            let wanted = !core.config_snapshot().start_with_windows;
            let result = if wanted {
                app.autolaunch().enable()
            } else {
                app.autolaunch().disable()
            };
            match result {
                Ok(()) => {
                    windowing::change_config(app, |config| config.start_with_windows = wanted);
                    log::info!("start with windows set to {wanted}");
                    if let Some(handles) = app.try_state::<TrayHandles>() {
                        if let Ok(item) = handles.start_with_windows.lock() {
                            let _ = item.set_checked(wanted);
                        }
                    }
                }
                Err(error) => {
                    log::warn!("could not change start with windows: {error}");
                    // muda may have already flipped the checkmark to match the
                    // click. Put it back on the state Windows actually has, so
                    // the menu does not promise an autostart that does not
                    // exist (B13).
                    let actual = app.autolaunch().is_enabled().unwrap_or(wanted);
                    if let Some(handles) = app.try_state::<TrayHandles>() {
                        if let Ok(item) = handles.start_with_windows.lock() {
                            let _ = item.set_checked(actual);
                        }
                    }
                    crate::notify::toast(
                        app,
                        "Ruse start with Windows",
                        &format!("Windows refused the change: {error}"),
                    );
                }
            }
        }
        "download-dialog" => {
            let core = app.state::<AppCore>();
            let wanted = !core.config_snapshot().download_complete_dialog;
            windowing::change_config(app, |config| config.download_complete_dialog = wanted);
            log::info!("download complete dialog set to {wanted}");
            if let Some(handles) = app.try_state::<TrayHandles>() {
                if let Ok(item) = handles.download_dialog.lock() {
                    let _ = item.set_checked(wanted);
                }
            }
        }
        "notifications-quiet" => {
            let core = app.state::<AppCore>();
            let wanted = !core.config_snapshot().notifications_quiet;
            windowing::change_config(app, |config| config.notifications_quiet = wanted);
            log::info!("quiet notifications for this profile set to {wanted}");
            if let Some(handles) = app.try_state::<TrayHandles>() {
                if let Ok(item) = handles.quiet.lock() {
                    let _ = item.set_checked(wanted);
                }
            }
        }
        "downloads-folder" => {
            let dir = app.state::<AppCore>().downloads_dir.clone();
            let target = dir.to_string_lossy().to_string();
            if let Err(error) =
                tauri_plugin_opener::OpenerExt::opener(app).open_path(target, None::<&str>)
            {
                log::warn!("could not open downloads folder: {error}");
            }
        }
        id if id.starts_with("zoom-") => {
            let percent = id
                .strip_prefix("zoom-")
                .and_then(|value| value.parse::<i64>().ok());
            match percent {
                Some(percent) => {
                    zoom::set(app, zoom::from_percent(percent), "tray menu");
                }
                None => log::warn!("unknown zoom menu id {id}"),
            }
        }
        "quit" => windowing::quit(app),
        _ => {}
    }
}

/// Puts the Start with Windows checkmark on the state the registry actually
/// has. Called after any autostart change, successful or not, so the menu can
/// not end up promising an entry Windows refused to write.
pub fn sync_start_with_windows(app: &AppHandle, enabled: bool) {
    if let Some(handles) = app.try_state::<TrayHandles>() {
        if let Ok(item) = handles.start_with_windows.lock() {
            let _ = item.set_checked(enabled);
        }
    }
}

/// Moves the Enable destroy checkmark and the Destroy now greyed out state
/// together. Called after the toggle and after any other config change that
/// touches `destroy_enabled`.
pub fn sync_destroy_items(app: &AppHandle, enabled: bool) {
    if let Some(handles) = app.try_state::<TrayHandles>() {
        if let Ok(item) = handles.destroy_enabled.lock() {
            let _ = item.set_checked(enabled);
        }
        if let Ok(item) = handles.destroy_now.lock() {
            let _ = item.set_enabled(enabled);
        }
    }
}

/// Keeps the Mini mode checkmark on the state the window is really in,
/// including expands and clears that did not come from the menu.
pub fn sync_mini(app: &AppHandle, active: bool) {
    let Some(handles) = app.try_state::<TrayHandles>() else {
        return;
    };
    let Ok(item) = handles.mini.lock() else {
        return;
    };
    let _ = item.set_checked(active);
}

/// Updates the tray status line. The text comes from `hud`, which clears it
/// to unavailable on a failed read rather than leaving a stale count.
pub fn set_status_line(app: &AppHandle, text: &str) {
    let Some(handles) = app.try_state::<TrayHandles>() else {
        return;
    };
    let Ok(item) = handles.status.lock() else {
        return;
    };
    if let Err(error) = item.set_text(text) {
        log::warn!("could not update the tray status line: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_tint_fills_only_the_bottom_right_square() {
        let mut rgba = vec![0u8; 6 * 6 * 4];
        tint_icon_rgba(&mut rgba, 6, 6, (0x4c, 0xc2, 0xff));
        let pixel = |x: usize, y: usize| &rgba[(y * 6 + x) * 4..(y * 6 + x) * 4 + 4];
        assert_eq!(pixel(5, 5), &[0x4c, 0xc2, 0xff, 255]);
        assert_eq!(pixel(4, 4), &[0x4c, 0xc2, 0xff, 255]);
        assert_eq!(pixel(3, 5), &[0, 0, 0, 0]);
        assert_eq!(pixel(5, 3), &[0, 0, 0, 0]);
        assert_eq!(pixel(0, 0), &[0, 0, 0, 0]);
    }

    #[test]
    fn tooltip_names_the_profile_and_only_measured_memory() {
        assert_eq!(tooltip_text("Work", None, None), "Ruse - Work");
        assert_eq!(
            tooltip_text("Work", Some(2), None),
            "Ruse - Work (Ctrl+Shift+2)"
        );
        assert_eq!(
            tooltip_text("Work", Some(2), Some(600 * 1_048_576)),
            "Ruse - Work (Ctrl+Shift+2) - 600 MiB"
        );
        // Past position 9 there is no shortcut to advertise.
        assert_eq!(tooltip_text("Work", Some(10), None), "Ruse - Work");
        let long = "x".repeat(300);
        let text = tooltip_text(&long, Some(1), Some(600 * 1_048_576));
        assert!(text.len() <= 110, "{}", text.len());
        assert!(text.ends_with("600 MiB"));
    }

    #[test]
    fn accent_tint_refuses_a_mismatched_buffer() {
        let mut rgba = vec![7u8; 10];
        tint_icon_rgba(&mut rgba, 6, 6, (1, 2, 3));
        assert!(rgba.iter().all(|byte| *byte == 7));
    }
}
