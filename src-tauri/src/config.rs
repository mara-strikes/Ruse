use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

pub const MIN_THRESHOLD_MINUTES: u32 = 1;
pub const MAX_THRESHOLD_MINUTES: u32 = 1440;
pub const DEFAULT_THRESHOLD_MINUTES: u32 = 30;

/// Page zoom. The tray menu and the in-window Ctrl keys move through
/// `crate::zoom::STEPS`, which this range has to keep inside.
pub const MIN_ZOOM_FACTOR: f64 = 0.5;
pub const MAX_ZOOM_FACTOR: f64 = 3.0;
pub const DEFAULT_ZOOM_FACTOR: f64 = 1.0;

pub const MIN_WINDOW_WIDTH: u32 = 200;
pub const MIN_WINDOW_HEIGHT: u32 = 120;
pub const DEFAULT_WINDOW_WIDTH: u32 = 1400;
pub const DEFAULT_WINDOW_HEIGHT: u32 = 900;

/// Everything Muse remembers between runs. Written as one hand editable JSON file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Legacy single window geometry. Kept written as a mirror of the active
    /// profile entry in `window_by_profile`, so an older build reading this
    /// file still restores the active profile geometry.
    pub window: WindowState,
    /// Window geometry per profile, keyed by `profile_key`. Entries for
    /// profiles that are not active are preserved on save, never pruned.
    #[serde(default, deserialize_with = "deserialize_window_by_profile")]
    pub window_by_profile: BTreeMap<String, WindowState>,
    pub hidden_threshold_minutes: u32,
    pub gpu_acceleration: bool,
    /// Fork only, not upstream: rewrite dark page backgrounds to true
    /// black (#000) for OLED screens. On by default for new profiles;
    /// explicit existing settings are respected. This is the fork's
    /// one deliberate break with the untouched page rule: the page
    /// script then also recolours the page, see webview_hooks.rs.
    pub oled_black: bool,
    /// Native Windows border, independently of the account's accent.
    /// system, profile-accent, none, or a normalized #rrggbb colour.
    #[serde(deserialize_with = "deserialize_window_border")]
    pub window_border: String,
    /// Whether a window left hidden may be destroyed once the threshold has
    /// passed. Off for every install, including an upgrade: 1.1.3 cleared the
    /// choice 1.1.2 carried over from the retired "Keep ready" switch, once, so
    /// a hidden draft and its attachments survive until the user asks for the
    /// memory back by ticking Enable destroy.
    pub destroy_enabled: bool,
    /// Set once the 1.1.3 default has been applied to this file. A file written
    /// before 1.1.3 carries no key, so it loads as false and the one time reset
    /// runs on it; the next save writes true, and from then on a tick in the
    /// tray is the user's own and is never reset again.
    #[serde(default)]
    pub destroy_default_applied: bool,
    /// The retired 1.1.x switch. Read on load, never written back.
    #[serde(default, skip_serializing, rename = "keep_ready")]
    pub legacy_keep_ready: Option<bool>,
    pub start_with_windows: bool,
    pub first_hide_notice_shown: bool,
    /// Show the small completion dialog when a download finishes. On by
    /// default: Windows can refuse a toast, and this dialog cannot be refused.
    pub download_complete_dialog: bool,
    /// Page zoom as a factor, not a percentage. 1.0 is the page as muse.ai
    /// draws it. Kept across destroy and recreate, and across restarts.
    pub zoom_factor: f64,
    /// Keep the window above other windows. Off by default; the tray
    /// check item turns it on and the choice persists across restarts.
    pub always_on_top: bool,
    /// Experimental native replay renderer (#40). Off by default and
    /// config file only. When on, the tray menu gains a Native replay
    /// entry that opens the synthetic local replay surface in
    /// `ui/native-replay/`; it has no live transport, no sign-in
    /// and no network access. The shipped shell surface is unchanged
    /// either way, and native mode has not shipped.
    #[serde(default)]
    pub experimental_native_replay: bool,
    /// Native mode retirement switch (#44). One config change disables
    /// native mode everywhere and returns every profile to the WebView
    /// surface, whatever the experimental flag says, so a protocol
    /// break is an inconvenience and not a trap. Off by default;
    /// turning it on is the deliberate act.
    #[serde(default)]
    pub native_mode_retired: bool,
    /// Memory warning threshold in MiB of private working set for the shell
    /// plus its WebView2 descendants. 0 means off. Off by default because no
    /// measured baseline has landed yet, so no default is invented. Set in
    /// the config file only.
    pub ram_warning_threshold_mib: u32,
    /// Experimental compact shell chrome (issues 34, 25, 33, 36): shell
    /// owned overlay strips at the left and right edges of the window.
    /// Off by default. While it is off no chrome window is created and
    /// the stock shell is unchanged. Set in the config file; turning it
    /// off again from the chrome itself restores the stock shell.
    pub experimental_compact_shell: bool,
    /// Experimental parallel profile windows (issue #7, gate 4).
    /// Off by default and config file only, read from the active
    /// profile's config. While it is off the tray "Open in new
    /// window" entry explains the refusal and profile switching
    /// keeps restarting Ruse exactly as before. Turning it on
    /// allows a second live window only after the memory guard
    /// admits it; the two-window Windows check (gate 5 in
    /// `docs/multi-window.md`) is still owed, so this stays an
    /// opt-in experiment, not a shipped default.
    #[serde(default)]
    pub experimental_parallel_windows: bool,
    /// Command palette (issue 78): Ctrl+K inside the window opens
    /// a centered overlay listing profiles, shell actions and
    /// settings toggles. On by default, in and out of compact
    /// shell mode. This is the kill switch: while it is off no
    /// palette window is created and Ctrl+K reaches the page
    /// untouched, restoring the stock keyboard exactly.
    pub command_palette_enabled: bool,
    /// How the left strip behaves while compact shell mode is on:
    /// always expanded, always slim, or slim until hovered, tapped or
    /// reached by keyboard. Persisted across restarts.
    pub compact_left_mode: CompactLeftMode,
    /// Whether the right inspector stays open instead of auto hiding
    /// to its edge strip. Persisted across restarts.
    pub compact_right_pinned: bool,
    /// The inspector tab last shown. Hiding the panel is visual only,
    /// so the tab survives hide and show and a restart.
    pub compact_right_tab: CompactRightTab,
    /// Optional provider status endpoint for the tray status strip, for
    /// example a private network status service. Unset by default, and a
    /// stock install makes no request. Config file only. The strip shows
    /// reachability and age only, never a remaining quota figure.
    pub hud_status_endpoint: Option<String>,
    /// Automatic update checks. On by default; the tray can turn them off.
    pub update_check_enabled: bool,
    /// UTC timestamp of the last successful check, set by the shell.
    pub last_update_check: Option<String>,
    /// UTC timestamp of the last failed automatic check. It holds the next
    /// automatic try back for six hours and clears on the next success.
    pub last_update_failure: Option<String>,
    /// Global hotkey that cycles to the next profile. `None` uses the
    /// documented default candidates, `"off"` registers nothing, and
    /// any other value is the one combination to try, for example
    /// `"Ctrl+Alt+P"`. Read from the active profile's config, so each
    /// profile can carry its own choice.
    pub profile_cycle_hotkey: Option<String>,
    /// Direct profile selection keys inside the window
    /// (Ctrl+Shift+1 to Ctrl+Shift+9, by menu position). `None` or
    /// `"on"` enables them; `"off"` disables them so the combination
    /// stays with the page or another application. Read from the
    /// active profile's config, like `profile_cycle_hotkey`.
    pub profile_direct_hotkeys: Option<String>,
    /// Quiet notifications for this profile: shell toasts and the
    /// download complete dialog are suppressed while it is on. The
    /// config file is per profile, so muting one account never mutes
    /// another. Off by default.
    pub notifications_quiet: bool,
    /// Version the user answered Later on. Manual checks still show it.
    pub dismissed_version: Option<String>,
    /// UTC timestamp of that Later answer.
    pub dismissed_at: Option<String>,
}

