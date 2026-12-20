use std::sync::Mutex;

use tauri::{AppHandle, Manager, WebviewWindow};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutEvent, ShortcutState};

use crate::state::AppCore;
use crate::{notify, tray, windowing};

pub const SHOW_HIDE_CANDIDATES: &[&str] = &["Ctrl+Alt+M", "Ctrl+Shift+M", "Ctrl+Alt+Space"];
pub const SCREENSHOT_CANDIDATES: &[&str] = &["Ctrl+Alt+S", "Ctrl+Shift+S"];
/// Default profile cycle combinations. Deliberately not Alt+grave,
/// which games and some keyboard layouts already own; the config can
/// name another combination, or turn the hotkey off entirely.
pub const PROFILE_CYCLE_CANDIDATES: &[&str] = &["Ctrl+Alt+P", "Ctrl+Shift+P"];

pub struct RegisteredHotkeys {
    pub show_hide: Mutex<Option<Shortcut>>,
    pub screenshot: Mutex<Option<Shortcut>>,
    pub profile_cycle: Mutex<Option<Shortcut>>,
}

/// Which combinations to try for the profile cycle hotkey, from the
/// `profile_cycle_hotkey` config value. Unset means the documented
/// defaults, `"off"` (or empty) means register nothing, and any other
/// value is the single combination the user chose, tried alone so a
/// collision is reported instead of silently substituted.
pub fn cycle_candidates(configured: Option<&str>) -> Vec<String> {
    match configured {
        None => PROFILE_CYCLE_CANDIDATES
            .iter()
            .map(|candidate| candidate.to_string())
            .collect(),
        Some(value) => {
            let value = value.trim();
            if value.is_empty() || value.eq_ignore_ascii_case("off") {
                Vec::new()
            } else {
                vec![value.to_string()]
            }
        }
    }
}

/// First candidate that is not taken, in the documented order.
pub fn pick<'a>(candidates: &[&'a str], mut is_taken: impl FnMut(&str) -> bool) -> Option<&'a str> {
    candidates
        .iter()
        .copied()
        .find(|candidate| !is_taken(candidate))
}

fn register_one(app: &AppHandle, candidates: &[&str]) -> Option<Shortcut> {
    let mut registered = None;
    let chosen = pick(candidates, |candidate| {
        let shortcut: Shortcut = match candidate.parse() {
            Ok(shortcut) => shortcut,
            Err(error) => {
                log::warn!("hotkey {candidate} could not be parsed: {error}");
                return true;
            }
        };
        match app.global_shortcut().register(shortcut) {
            Ok(()) => {
                registered = Some(shortcut);
                false
            }
            Err(error) => {
                log::warn!("hotkey {candidate} is unavailable: {error}");
                true
            }
        }
    });
    if let Some(candidate) = chosen {
        log::info!("hotkey registered: {candidate}");
    }
    registered
}

/// Registers both hotkeys, walking the fallback lists in order, and tells Samer
/// which combination actually took effect. A silent dead hotkey is a failure.
pub fn register(app: &AppHandle) -> RegisteredHotkeys {
    let show_hide = register_one(app, SHOW_HIDE_CANDIDATES);
    let screenshot = register_one(app, SCREENSHOT_CANDIDATES);
    let configured = app
        .try_state::<AppCore>()
        .map(|core| core.config_snapshot().profile_cycle_hotkey)
        .unwrap_or_default();
    let cycle = cycle_candidates(configured.as_deref());
    let cycle_refs: Vec<&str> = cycle.iter().map(String::as_str).collect();
    let profile_cycle = register_one(app, &cycle_refs);
    if profile_cycle.is_none() && configured.is_some() && !cycle.is_empty() {
        // The user named this combination, so its failure is theirs
        // to hear about. A default that collides only logs: the tray
        // switcher still works and no toast was asked for.
        notify::toast(
            app,
            "Ruse profile hotkey unavailable",
            &format!(
                "{} could not be registered. Change profile_cycle_hotkey in the config file, or use the tray Profiles menu.",
                cycle[0]
            ),
        );
    }

    let show_hide_text = describe(show_hide.as_ref());
    let screenshot_text = describe(screenshot.as_ref());

    match (&show_hide, &screenshot) {
        (Some(_), Some(_)) => {
            log::info!("hotkeys active: show/hide {show_hide_text}, screenshot {screenshot_text}");
            notify::toast(
                app,
                "Ruse hotkeys",
                &format!("Show/hide: {show_hide_text}. Screenshot: {screenshot_text}."),
            );
        }
        (None, _) => {
            log::warn!("no show/hide hotkey could be registered");
            notify::toast(
                app,
                "Ruse hotkeys unavailable",
                "Ctrl+Alt+M, Ctrl+Shift+M and Ctrl+Alt+Space are all taken. Use the tray icon to show Ruse.",
            );
        }
        (_, None) => {
            log::warn!("no screenshot hotkey could be registered");
            notify::toast(
                app,
                "Ruse screenshot hotkey unavailable",
                "Ctrl+Alt+S and Ctrl+Shift+S are both taken. Use the tray menu to take a screenshot.",
            );
        }
    }

    RegisteredHotkeys {
        show_hide: Mutex::new(show_hide),
        screenshot: Mutex::new(screenshot),
        profile_cycle: Mutex::new(profile_cycle),
    }
}

