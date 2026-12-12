use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

pub const MIN_THRESHOLD_MINUTES: u32 = 1;
pub const MAX_THRESHOLD_MINUTES: u32 = 1440;
pub const DEFAULT_THRESHOLD_MINUTES: u32 = 30;

pub const MIN_WINDOW_WIDTH: u32 = 900;
pub const MIN_WINDOW_HEIGHT: u32 = 600;
pub const DEFAULT_WINDOW_WIDTH: u32 = 1400;
pub const DEFAULT_WINDOW_HEIGHT: u32 = 900;

/// Everything Muse remembers between runs. Written as one hand editable JSON file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub window: WindowState,
    pub hidden_threshold_minutes: u32,
    pub gpu_acceleration: bool,
    pub keep_ready: bool,
    pub start_with_windows: bool,
    pub first_hide_notice_shown: bool,
    /// Show the small completion dialog when a download finishes. On by
    /// default: Windows can refuse a toast, and this dialog cannot be refused.
    pub download_complete_dialog: bool,
    /// Automatic update checks. On by default; the tray can turn them off.
    pub update_check_enabled: bool,
    /// UTC timestamp of the last successful check, set by the shell.
    pub last_update_check: Option<String>,
    /// UTC timestamp of the last failed automatic check. It holds the next
    /// automatic try back for six hours and clears on the next success.
    pub last_update_failure: Option<String>,
    /// Version the user answered Later on. Manual checks still show it.
    pub dismissed_version: Option<String>,
    /// UTC timestamp of that Later answer.
    pub dismissed_at: Option<String>,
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
            hidden_threshold_minutes: DEFAULT_THRESHOLD_MINUTES,
            gpu_acceleration: true,
            keep_ready: false,
            start_with_windows: false,
            first_hide_notice_shown: false,
            download_complete_dialog: true,
            update_check_enabled: true,
            last_update_check: None,
            last_update_failure: None,
            dismissed_version: None,
            dismissed_at: None,
        }
    }
}

impl Config {
    /// Keeps hand edited values inside ranges the app can survive.
    pub fn sanitize(&mut self) {
        self.hidden_threshold_minutes = self
            .hidden_threshold_minutes
            .clamp(MIN_THRESHOLD_MINUTES, MAX_THRESHOLD_MINUTES);
        self.window.width = self.window.width.clamp(MIN_WINDOW_WIDTH, 10_000);
        self.window.height = self.window.height.clamp(MIN_WINDOW_HEIGHT, 10_000);
    }
}

/// Reads the config file. Missing or unreadable file, and any parse error, both
/// fall back to safe defaults so the app always starts.
pub fn load(path: &Path) -> Config {
    let mut config = match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<Config>(&text) {
            Ok(config) => config,
            Err(error) => {
                log::warn!(
                    "config file {} is not valid JSON ({}), using defaults",
                    path.display(),
                    error
                );
                Config::default()
            }
        },
        Err(_) => Config::default(),
    };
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
        assert!(config.gpu_acceleration);
        assert!(!config.keep_ready);
        assert!(!config.start_with_windows);
        assert!(!config.first_hide_notice_shown);
        assert!(config.download_complete_dialog);
        assert_eq!(config.window.width, 1400);
        assert_eq!(config.window.height, 900);
        assert_eq!(config.window.x, None);
        assert!(!config.window.maximized);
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
        assert!(config.keep_ready);
        assert!(config.gpu_acceleration);
        assert!(
            config.download_complete_dialog,
            "a config file written before the option existed must keep the dialog on"
        );
        assert_eq!(config.window.width, 1400);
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
    fn round_trip_save_and_load() {
        let path = temp_config_path("round-trip");
        let config = Config {
            keep_ready: true,
            download_complete_dialog: false,
            window: WindowState {
                x: Some(-1200),
                y: Some(40),
                maximized: true,
                ..WindowState::default()
            },
            ..Config::default()
        };
        save(&path, &config).expect("save config");
        assert_eq!(load(&path), config);
    }
}