fn deserialize_window_border<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_str()
        .and_then(normalize_window_border)
        .unwrap_or_else(|| "system".to_string()))
}
/// Normalizes the editable native border policy. Invalid hand-edited values
/// fall back to the system border without changing any other preference.
pub fn normalize_window_border(text: &str) -> Option<String> {
    match text.trim().to_ascii_lowercase().as_str() {
        "system" => Some("system".to_string()),
        "profile-accent" => Some("profile-accent".to_string()),
        "none" => Some("none".to_string()),
        other => crate::profiles::normalize_accent(other),
    }
}

/// Left strip behaviour in compact shell mode (issue 25).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CompactLeftMode {
    Expanded,
    Slim,
    #[default]
    Hover,
}

/// Inspector tabs in compact shell mode (issue 33). Both tabs show
/// shell owned state only; page owned panels stay in the page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CompactRightTab {
    #[default]
    Shell,
    Window,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    pub width: u32,
    pub height: u32,
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub maximized: bool,
}

/// The stable key geometry is stored under for the active profile. Today the
/// two profiles are the GPU on and GPU off WebView data directories. When
/// named profiles land, this returns the profile id instead, and no other
/// code hardcodes the key strings.
pub fn profile_key(gpu_acceleration: bool) -> &'static str {
    if gpu_acceleration {
        "gpu-on"
    } else {
        "gpu-off"
    }
}