fn describe(shortcut: Option<&Shortcut>) -> String {
    match shortcut {
        Some(shortcut) => shortcut.to_string(),
        None => "unavailable".to_string(),
    }
}

pub fn on_shortcut(app: &AppHandle, shortcut: &Shortcut, event: ShortcutEvent) {
    if event.state != ShortcutState::Pressed {
        return;
    }
    let Some(registered) = app.try_state::<RegisteredHotkeys>() else {
        return;
    };
    let is_show_hide = registered
        .show_hide
        .lock()
        .map(|stored| stored.as_ref() == Some(shortcut))
        .unwrap_or(false);
    if is_show_hide {
        windowing::toggle(app);
        return;
    }
    let is_screenshot = registered
        .screenshot
        .lock()
        .map(|stored| stored.as_ref() == Some(shortcut))
        .unwrap_or(false);
    if is_screenshot {
        windowing::screenshot_to_clipboard(app);
        return;
    }
    let is_profile_cycle = registered
        .profile_cycle
        .lock()
        .map(|stored| stored.as_ref() == Some(shortcut))
        .unwrap_or(false);
    if is_profile_cycle {
        tray::cycle_profile(app);
    }
}

/// Whether the direct profile selection keys are enabled, from the
/// `profile_direct_hotkeys` config value. Unset (or `"on"`) enables
/// them; `"off"`, empty, or any unrecognised value disables them, so
/// a combination another application or the page needs can be handed
/// back without guessing what a typo meant.
pub fn direct_hotkeys_enabled(configured: Option<&str>) -> bool {
    match configured {
        None => true,
        Some(value) => value.trim().eq_ignore_ascii_case("on"),
    }
}

/// Ctrl+Shift+1 to Ctrl+Shift+9 inside the window switches to the
/// profile at that menu position. Ctrl+digit alone is reserved for
/// chat navigation and has no profile effect. Alt combinations
/// belong to the page, and AltGr arrives as Ctrl plus Alt on many
/// layouts, so Alt is never part of this combination.
pub fn profile_position_key(
    virtual_key: u32,
    ctrl_down: bool,
    shift_down: bool,
    alt_down: bool,
) -> Option<usize> {
    if !ctrl_down || !shift_down || alt_down {
        return None;
    }
    match virtual_key {
        0x31..=0x39 => Some((virtual_key - 0x30) as usize),
        0x61..=0x69 => Some((virtual_key - 0x60) as usize),
        _ => None,
    }
}

const VK_N: u32 = 0x4E;

/// Whether a key press is the new temporary chat shortcut: Ctrl+Shift+N,
/// with no Alt (AltGr arrives as Ctrl plus Alt on many layouts and is
/// never ours). This is an in-window accelerator, never a global
/// shortcut, so it only fires while a Ruse window has focus and cannot
/// steal the combination from other applications.
pub fn temporary_chat_key(
    virtual_key: u32,
    ctrl_down: bool,
    shift_down: bool,
    alt_down: bool,
) -> bool {
    virtual_key == VK_N && ctrl_down && shift_down && !alt_down
}

/// Installs Ctrl+Shift+N on the window controller: a new temporary
/// chat (issue #77). The shortcut is in-window only, like the palette
/// key. The page is never read or injected into.
pub fn install_temporary_chat_key(window: &WebviewWindow, app: &AppHandle) {
    let handle = app.clone();
    crate::webview_windows::install_key_handler(window, "temporary chat", move |press| {
        if !temporary_chat_key(press.virtual_key, press.ctrl, press.shift, press.alt) {
            return false;
        }
        if !press.repeat {
            let app = handle.clone();
            if let Err(error) = handle.run_on_main_thread(move || {
                let _ = windowing::create_temporary_chat_window(&app);
            }) {
                log::warn!("could not queue the temporary chat shortcut: {error}");
            }
        }
        true
    });
}