/// One corrupt entry falls back to defaults without taking the rest of the
/// config, or the other profiles, with it.
fn deserialize_window_by_profile<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<String, WindowState>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = BTreeMap::<String, serde_json::Value>::deserialize(deserializer)?;
    Ok(raw
        .into_iter()
        .map(|(key, value)| {
            let state = serde_json::from_value(value).unwrap_or_default();
            (key, state)
        })
        .collect())
}

impl WindowState {
    fn sanitize(&mut self) {
        self.width = self.width.clamp(MIN_WINDOW_WIDTH, 10_000);
        self.height = self.height.clamp(MIN_WINDOW_HEIGHT, 10_000);
    }

    /// Folds one live observation into the saved geometry. A maximized window
    /// records the flag only, so the restore size and position underneath are
    /// preserved for the unmaximize that follows.
    pub fn observed(
        &self,
        maximized: Option<bool>,
        size: Option<(f64, f64)>,
        position: Option<(i32, i32)>,
    ) -> WindowState {
        let mut next = self.clone();
        if let Some(maximized) = maximized {
            next.maximized = maximized;
        }
        if !next.maximized {
            if let Some((width, height)) = size {
                next.width = width.round().max(MIN_WINDOW_WIDTH as f64) as u32;
                next.height = height.round().max(MIN_WINDOW_HEIGHT as f64) as u32;
            }
            if let Some((x, y)) = position {
                next.x = Some(x);
                next.y = Some(y);
            }
        }
        next
    }
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            width: DEFAULT_WINDOW_WIDTH,
            height: DEFAULT_WINDOW_HEIGHT,
            x: None,
            y: None,
            maximized: false,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            window: WindowState::default(),
            window_by_profile: BTreeMap::new(),
            hidden_threshold_minutes: DEFAULT_THRESHOLD_MINUTES,
            gpu_acceleration: false,
            oled_black: true,
            window_border: "system".to_string(),
            destroy_enabled: false,
            destroy_default_applied: true,
            legacy_keep_ready: None,
            start_with_windows: false,
            first_hide_notice_shown: false,
            download_complete_dialog: true,
            zoom_factor: DEFAULT_ZOOM_FACTOR,
            always_on_top: false,
            experimental_native_replay: false,
            native_mode_retired: false,
            ram_warning_threshold_mib: 0,
            experimental_compact_shell: false,
            experimental_parallel_windows: false,
            command_palette_enabled: true,
            compact_left_mode: CompactLeftMode::Hover,
            compact_right_pinned: false,
            compact_right_tab: CompactRightTab::Shell,
            hud_status_endpoint: None,
            update_check_enabled: true,
            last_update_check: None,
            last_update_failure: None,
            profile_cycle_hotkey: None,
            profile_direct_hotkeys: None,
            notifications_quiet: false,
            dismissed_version: None,
            dismissed_at: None,
        }
    }
}

impl Config {
    /// 1.1.x wrote `keep_ready` and had no `destroy_enabled`. 1.1.2 carried the
    /// opposite choice across the upgrade, which turned destroy on for most
    /// installs and defeated the work preserving default. Since 1.1.3 Enable
    /// destroy is off for every install, once: a file loaded without the marker
    /// has the old choice cleared and the retired key consumed, and the next
    /// save writes the marker, so a tick made after that is kept for good.
    fn migrate_retired_switch(&mut self) {
        let retired = self.legacy_keep_ready.take();
        if self.destroy_default_applied {
            return;
        }
        let previous = retired
            .map(|keep_ready| !keep_ready)
            .unwrap_or(self.destroy_enabled);
        self.destroy_enabled = false;
        self.destroy_default_applied = true;
        log::info!(
            "config: Enable destroy reset to off once (was {previous}); a later tick is kept"
        );
    }

    /// Geometry for the active profile. A profile with no entry yet gets the
    /// defaults, never another profile geometry.
    pub fn active_window(&self) -> WindowState {
        self.window_by_profile
            .get(profile_key(self.gpu_acceleration))
            .cloned()
            .unwrap_or_default()
    }

    /// Records geometry for the active profile and mirrors it into the legacy
    /// `window` field for downgrade compatibility. Other profiles keep their
    /// entries untouched.
    pub fn record_active_window(&mut self, state: WindowState) {
        self.window = state.clone();
        self.window_by_profile
            .insert(profile_key(self.gpu_acceleration).to_string(), state);
    }

    /// A config written before per-profile geometry has only the legacy
    /// `window` field. Seed the active profile from it once, so no window
    /// moves on upgrade. A map that already holds entries is left alone: the
    /// legacy field then mirrors whichever profile saved last, which may not
    /// be the active one.
    fn migrate_window_profiles(&mut self) {
        if self.window_by_profile.is_empty() {
            let legacy = self.window.clone();
            self.window_by_profile
                .insert(profile_key(self.gpu_acceleration).to_string(), legacy);
        }
    }

    /// Whether the experimental native replay surface may run. This is
    /// the single decision point the shell consults, and the retirement
    /// switch (#44) overrides the experimental flag here rather than at
    /// call sites: retired means every profile uses the WebView surface,
    /// with no other config change needed.
    pub fn native_replay_enabled(&self) -> bool {
        self.experimental_native_replay && !self.native_mode_retired
    }

    /// Keeps hand edited values inside ranges the app can survive.
    pub fn sanitize(&mut self) {
        self.window_border =
            normalize_window_border(&self.window_border).unwrap_or_else(|| "system".to_string());
        self.hidden_threshold_minutes = self
            .hidden_threshold_minutes
            .clamp(MIN_THRESHOLD_MINUTES, MAX_THRESHOLD_MINUTES);
        self.window.sanitize();
        for state in self.window_by_profile.values_mut() {
            state.sanitize();
        }
        // A hand edited threshold above this is a typo, not a memory budget.
        self.ram_warning_threshold_mib = self.ram_warning_threshold_mib.min(65_536);
        // A hand edited file can hold `null`, a string of digits or a division
        // by zero result. Clamping alone would keep a NaN a NaN, so a value
        // that is not a usable number goes back to the default.
        self.zoom_factor = if self.zoom_factor.is_finite() && self.zoom_factor > 0.0 {
            self.zoom_factor.clamp(MIN_ZOOM_FACTOR, MAX_ZOOM_FACTOR)
        } else {
            DEFAULT_ZOOM_FACTOR
        };
    }
}

/// Reads the config file. Missing or unreadable file, and any parse error, both
/// fall back to safe defaults so the app always starts.
pub fn load(path: &Path) -> Config {
    let mut parsed = false;
    let mut config = match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<Config>(&text) {
            Ok(config) => {
                parsed = true;
                config
            }
            Err(error) => {
                log::warn!(
                    "config file {} is not valid JSON ({}), using defaults",
                    path.display(),
                    error
                );
                Config::default()
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Config::default(),
        Err(error) => {
            log::warn!(
                "could not read config file {} ({}), using defaults",
                path.display(),
                error
            );
            Config::default()
        }
    };
    config.migrate_retired_switch();
    if parsed {
        config.migrate_window_profiles();
    }
    config.sanitize();
    config
}

pub fn save(path: &Path, config: &Config) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(config).map_err(std::io::Error::other)?;
    write_atomically(path, &format!("{text}\n"))
}