/// Installs the Ctrl+Shift+digit profile keys on the page
/// controller, beside the zoom keys. No script runs in the page.
/// Installed per window from `create_window_in_for` (issue #7, gate
/// 2b): whether the keys are enabled is read from the config of the
/// profile that owns the window they were pressed in, never from
/// the primary profile's config. The switch itself still goes
/// through the tray flow and restarts the app until gate 5. When
/// the keys are disabled in that config, or a position has no
/// profile, the key is not marked handled, so the page keeps it.
pub fn install_profile_keys(window: &WebviewWindow, app: &AppHandle) {
    let handle = app.clone();
    let label = window.label().to_string();
    crate::webview_windows::install_key_handler(window, "profile", move |press| {
        let Some(position) =
            profile_position_key(press.virtual_key, press.ctrl, press.shift, press.alt)
        else {
            return false;
        };
        let core = handle.state::<AppCore>();
        let Some(config) = core.config_snapshot_for_label(&label) else {
            return false;
        };
        if !direct_hotkeys_enabled(config.profile_direct_hotkeys.as_deref()) {
            return false;
        }
        let registry = core.registry_snapshot();
        if crate::profiles::profile_at_position(&registry, position).is_none() {
            return false;
        }
        tray::switch_to_position(&handle, position);
        true
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_candidate_wins_when_free() {
        assert_eq!(pick(SHOW_HIDE_CANDIDATES, |_| false), Some("Ctrl+Alt+M"));
        assert_eq!(pick(SCREENSHOT_CANDIDATES, |_| false), Some("Ctrl+Alt+S"));
    }

    #[test]
    fn fallbacks_are_tried_in_documented_order() {
        assert_eq!(
            pick(SHOW_HIDE_CANDIDATES, |candidate| candidate == "Ctrl+Alt+M"),
            Some("Ctrl+Shift+M")
        );
        assert_eq!(
            pick(SHOW_HIDE_CANDIDATES, |candidate| candidate == "Ctrl+Alt+M"
                || candidate == "Ctrl+Shift+M"),
            Some("Ctrl+Alt+Space")
        );
        assert_eq!(
            pick(SCREENSHOT_CANDIDATES, |candidate| candidate == "Ctrl+Alt+S"),
            Some("Ctrl+Shift+S")
        );
    }

    #[test]
    fn cycle_hotkey_candidates_follow_the_config() {
        assert_eq!(
            cycle_candidates(None),
            vec!["Ctrl+Alt+P".to_string(), "Ctrl+Shift+P".to_string()]
        );
        assert!(cycle_candidates(Some("off")).is_empty());
        assert!(cycle_candidates(Some(" OFF ")).is_empty());
        assert!(cycle_candidates(Some("")).is_empty());
        assert_eq!(
            cycle_candidates(Some("Alt+grave")),
            vec!["Alt+grave".to_string()]
        );
    }

    #[test]
    fn ctrl_shift_digits_map_to_profile_positions_only() {
        assert_eq!(profile_position_key(0x31, true, true, false), Some(1));
        assert_eq!(profile_position_key(0x39, true, true, false), Some(9));
        assert_eq!(profile_position_key(0x65, true, true, false), Some(5));
        assert_eq!(profile_position_key(0x30, true, true, false), None);
        assert_eq!(profile_position_key(0x31, false, true, false), None);
        // Ctrl+digit is reserved for chat navigation: no profile effect.
        assert_eq!(profile_position_key(0x31, true, false, false), None);
        assert_eq!(profile_position_key(0x39, true, false, false), None);
        // AltGr arrives as Ctrl plus Alt and is never ours.
        assert_eq!(profile_position_key(0x31, true, true, true), None);
    }

    #[test]
    fn direct_hotkeys_can_be_disabled_in_the_config() {
        assert!(direct_hotkeys_enabled(None));
        assert!(direct_hotkeys_enabled(Some("on")));
        assert!(direct_hotkeys_enabled(Some(" ON ")));
        assert!(!direct_hotkeys_enabled(Some("off")));
        assert!(!direct_hotkeys_enabled(Some(" OFF ")));
        assert!(!direct_hotkeys_enabled(Some("")));
        // An unrecognised value disables rather than guessing, so a
        // conflicting combination is never silently kept.
        assert!(!direct_hotkeys_enabled(Some("ctrl+shift")));
    }

    #[test]
    fn no_candidate_leaves_the_hotkey_unregistered() {
        assert_eq!(pick(SHOW_HIDE_CANDIDATES, |_| true), None);
        assert_eq!(pick(&[], |_| false), None);
    }

    #[test]
    fn temporary_chat_shortcut_is_ctrl_shift_n_exactly() {
        assert!(temporary_chat_key(VK_N, true, true, false));
        assert!(!temporary_chat_key(VK_N, false, true, false));
        assert!(!temporary_chat_key(VK_N, true, false, false));
        // AltGr arrives as Ctrl plus Alt and is never ours.
        assert!(!temporary_chat_key(VK_N, true, true, true));
        assert!(!temporary_chat_key(0x4D, true, true, false));
    }
}