/// Writes to a sibling `.tmp` file, flushes it to disk, then renames it over the
/// target. A crash halfway through leaves the previous file intact instead of a
/// truncated one, and a reader never sees half a document.
pub fn write_atomically(path: &Path, contents: &str) -> std::io::Result<()> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "config.json".to_string());
    let mut temp = path.to_path_buf();
    temp.set_file_name(format!("{file_name}.tmp"));
    {
        use std::io::Write;
        let mut file = fs::File::create(&temp)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_config_path(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("muse-config-test-{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir.join("config.json")
    }

    #[test]
    fn an_atomic_write_replaces_the_file_and_leaves_no_temp_file() {
        let path = temp_config_path("atomic");
        write_atomically(&path, "{\"first\":true}").expect("first write");
        write_atomically(&path, "{\"second\":true}").expect("second write");
        assert_eq!(
            fs::read_to_string(&path).expect("read back"),
            "{\"second\":true}"
        );
        let dir = path.parent().expect("parent");
        let leftovers: Vec<String> = fs::read_dir(dir)
            .expect("list the folder")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "a temp file was left behind: {leftovers:?}"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn defaults_match_the_documented_values() {
        let config = Config::default();
        assert_eq!(config.hidden_threshold_minutes, 30);
        assert!(!config.gpu_acceleration);
        assert!(config.oled_black);
        assert!(serde_json::from_str::<Config>("{}").unwrap().oled_black);
        assert!(
            !serde_json::from_str::<Config>(r#"{"oled_black":false}"#)
                .unwrap()
                .oled_black
        );
        assert_eq!(config.window_border, "system");
        assert!(!config.destroy_enabled);
        assert!(
            config.destroy_default_applied,
            "a new install is already on the 1.1.3 default"
        );
        assert_eq!(config.legacy_keep_ready, None);
        assert!(!config.start_with_windows);
        assert!(!config.first_hide_notice_shown);
        assert!(config.download_complete_dialog);
        assert_eq!(config.zoom_factor, 1.0);
        assert!(!config.always_on_top);
        assert!(!config.experimental_parallel_windows);
        assert!(!config.experimental_native_replay);
        assert!(!config.native_replay_enabled());
        assert_eq!(config.window.width, 1400);
        assert_eq!(config.window.height, 900);
        assert_eq!(config.window.x, None);
        assert!(!config.window.maximized);
    }

    #[test]
    fn border_policy_preserves_old_configs_and_normalizes_inputs() {
        let mut config: Config = serde_json::from_str(r#"{"oled_black":true}"#).unwrap();
        assert!(config.oled_black);
        assert_eq!(config.window_border, "system");
        let malformed: Config =
            serde_json::from_str(r#"{"oled_black":true,"window_border":42}"#).unwrap();
        assert!(malformed.oled_black);
        assert_eq!(malformed.window_border, "system");
        assert_eq!(
            normalize_window_border(" PROFILE-ACCENT ").as_deref(),
            Some("profile-accent")
        );
        assert_eq!(normalize_window_border(" NONE ").as_deref(), Some("none"));
        assert_eq!(
            normalize_window_border(" #AABBCC ").as_deref(),
            Some("#aabbcc")
        );
        assert!(normalize_window_border("#nothex").is_none());
        config.window_border = "invalid".to_string();
        config.sanitize();
        assert_eq!(config.window_border, "system");
        assert!(config.oled_black);
    }

    #[test]
    fn missing_file_gives_defaults() {
        let path = temp_config_path("missing");
        assert_eq!(load(&path), Config::default());
    }

    #[test]
    fn corrupt_file_gives_defaults() {
        let path = temp_config_path("corrupt");
        fs::write(&path, "{ this is not json").expect("write corrupt file");
        assert_eq!(load(&path), Config::default());
    }

    #[test]
    fn partial_file_keeps_written_values_and_defaults_the_rest() {
        let path = temp_config_path("partial");
        fs::write(
            &path,
            r#"{"hidden_threshold_minutes": 5, "keep_ready": true}"#,
        )
        .expect("write partial file");
        let config = load(&path);
        assert_eq!(config.hidden_threshold_minutes, 5);
        assert!(
            !config.destroy_enabled,
            "a 1.1 config that kept the window ready must not start destroying it"
        );
        assert!(!config.gpu_acceleration);
        assert!(
            config.download_complete_dialog,
            "a config file written before the option existed must keep the dialog on"
        );
        assert_eq!(config.window.width, 1400);
    }

    #[test]
    fn a_config_file_written_before_zoom_existed_stays_at_hundred_percent() {
        let path = temp_config_path("before-zoom");
        fs::write(&path, r#"{"hidden_threshold_minutes": 5}"#).expect("write old file");
        assert_eq!(load(&path).zoom_factor, DEFAULT_ZOOM_FACTOR);
    }

    #[test]
    fn the_exact_1_1_2_config_shape_migrates_destroy_to_off_once() {
        // This is the JSON a 1.1.2 build wrote: `destroy_enabled` present,
        // `destroy_default_applied` and `legacy_keep_ready` absent, plus the
        // zoom and dialog keys that build knew. Both 1.1.2 outcomes (the ticked
        // box written by the keep_ready conversion, and an off box) must come
        // out off once, and a later save must pin the choice with the marker.
        let path = temp_config_path("shape-1-1-2");
        fs::write(
            &path,
            r#"{
  "hidden_threshold_minutes": 30,
  "gpu_acceleration": true,
  "start_with_windows": false,
  "first_hide_notice_shown": true,
  "download_complete_dialog": true,
  "destroy_enabled": true,
  "zoom_factor": 1.5
}"#,
        )
        .expect("write 1.1.2 file");
        let config = load(&path);
        assert!(
            !config.destroy_enabled,
            "the 1.1.2 on state resets to off exactly once"
        );
        assert!(
            config.destroy_default_applied,
            "the marker is written so a later tick is kept"
        );
        assert_eq!(config.legacy_keep_ready, None);
        assert_eq!(config.zoom_factor, 1.5, "unrelated keys are untouched");
        save(&path, &config).expect("save the migrated config");
        let reloaded = load(&path);
        assert!(
            reloaded.destroy_default_applied,
            "the marker survives the save"
        );
        // The one-time job is done: a tick after the migration is kept.
        let mut ticked = reloaded;
        ticked.destroy_enabled = true;
        save(&path, &ticked).expect("save the ticked config");
        assert!(load(&path).destroy_enabled, "a later tick is never reset");
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn zoom_is_clamped_to_the_supported_range() {
        let path = temp_config_path("zoom-clamp");
        for (written, expected) in [
            ("0.1", MIN_ZOOM_FACTOR),
            ("0.5", MIN_ZOOM_FACTOR),
            ("1.5", 1.5),
            ("2.0", 2.0),
            ("3.0", MAX_ZOOM_FACTOR),
            ("7", MAX_ZOOM_FACTOR),
        ] {
            fs::write(&path, format!(r#"{{"zoom_factor": {written}}}"#)).expect("write zoom file");
            assert_eq!(load(&path).zoom_factor, expected, "written {written}");
        }
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn an_unusable_zoom_value_falls_back_to_the_default() {
        let path = temp_config_path("zoom-nan");
        fs::write(&path, r#"{"zoom_factor": -3}"#).expect("write unusable zoom");
        assert_eq!(load(&path).zoom_factor, DEFAULT_ZOOM_FACTOR);

        let mut config = Config {
            zoom_factor: f64::NAN,
            ..Config::default()
        };
        config.sanitize();
        assert_eq!(config.zoom_factor, DEFAULT_ZOOM_FACTOR);

        let mut config = Config {
            zoom_factor: f64::INFINITY,
            ..Config::default()
        };
        config.sanitize();
        assert_eq!(config.zoom_factor, DEFAULT_ZOOM_FACTOR);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn zoom_survives_a_save_and_load() {
        let path = temp_config_path("zoom-round-trip");
        save(
            &path,
            &Config {
                zoom_factor: 1.5,
                ..Config::default()
            },
        )
        .expect("save config");
        assert_eq!(load(&path).zoom_factor, 1.5);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let path = temp_config_path("clamp");
        fs::write(
            &path,
            r#"{"hidden_threshold_minutes": 0, "window": {"width": 10, "height": 99999}}"#,
        )
        .expect("write clamp file");
        let config = load(&path);
        assert_eq!(config.hidden_threshold_minutes, MIN_THRESHOLD_MINUTES);
        assert_eq!(config.window.width, MIN_WINDOW_WIDTH);
        assert_eq!(config.window.height, 10_000);
    }

    #[test]
    fn a_1_1_keep_ready_config_migrates_without_changing_behaviour() {
        let path = temp_config_path("migrate-keep-ready-true");
        fs::write(&path, r#"{"keep_ready": true}"#).expect("write 1.1 file");
        let config = load(&path);
        assert!(
            !config.destroy_enabled,
            "keep_ready true meant never destroy"
        );
        assert_eq!(
            config.legacy_keep_ready, None,
            "the retired key is consumed"
        );
        assert!(
            !serde_json::to_string(&config)
                .expect("serialise")
                .contains("keep_ready"),
            "the retired key must not be written back"
        );
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn a_1_1_config_that_destroyed_is_reset_to_off_once() {
        let path = temp_config_path("migrate-keep-ready-false");
        fs::write(&path, r#"{"keep_ready": false}"#).expect("write 1.1 file");
        let config = load(&path);
        assert!(
            !config.destroy_enabled,
            "1.1.2 turned this install into a destroying one; 1.1.3 resets it once"
        );
        assert!(config.destroy_default_applied);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn a_file_holding_both_switches_is_reset_once() {
        let path = temp_config_path("migrate-both");
        fs::write(
            &path,
            r#"{"keep_ready": true, "destroy_enabled": true, "destroy_default_applied": false}"#,
        )
        .expect("write file with both switches");
        let config = load(&path);
        assert!(
            !config.destroy_enabled,
            "the half migrated file is reset once, whatever the two keys say"
        );
        assert!(config.destroy_default_applied);
        assert_eq!(config.legacy_keep_ready, None);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn a_tick_after_the_reset_is_never_cleared_again() {
        let path = temp_config_path("migrate-tick-kept");
        fs::write(&path, r#"{"keep_ready": false}"#).expect("write 1.1 file");
        let mut config = load(&path);
        assert!(!config.destroy_enabled);
        config.destroy_enabled = true;
        save(&path, &config).expect("save the tick");
        let reloaded = load(&path);
        assert!(
            reloaded.destroy_enabled,
            "the one time reset must not clear a tick the user made afterwards"
        );
        assert!(reloaded.destroy_default_applied);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn a_config_without_either_switch_defaults_to_destroy_off() {
        let path = temp_config_path("migrate-fresh");
        fs::write(&path, "{}").expect("write empty file");
        assert!(!load(&path).destroy_enabled);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn a_retired_key_is_dropped_by_the_next_save() {
        let path = temp_config_path("migrate-write-back");
        fs::write(&path, r#"{"keep_ready": false}"#).expect("write 1.1 file");
        let config = load(&path);
        save(&path, &config).expect("save migrated config");
        let text = fs::read_to_string(&path).expect("read back");
        assert!(
            !text.contains("keep_ready"),
            "wrote back the retired key: {text}"
        );
        assert!(text.contains("\"destroy_enabled\": false"));
        assert!(text.contains("\"destroy_default_applied\": true"));
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn every_supported_setting_survives_a_save_and_load() {
        // The supported settings smoke check (#99): every user facing key in
        // the file, set to a non-default value at once, must come back
        // exactly. A key that save writes but load drops or rewrites is a
        // setting the user silently loses on the next start. Values stay
        // inside the ranges sanitize keeps, so nothing here tests clamping;
        // the clamp tests above own that.
        let path = temp_config_path("all-settings");
        let window = WindowState {
            width: 1200,
            height: 800,
            x: Some(10),
            y: Some(20),
            maximized: false,
        };
        let config = Config {
            window: window.clone(),
            window_by_profile: BTreeMap::from([(profile_key(true).to_string(), window)]),
            hidden_threshold_minutes: 45,
            gpu_acceleration: true,
            oled_black: true,
            window_border: "#123456".to_string(),
            destroy_enabled: true,
            destroy_default_applied: true,
            legacy_keep_ready: None,
            start_with_windows: true,
            first_hide_notice_shown: true,
            download_complete_dialog: false,
            zoom_factor: 1.5,
            always_on_top: true,
            experimental_native_replay: true,
            native_mode_retired: true,
            ram_warning_threshold_mib: 512,
            experimental_compact_shell: true,
            experimental_parallel_windows: true,
            command_palette_enabled: false,
            compact_left_mode: CompactLeftMode::Slim,
            compact_right_pinned: true,
            compact_right_tab: CompactRightTab::Window,
            hud_status_endpoint: Some("http://127.0.0.1:9/status".to_string()),
            update_check_enabled: false,
            last_update_check: Some("2026-01-01T00:00:00Z".to_string()),
            last_update_failure: Some("2026-01-02T00:00:00Z".to_string()),
            profile_cycle_hotkey: Some("Ctrl+Alt+P".to_string()),
            profile_direct_hotkeys: Some("off".to_string()),
            notifications_quiet: true,
            dismissed_version: Some("9.9.9".to_string()),
            dismissed_at: Some("2026-01-03T00:00:00Z".to_string()),
        };
        save(&path, &config).expect("save config");
        assert_eq!(load(&path), config);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn round_trip_save_and_load() {
        let path = temp_config_path("round-trip");
        let config = Config {
            destroy_enabled: true,
            download_complete_dialog: false,
            window: WindowState {
                x: Some(-1200),
                y: Some(40),
                maximized: true,
                ..WindowState::default()
            },
            window_by_profile: BTreeMap::from([(
                profile_key(false).to_string(),
                WindowState {
                    x: Some(-1200),
                    y: Some(40),
                    maximized: true,
                    ..WindowState::default()
                },
            )]),
            ..Config::default()
        };
        save(&path, &config).expect("save config");
        assert_eq!(load(&path), config);
    }

    #[test]
    fn compact_shell_is_off_by_default_and_round_trips() {
        let path = temp_config_path("compact-shell");
        assert!(!Config::default().experimental_compact_shell);
        let config = Config {
            experimental_compact_shell: true,
            compact_left_mode: CompactLeftMode::Slim,
            compact_right_pinned: true,
            compact_right_tab: CompactRightTab::Window,
            ..Config::default()
        };
        save(&path, &config).expect("save config");
        let loaded = load(&path);
        assert!(loaded.experimental_compact_shell);
        assert_eq!(loaded.compact_left_mode, CompactLeftMode::Slim);
        assert!(loaded.compact_right_pinned);
        assert_eq!(loaded.compact_right_tab, CompactRightTab::Window);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn parallel_windows_are_off_by_default_and_round_trip() {
        let path = temp_config_path("parallel-windows");
        let _ = fs::remove_file(&path);
        // A config written before the switch existed loads with
        // parallel windows off, so upgrading never opens a second
        // live window on its own (issue #7, gate 4).
        fs::write(&path, "{\"zoom_factor\": 1.0}").expect("write old config");
        assert!(!load(&path).experimental_parallel_windows);
        assert!(!Config::default().experimental_parallel_windows);
        let config = Config {
            experimental_parallel_windows: true,
            ..Config::default()
        };
        save(&path, &config).expect("save config");
        assert!(load(&path).experimental_parallel_windows);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn command_palette_is_on_by_default_and_round_trips_off() {
        let path = temp_config_path("command-palette");
        let _ = fs::remove_file(&path);
        // A config written before the switch existed loads with
        // the palette on; only an explicit false turns it off.
        fs::write(&path, "{\"zoom_factor\": 1.0}").expect("write old config");
        assert!(load(&path).command_palette_enabled);
        assert!(Config::default().command_palette_enabled);
        let config = Config {
            command_palette_enabled: false,
            ..Config::default()
        };
        save(&path, &config).expect("save config");
        assert!(!load(&path).command_palette_enabled);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn experimental_native_replay_is_opt_in_and_round_trips() {
        let path = temp_config_path("native-replay");
        let _ = fs::remove_file(&path);
        // A config written before the flag existed loads with it off.
        fs::write(&path, "{\"zoom_factor\": 1.0}").expect("write old config");
        assert!(!load(&path).native_replay_enabled());
        let config = Config {
            experimental_native_replay: true,
            ..Config::default()
        };
        save(&path, &config).expect("save config");
        assert!(load(&path).native_replay_enabled());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn retirement_switch_overrides_the_experimental_flag() {
        // The full matrix: retired wins over every opt-in, and clearing
        // retirement restores exactly what the flag said.
        for (experimental, retired, expected) in [
            (false, false, false),
            (true, false, true),
            (false, true, false),
            (true, true, false),
        ] {
            let config = Config {
                experimental_native_replay: experimental,
                native_mode_retired: retired,
                ..Config::default()
            };
            assert_eq!(
                config.native_replay_enabled(),
                expected,
                "experimental={experimental} retired={retired}"
            );
        }
        // And through the file, the way a maintainer would flip it.
        let path = temp_config_path("native-retired");
        let _ = fs::remove_file(&path);
        fs::write(
            &path,
            "{\"experimental_native_replay\": true, \"native_mode_retired\": true}",
        )
        .expect("write retired config");
        assert!(!load(&path).native_replay_enabled());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn always_on_top_round_trips_through_the_config_file() {
        let path = temp_config_path("always-on-top");
        let config = Config {
            always_on_top: true,
            ..Config::default()
        };
        save(&path, &config).expect("save config");
        assert!(load(&path).always_on_top);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }
    #[test]
    fn legacy_geometry_seeds_the_active_profile_once() {
        let path = temp_config_path("window-migration");
        fs::write(
            &path,
            r#"{"gpu_acceleration": true, "window": {"width": 800, "height": 600, "x": 10, "y": 20, "maximized": true}}"#,
        )
        .expect("write legacy file");
        let config = load(&path);
        assert_eq!(config.active_window().width, 800);
        assert_eq!(config.active_window().x, Some(10));
        assert!(config.active_window().maximized);
        save(&path, &config).expect("save migrated config");
        let text = fs::read_to_string(&path).expect("read back");
        assert!(text.contains("\"window_by_profile\""));
        assert!(text.contains("\"gpu-on\""));
        // The legacy mirror stays, so an older build restores the same geometry.
        assert_eq!(load(&path).window.width, 800);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn profiles_keep_separate_geometry_and_unknown_keys_survive() {
        let path = temp_config_path("window-profiles");
        let mut config = Config::default();
        config.record_active_window(WindowState {
            width: 900,
            ..WindowState::default()
        });
        config.gpu_acceleration = true;
        // No entry yet: defaults, not the other profile geometry.
        assert_eq!(config.active_window().width, DEFAULT_WINDOW_WIDTH);
        config.record_active_window(WindowState {
            width: 1200,
            maximized: true,
            ..WindowState::default()
        });
        config.window_by_profile.insert(
            "future-profile".to_string(),
            WindowState {
                width: 640,
                ..WindowState::default()
            },
        );
        save(&path, &config).expect("save config");
        let mut loaded = load(&path);
        assert_eq!(loaded.active_window().width, 1200);
        assert_eq!(
            loaded.window.width, 1200,
            "legacy field mirrors the active profile"
        );
        loaded.gpu_acceleration = false;
        assert_eq!(loaded.active_window().width, 900);
        assert_eq!(
            loaded.window_by_profile["future-profile"].width, 640,
            "unknown profile keys are preserved, never pruned"
        );
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn every_profile_entry_is_sanitized_and_a_corrupt_entry_falls_back() {
        let path = temp_config_path("window-sanitize");
        fs::write(
            &path,
            r#"{"window_by_profile": {"gpu-off": {"width": 10, "height": 99999}, "gpu-on": "not geometry", "other": {"width": 5, "height": 5}}}"#,
        )
        .expect("write file");
        let config = load(&path);
        assert_eq!(config.window_by_profile["gpu-off"].width, MIN_WINDOW_WIDTH);
        assert_eq!(config.window_by_profile["gpu-off"].height, 10_000);
        assert_eq!(
            config.window_by_profile["gpu-on"],
            WindowState::default(),
            "a corrupt entry falls back without taking the rest with it"
        );
        assert_eq!(config.window_by_profile["other"].width, MIN_WINDOW_WIDTH);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn maximized_observation_preserves_restore_geometry() {
        let saved = WindowState {
            width: 1000,
            height: 700,
            x: Some(30),
            y: Some(40),
            maximized: false,
        };
        let maximized = saved.observed(Some(true), Some((1920.0, 1040.0)), Some((-8, -8)));
        assert!(maximized.maximized);
        assert_eq!(maximized.width, 1000);
        assert_eq!(maximized.x, Some(30));
        let restored = maximized.observed(Some(false), Some((1100.4, 750.6)), Some((50, 60)));
        assert!(!restored.maximized);
        assert_eq!(restored.width, 1100);
        assert_eq!(restored.height, 751);
        assert_eq!(restored.x, Some(50));
    }
}
