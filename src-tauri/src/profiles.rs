use crate::config::{self, Config};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_ID: &str = "default";
pub const ACCENT_PRESETS: [&str; 7] = [
    "#c6a4ca", // orchid
    "#4cc2ff", // blue
    "#ff6b6b", // red
    "#6bff6b", // green
    "#ffd93d", // yellow
    "#c06bff", // purple
    "#ff9f43", // orange
];

/// Display names for `ACCENT_PRESETS`, in the same order.
pub const ACCENT_PRESET_NAMES: [&str; 7] = [
    "Orchid", "Blue", "Red", "Green", "Yellow", "Purple", "Orange",
];

/// Parses a `#rrggbb` accent colour. Anything else is refused, so a
/// hand edited registry can never paint the window an invented colour.
pub fn parse_accent(text: &str) -> Option<(u8, u8, u8)> {
    let hex = text.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16).ok();
    Some((channel(0..2)?, channel(2..4)?, channel(4..6)?))
}

/// Resolve only the native DWM border. Profile identity colours elsewhere
/// stay untouched. Default and none are the documented DWM COLORREF sentinels.
pub fn native_frame_border_color(setting: &str, profile: Option<&Profile>) -> u32 {
    if setting == "none" {
        return 0xffff_fffe;
    }
    let rgb = match setting {
        "system" => None,
        "profile-accent" => profile.and_then(|profile| parse_accent(&profile.accent)),
        custom => parse_accent(custom),
    };
    rgb.map_or(0xffff_ffff, |(red, green, blue)| {
        u32::from(red) | (u32::from(green) << 8) | (u32::from(blue) << 16)
    })
}

/// The stored form of an accent colour: lowercase `#rrggbb`, or `None`
/// when the input is not a colour this shell will use.
pub fn normalize_accent(text: &str) -> Option<String> {
    let (red, green, blue) = parse_accent(text)?;
    Some(format!("#{red:02x}{green:02x}{blue:02x}"))
}

/// The initials a shell surface shows for a profile with no avatar
/// source: the first character of the first word, plus the first
/// character of the second word when there is one, uppercased.
/// Characters are taken with `chars()`, so a multi-byte name cannot
/// split or panic. An empty or whitespace-only name falls back to
/// "?" rather than inventing a letter.
pub fn initials(name: &str) -> String {
    let mut result = String::new();
    for word in name.split_whitespace().take(2) {
        if let Some(first) = word.chars().next() {
            if let Some(upper) = first.to_uppercase().next() {
                result.push(upper);
            }
        }
    }
    if result.is_empty() {
        "?".to_string()
    } else {
        result
    }
}

/// The accent a shell surface paints for one profile: the stored
/// colour when it validates, otherwise the preset for this one based
/// position. The raw registry string never reaches CSS, so a hand
/// edited registry cannot paint an invented colour.
pub fn accent_or_preset(accent: &str, position: usize) -> String {
    normalize_accent(accent).unwrap_or_else(|| {
        ACCENT_PRESETS[position.saturating_sub(1) % ACCENT_PRESETS.len()].to_string()
    })
}

/// The text colour that stays legible on an accent background,
/// chosen by relative luminance. The pastel presets all take dark
/// text; a dark custom colour takes the shell's light text. An
/// unparseable colour is treated as dark, matching the fallback
/// surfaces paint behind it.
pub fn accent_text_color(accent: &str) -> &'static str {
    let Some((red, green, blue)) = parse_accent(accent) else {
        return crate::palette::TEXT_CSS;
    };
    let linear = |channel: u8| {
        let value = f64::from(channel) / 255.0;
        if value <= 0.03928 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue);
    // Above this luminance dark text has the higher contrast ratio.
    if luminance > 0.18 {
        "#000000"
    } else {
        crate::palette::TEXT_CSS
    }
}

/// Sets one profile's accent colour. The value is normalized before it
/// is stored, and an invalid colour changes nothing.
pub fn set_accent(registry: &mut Registry, id: &str, accent: &str) -> Result<(), ProfileError> {
    let normalized = normalize_accent(accent)
        .ok_or_else(|| ProfileError::InvalidName(format!("not a hex colour: {accent}")))?;
    let profile = registry
        .profiles
        .iter_mut()
        .find(|p| p.id == id)
        .ok_or_else(|| ProfileError::NotFound(id.to_string()))?;
    profile.accent = normalized;
    Ok(())
}

const RESERVED_IDS: &[&str] = &[
    "default",
    "profiles",
    "config",
    "webview2",
    "webview2-gpu-off",
    "logs",
];

const WINDOWS_DEVICE_NAMES: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub accent: String,
    pub created: i64,
    pub last_used: i64,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: DEFAULT_ID.to_string(),
            name: "Default".to_string(),
            accent: ACCENT_PRESETS[0].to_string(),
            created: 0,
            last_used: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Registry {
    pub version: u32,
    pub active_id: String,
    pub profiles: Vec<Profile>,
}

impl Default for Registry {
    fn default() -> Self {
        let now = now();
        Self {
            version: 1,
            active_id: DEFAULT_ID.to_string(),
            profiles: vec![Profile {
                id: DEFAULT_ID.to_string(),
                name: "Default".to_string(),
                accent: ACCENT_PRESETS[0].to_string(),
                created: now,
                last_used: now,
            }],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilePaths {
    pub config_file: PathBuf,
    pub webview_gpu_on: PathBuf,
    pub webview_gpu_off: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileError {
    NotFound(String),
    ActiveProfile,
    DefaultProfile,
    InvalidName(String),
    Io(String),
}

impl std::fmt::Display for ProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProfileError::NotFound(id) => write!(f, "profile not found: {id}"),
            ProfileError::ActiveProfile => write!(f, "cannot delete the active profile"),
            ProfileError::DefaultProfile => write!(f, "cannot delete the default profile"),
            ProfileError::InvalidName(msg) => write!(f, "invalid profile name: {msg}"),
            ProfileError::Io(msg) => write!(f, "I/O error: {msg}"),
        }
    }
}

impl std::error::Error for ProfileError {}

impl From<io::Error> for ProfileError {
    fn from(err: io::Error) -> Self {
        ProfileError::Io(err.to_string())
    }
}

/// The active profile, if the registry still contains it. A dangling
/// `active_id` is repaired on load, so callers normally get a profile;
/// `None` is the honest answer for a hand edited registry in between.
pub fn active_profile(registry: &Registry) -> Option<&Profile> {
    registry
        .profiles
        .iter()
        .find(|p| p.id == registry.active_id)
}

/// The menu label for one profile in a switcher. The one based menu
/// position leads, and positions 1 to 9 carry their Ctrl+Shift+digit
/// shortcut, so the mapping is discoverable from the menu itself.
/// The active profile is named as such in words, not only by a
/// checkmark, so the current account is never ambiguous. Only the
/// active profile can have a live window in the restart based model,
/// so no other row claims a state.
pub fn switcher_label(profile: &Profile, active_id: &str, position: usize) -> String {
    let name = if profile.id == active_id {
        format!("{} (active)", profile.name)
    } else {
        profile.name.clone()
    };
    if (1..=9).contains(&position) {
        format!("{position}. {name} (Ctrl+Shift+{position})")
    } else {
        format!("{position}. {name}")
    }
}

/// The profile a cycle hotkey press lands on: the next one in
/// registry order, wrapping at the end. `None` when there is nothing
/// to cycle to, so a single profile install never restarts itself.
pub fn cycle_target(registry: &Registry) -> Option<&Profile> {
    if registry.profiles.len() < 2 {
        return None;
    }
    let active = registry
        .profiles
        .iter()
        .position(|p| p.id == registry.active_id)
        .unwrap_or(0);
    registry
        .profiles
        .get((active + 1) % registry.profiles.len())
}

/// The profile at a one based position, for Ctrl+Shift+1 to
/// Ctrl+Shift+9.
/// Positions past the end are `None`, and the key then belongs to the
/// page untouched.
pub fn profile_at_position(registry: &Registry, position: usize) -> Option<&Profile> {
    if position == 0 {
        return None;
    }
    registry.profiles.get(position - 1)
}

/// Moves one profile to a new position in registry order, which
/// is the single order the tray menu, the account rail, the
/// command palette and Ctrl+Shift+digit all read, so a reorder
/// shows up on every surface at once. The index is clamped to the
/// registry bounds, moving to the current position is a no-op
/// success, and `active_id` never changes. An unknown id is
/// refused and changes nothing. No schema change: the registry
/// file already stores order.
pub fn reorder(registry: &mut Registry, id: &str, new_index: usize) -> Result<(), ProfileError> {
    let Some(current) = registry.profiles.iter().position(|p| p.id == id) else {
        return Err(ProfileError::NotFound(id.to_string()));
    };
    let target = new_index.min(registry.profiles.len() - 1);
    if target != current {
        let profile = registry.profiles.remove(current);
        registry.profiles.insert(target, profile);
    }
    Ok(())
}

/// Returns the current Unix timestamp in seconds.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

/// Loads the registry from `profiles.json` at `root`. If the file is missing,
/// seeds a default-only registry. If it exists but does not parse, logs a
/// warning, renames the corrupt file to `profiles.json.corrupt-<unix>` and
/// continues with a seeded default-only registry. A dangling `active_id` falls
/// back to `default` and is repaired on the next save.
pub fn load_or_migrate(root: &Path) -> Registry {
    let registry_path = root.join("profiles.json");
    match fs::read_to_string(&registry_path) {
        Ok(text) => match serde_json::from_str::<Registry>(&text) {
            Ok(mut registry) => {
                // The default profile must always exist: it maps to the
                // legacy root paths, so a registry without it (hand-edited
                // or truncated to an empty list) would strand the fallback.
                if !registry.profiles.iter().any(|p| p.id == DEFAULT_ID) {
                    registry.profiles.insert(0, Profile::default());
                }
                // Repair dangling active_id
                if !registry.profiles.iter().any(|p| p.id == registry.active_id) {
                    log::warn!(
                        "registry active_id '{}' not found, falling back to 'default'",
                        registry.active_id
                    );
                    registry.active_id = DEFAULT_ID.to_string();
                }
                registry
            }
            Err(error) => {
                log::warn!(
                    "profiles.json is not valid JSON ({}), renaming aside and seeding default",
                    error
                );
                let corrupt_name = format!("profiles.json.corrupt-{}", now());
                let corrupt_path = root.join(corrupt_name);
                if let Err(e) = fs::rename(&registry_path, &corrupt_path) {
                    log::error!("failed to rename corrupt profiles.json: {e}");
                }
                Registry::default()
            }
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => Registry::default(),
        Err(error) => {
            // Unreadable for a reason other than absence (permissions, a
            // directory in the way): do not seed over it. Returning the
            // default-only registry keeps the app on the legacy paths, and
            // the next save will surface the underlying error.
            log::warn!("profiles.json could not be read ({error}); using default profile");
            Registry::default()
        }
    }
}

/// Saves the registry to `profiles.json` at `root` using atomic write
/// (sibling `.tmp`, `sync_all`, rename) via `config::write_atomically`.
pub fn save(root: &Path, registry: &Registry) -> io::Result<()> {
    save_to(&root.join("profiles.json"), registry)
}

/// Saves the registry to an explicit `profiles.json` path, for callers that
/// already carry the resolved registry file location.
pub fn save_to(registry_file: &Path, registry: &Registry) -> io::Result<()> {
    let text = serde_json::to_string_pretty(registry).map_err(io::Error::other)?;
    config::write_atomically(registry_file, &format!("{text}\n"))
}

/// Returns the per-profile paths for `id`. For the default profile these are
/// the legacy root-level paths (config.json, webview2/, webview2-gpu-off/).
/// For other profiles they are under `profiles/<id>/`.
pub fn resolve_paths(root: &Path, id: &str) -> ProfilePaths {
    if id == DEFAULT_ID {
        ProfilePaths {
            config_file: root.join("config.json"),
            webview_gpu_on: root.join("webview2"),
            webview_gpu_off: root.join("webview2-gpu-off"),
        }
    } else {
        let profile_dir = root.join("profiles").join(id);
        ProfilePaths {
            config_file: profile_dir.join("config.json"),
            webview_gpu_on: profile_dir.join("webview2"),
            webview_gpu_off: profile_dir.join("webview2-gpu-off"),
        }
    }
}

/// The settings a new profile starts with, copied from the profile it
/// was created from. Only shell preferences travel: OLED black, GPU
/// mode, the destroy threshold and switch, zoom, and the other tray
/// choices. Window geometry, the status endpoint, update bookkeeping
/// and first run flags start fresh, and sign-in data is never copied
/// at all, because the WebView2 directories are not created here.
/// Start with Windows is carried over on purpose: it is machine
/// state, and a new profile that disagreed would flip the autostart
/// entry off on first switch.
pub fn copied_settings(source: &Config) -> Config {
    Config {
        hidden_threshold_minutes: source.hidden_threshold_minutes,
        gpu_acceleration: source.gpu_acceleration,
        oled_black: source.oled_black,
        window_border: source.window_border.clone(),
        destroy_enabled: source.destroy_enabled,
        start_with_windows: source.start_with_windows,
        download_complete_dialog: source.download_complete_dialog,
        zoom_factor: source.zoom_factor,
        always_on_top: source.always_on_top,
        ram_warning_threshold_mib: source.ram_warning_threshold_mib,
        experimental_compact_shell: source.experimental_compact_shell,
        experimental_parallel_windows: source.experimental_parallel_windows,
        compact_left_mode: source.compact_left_mode,
        compact_right_pinned: source.compact_right_pinned,
        compact_right_tab: source.compact_right_tab,
        update_check_enabled: source.update_check_enabled,
        profile_cycle_hotkey: source.profile_cycle_hotkey.clone(),
        profile_direct_hotkeys: source.profile_direct_hotkeys.clone(),
        notifications_quiet: source.notifications_quiet,
        ..Config::default()
    }
}

/// Creates a new profile with the given display `name`, seeding its
/// `config.json` from `seed_config`. Allocates a unique slug `id` (collision
/// suffix `-2`, `-3`, case-insensitive). Rejects reserved ids and Windows
/// device names. Ordering: create directory and seed config first, then append
/// to registry and save. On registry save failure, removes the created
/// directory best-effort and returns the error.
pub fn create(
    root: &Path,
    registry: &mut Registry,
    name: &str,
    seed_config: &Config,
) -> io::Result<Profile> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "profile name cannot be empty or whitespace",
        ));
    }

    let id = allocate_id(registry, trimmed);
    let now = now();
    let accent = next_accent(registry);

    let paths = resolve_paths(root, &id);
    let profile_dir = paths
        .config_file
        .parent()
        .expect("profile config always has a parent directory")
        .to_path_buf();
    // Refuse to adopt an existing directory: it may be an orphan from a
    // crashed create or a corrupt-registry fallback, and its sign-in data
    // must not silently become this profile's. The WebView2 directories are
    // deliberately not created here; the GPU-off sign-in notice keys off
    // whether that directory exists yet.
    if profile_dir.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "profile directory already exists: {}",
                profile_dir.display()
            ),
        ));
    }
    fs::create_dir_all(&profile_dir)?;

    // Seed the profile's config.json from the copied shell settings
    // only. On failure the just-created directory is removed so a
    // retry is not blocked by it.
    if let Err(e) = config::save(&paths.config_file, &copied_settings(seed_config)) {
        let _ = fs::remove_dir_all(&profile_dir);
        return Err(e);
    }

    let profile = Profile {
        id: id.clone(),
        name: trimmed.to_string(),
        accent: accent.to_string(),
        created: now,
        last_used: now,
    };

    registry.profiles.push(profile.clone());

    // Save registry; on failure, clean up the created directory and roll
    // the in-memory registry back so it matches what is on disk.
    if let Err(e) = save(root, registry) {
        registry.profiles.retain(|p| p.id != id);
        let _ = fs::remove_dir_all(&profile_dir);
        return Err(e);
    }

    Ok(profile)
}

/// Renames the profile with `id` to `name`. Only the `name` field changes;
/// the `id` and directory never move. Returns `ProfileError::NotFound` if no
/// such profile, `ProfileError::InvalidName` if the name is empty/whitespace.
pub fn rename(registry: &mut Registry, id: &str, name: &str) -> Result<(), ProfileError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(ProfileError::InvalidName(
            "profile name cannot be empty or whitespace".to_string(),
        ));
    }

    let profile = registry
        .profiles
        .iter_mut()
        .find(|p| p.id == id)
        .ok_or_else(|| ProfileError::NotFound(id.to_string()))?;

    profile.name = trimmed.to_string();
    Ok(())
}

/// Deletes the profile with `id`. Safety invariants:
/// - Refuses if `id` is the active profile (`ProfileError::ActiveProfile`).
/// - Refuses if `id` is the default profile (`ProfileError::DefaultProfile`).
/// - Canonicalizes `<root>/profiles` and the target; requires target to be a
///   direct child of `profiles/`; refuses if target is a symlink/reparse point.
/// - Ordering: remove registry entry and save first, then delete directory.
///   Directory-delete failure after registry save is logged and surfaced.
pub fn delete(root: &Path, registry: &mut Registry, id: &str) -> Result<(), ProfileError> {
    if id == DEFAULT_ID {
        return Err(ProfileError::DefaultProfile);
    }
    if id == registry.active_id {
        return Err(ProfileError::ActiveProfile);
    }

    // Find the profile first
    let _profile = registry
        .profiles
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| ProfileError::NotFound(id.to_string()))?;

    // Containment check: target must be a direct child of root/profiles/
    let profiles_dir = root.join("profiles");
    let target_dir = profiles_dir.join(id);

    // Refuse symlinks/reparse points. symlink_metadata does not follow the
    // link; fs::metadata would, and its file_type is never a symlink.
    let target_exists = match fs::symlink_metadata(&target_dir) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(ProfileError::Io(
                    "target is a symlink or reparse point".to_string(),
                ));
            }
            true
        }
        // A registry entry whose directory is already gone can still be
        // removed; otherwise it could never be deleted from the UI.
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(ProfileError::Io(e.to_string())),
    };

    if target_exists {
        let canonical_profiles =
            fs::canonicalize(&profiles_dir).map_err(|e| ProfileError::Io(e.to_string()))?;
        let canonical_target =
            fs::canonicalize(&target_dir).map_err(|e| ProfileError::Io(e.to_string()))?;

        // Must be a direct child (one level deeper). This also refuses a
        // hand-edited registry id containing path separators or `..`.
        let target_parent = canonical_target
            .parent()
            .ok_or_else(|| ProfileError::Io("target has no parent".to_string()))?;

        if target_parent != canonical_profiles {
            return Err(ProfileError::Io(
                "target is not a direct child of profiles directory".to_string(),
            ));
        }
    }

    // Remove from registry first; roll the in-memory registry back if the
    // save fails so it matches what is on disk.
    let removed: Vec<Profile> = registry
        .profiles
        .iter()
        .filter(|p| p.id == id)
        .cloned()
        .collect();
    registry.profiles.retain(|p| p.id != id);
    if let Err(e) = save(root, registry) {
        registry.profiles.extend(removed);
        return Err(ProfileError::Io(e.to_string()));
    }

    // Then delete the directory
    if target_exists {
        if let Err(e) = fs::remove_dir_all(&target_dir) {
            log::error!(
                "failed to delete profile directory {}: {}",
                target_dir.display(),
                e
            );
            return Err(ProfileError::Io(e.to_string()));
        }
    }

    Ok(())
}

/// Converts a display name into a slug: lowercase, `[a-z0-9-]`, max 48 chars,
/// no leading/trailing hyphens, no consecutive hyphens, no `..`, no trailing
/// dots, no spaces.
pub fn slugify(name: &str) -> String {
    let mut slug = String::new();
    let mut prev_was_hyphen = false;

    for ch in name.to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
            prev_was_hyphen = false;
        } else {
            // Any non-alphanumeric character acts as a separator
            if !prev_was_hyphen && !slug.is_empty() {
                slug.push('-');
                prev_was_hyphen = true;
            }
        }
    }

    // Trim trailing hyphens and dots
    while slug.ends_with('-') || slug.ends_with('.') {
        slug.pop();
    }

    // Truncate to 48 chars, then re-trim
    if slug.len() > 48 {
        slug.truncate(48);
        while slug.ends_with('-') || slug.ends_with('.') {
            slug.pop();
        }
    }

    // If empty after all that, provide a fallback
    if slug.is_empty() {
        slug = "profile".to_string();
    }

    slug
}

/// Allocates a unique id from `name`: slugifies, rejects reserved and Windows
/// device names, appends `-2`, `-3` on case-insensitive collision with existing
/// profiles.
pub fn allocate_id(registry: &Registry, name: &str) -> String {
    let base = slugify(name);

    let taken = |candidate: &str| {
        RESERVED_IDS
            .iter()
            .any(|r| r.eq_ignore_ascii_case(candidate))
            || WINDOWS_DEVICE_NAMES
                .iter()
                .any(|d| d.eq_ignore_ascii_case(candidate))
            || registry
                .profiles
                .iter()
                .any(|p| p.id.eq_ignore_ascii_case(candidate))
    };

    if !taken(&base) {
        return base;
    }
    // Collision, reserved id, or Windows device name: suffix -2, -3, ...,
    // truncating the base so the result stays within the 48-char limit.
    let mut suffix = 2;
    loop {
        let tail = format!("-{suffix}");
        let keep = 48usize.saturating_sub(tail.len());
        let stem = base[..keep.min(base.len())].trim_end_matches('-');
        let candidate = format!("{stem}{tail}");
        if !taken(&candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

/// Returns the next accent colour from the preset rotation, cycling
/// deterministically based on the number of existing profiles.
pub fn next_accent(registry: &Registry) -> &'static str {
    let index = registry.profiles.len() % ACCENT_PRESETS.len();
    ACCENT_PRESETS[index]
}

/// Computes the recursive disk usage of a profile's data directory in bytes.
/// For the default profile, sums `webview2/`, `webview2-gpu-off/`, and `config.json`.
/// For other profiles, sums the entire `profiles/<id>/` tree.
/// Returns `None` on any walk failure so the UI can omit the size instead of
/// printing a fabricated zero.
pub fn disk_usage(root: &Path, id: &str) -> Option<u64> {
    let paths = resolve_paths(root, id);

    if id == DEFAULT_ID {
        // A missing component (most installs have no webview2-gpu-off/)
        // counts as zero; only a walk failure yields None. If nothing
        // exists at all there is no size to report.
        let mut total = 0u64;
        let mut any = false;
        for path in [
            &paths.webview_gpu_on,
            &paths.webview_gpu_off,
            &paths.config_file,
        ] {
            match path_size(path) {
                Some(size) => {
                    any = true;
                    total = total.checked_add(size)?;
                }
                None if !path.exists() => {}
                None => return None,
            }
        }
        if any {
            Some(total)
        } else {
            None
        }
    } else {
        let profile_dir = root.join("profiles").join(id);
        path_size(&profile_dir)
    }
}

fn path_size(path: &Path) -> Option<u64> {
    if !path.exists() {
        return None;
    }
    let meta = fs::metadata(path).ok()?;
    if meta.is_file() {
        Some(meta.len())
    } else if meta.is_dir() {
        dir_size(path)
    } else {
        None
    }
}

fn dir_size(path: &Path) -> Option<u64> {
    let mut total = 0u64;
    for entry in fs::read_dir(path).ok()? {
        // Propagate entry errors instead of silently undercounting, and do
        // not follow symlinks (a link cycle would recurse forever).
        let entry = entry.ok()?;
        let meta = fs::symlink_metadata(entry.path()).ok()?;
        if meta.is_file() {
            total = total.checked_add(meta.len())?;
        } else if meta.is_dir() {
            total = total.checked_add(dir_size(&entry.path())?)?;
        }
    }
    Some(total)
}

/// Formats bytes into a human-readable string with binary units and one
/// decimal place (e.g., "412.6 MiB").
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes == 0 {
        return "0 B".to_string();
    }
    let mut size = bytes as f64;
    let mut unit_index = 0;
    while size >= 1024.0 && unit_index < UNITS.len() - 1 {
        size /= 1024.0;
        unit_index += 1;
    }
    format!("{:.1} {}", size, UNITS[unit_index])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("muse-profile-test-{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn registry_round_trip_through_save_and_load_or_migrate() {
        let root = temp_root("round-trip");
        let mut registry = Registry {
            active_id: "default".to_string(),
            ..Default::default()
        };
        registry.profiles[0].created = 1700000000;
        registry.profiles[0].last_used = 1700000001;
        registry.profiles.push(Profile {
            id: "work".to_string(),
            name: "Work".to_string(),
            accent: "#ff6b6b".to_string(),
            created: 1700000002,
            last_used: 1700000003,
        });
        save(&root, &registry).expect("save registry");
        let loaded = load_or_migrate(&root);
        assert_eq!(loaded, registry);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn native_frame_border_is_independent_from_profile_accent() {
        let mut profile = Profile {
            accent: "#123456".to_string(),
            ..Default::default()
        };
        assert_eq!(
            native_frame_border_color("system", Some(&profile)),
            0xffff_ffff
        );
        assert_eq!(
            native_frame_border_color("none", Some(&profile)),
            0xffff_fffe
        );
        assert_eq!(
            native_frame_border_color("profile-accent", Some(&profile)),
            0x0056_3412
        );
        assert_eq!(
            native_frame_border_color("#abcdef", Some(&profile)),
            0x00ef_cdab
        );
        assert_eq!(
            native_frame_border_color("invalid", Some(&profile)),
            0xffff_ffff
        );
        assert_eq!(
            native_frame_border_color("profile-accent", None),
            0xffff_ffff
        );
        profile.accent = "invalid".to_string();
        assert_eq!(
            native_frame_border_color("profile-accent", Some(&profile)),
            0xffff_ffff
        );
    }

    #[test]
    fn missing_registry_seeds_exactly_one_default_profile() {
        let root = temp_root("missing");
        let registry = load_or_migrate(&root);
        assert_eq!(registry.version, 1);
        assert_eq!(registry.active_id, DEFAULT_ID);
        assert_eq!(registry.profiles.len(), 1);
        assert_eq!(registry.profiles[0].id, DEFAULT_ID);
        assert_eq!(registry.profiles[0].name, "Default");
        assert_eq!(registry.profiles[0].accent, ACCENT_PRESETS[0]);

        let paths = resolve_paths(&root, DEFAULT_ID);
        assert_eq!(paths.config_file, root.join("config.json"));
        assert_eq!(paths.webview_gpu_on, root.join("webview2"));
        assert_eq!(paths.webview_gpu_off, root.join("webview2-gpu-off"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn corrupt_registry_is_renamed_aside_and_default_returned() {
        let root = temp_root("corrupt");
        let registry_path = root.join("profiles.json");
        fs::write(&registry_path, "{ this is not json").expect("write corrupt file");

        // Create an orphan profile directory to verify it's untouched
        let orphan = root.join("profiles").join("orphan");
        fs::create_dir_all(&orphan).expect("create orphan dir");
        fs::write(orphan.join("config.json"), "{}").expect("write orphan config");

        let registry = load_or_migrate(&root);
        assert_eq!(registry.profiles.len(), 1);
        assert_eq!(registry.profiles[0].id, DEFAULT_ID);

        // Corrupt file should be renamed aside
        let corrupt_files: Vec<_> = fs::read_dir(&root)
            .expect("read dir")
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("profiles.json.corrupt-")
            })
            .collect();
        assert_eq!(corrupt_files.len(), 1);

        // Orphan directory should be untouched
        assert!(orphan.exists());
        assert!(orphan.join("config.json").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn slug_allocation_collisions_suffix_correctly() {
        let mut registry = Registry::default();
        registry.profiles.push(Profile {
            id: "work".to_string(),
            name: "Work".to_string(),
            accent: "#ff6b6b".to_string(),
            created: 1,
            last_used: 1,
        });

        let id1 = allocate_id(&registry, "Work");
        assert_eq!(id1, "work-2");

        registry.profiles.push(Profile {
            id: "work-2".to_string(),
            name: "Work 2".to_string(),
            accent: "#6bff6b".to_string(),
            created: 2,
            last_used: 2,
        });

        let id2 = allocate_id(&registry, "Work");
        assert_eq!(id2, "work-3");
    }

    #[test]
    fn case_insensitive_collisions_do_not_reuse_an_id() {
        let mut registry = Registry::default();
        registry.profiles.push(Profile {
            id: "Work".to_string(),
            name: "Work".to_string(),
            accent: "#ff6b6b".to_string(),
            created: 1,
            last_used: 1,
        });

        // "work" (lowercase) should not reuse "Work"
        let id = allocate_id(&registry, "work");
        assert_eq!(id, "work-2");
    }

    #[test]
    fn reserved_names_are_never_allocated() {
        let registry = Registry::default();
        for reserved in RESERVED_IDS {
            let id = allocate_id(&registry, reserved);
            assert_ne!(id, *reserved);
            assert!(id.starts_with(&format!("{reserved}-")));
        }
    }

    #[test]
    fn windows_device_names_are_never_allocated() {
        let registry = Registry::default();
        for device in WINDOWS_DEVICE_NAMES {
            let id = allocate_id(&registry, device);
            assert_ne!(id, *device);
            assert!(id.starts_with(&format!("{device}-")));
        }
    }

    #[test]
    fn create_rename_delete_round_trip_through_registry_file() {
        let root = temp_root("crud");
        let mut registry = load_or_migrate(&root);
        let seed_config = Config::default();

        // Create
        let profile =
            create(&root, &mut registry, "Work Profile", &seed_config).expect("create profile");
        assert_eq!(profile.name, "Work Profile");
        assert_eq!(profile.id, "work-profile");
        assert_eq!(registry.profiles.len(), 2);

        // Rename
        rename(&mut registry, &profile.id, "Work Renamed").expect("rename profile");
        save(&root, &registry).expect("save after rename");
        let reloaded = load_or_migrate(&root);
        let renamed = reloaded
            .profiles
            .iter()
            .find(|p| p.id == profile.id)
            .unwrap();
        assert_eq!(renamed.name, "Work Renamed");
        assert_eq!(renamed.id, profile.id); // id unchanged

        // Delete
        delete(&root, &mut registry, &profile.id).expect("delete profile");
        save(&root, &registry).expect("save after delete");
        let reloaded = load_or_migrate(&root);
        assert_eq!(reloaded.profiles.len(), 1);
        assert!(reloaded.profiles.iter().all(|p| p.id != profile.id));

        // Profile directory should be gone
        let profile_dir = root.join("profiles").join(&profile.id);
        assert!(!profile_dir.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_refuses_active_profile() {
        let root = temp_root("delete-active");
        let mut registry = load_or_migrate(&root);
        let seed_config = Config::default();

        let profile = create(&root, &mut registry, "Work", &seed_config).expect("create");
        registry.active_id = profile.id.clone();
        save(&root, &registry).expect("save active");

        let err = delete(&root, &mut registry, &profile.id).expect_err("delete active should fail");
        assert!(matches!(err, ProfileError::ActiveProfile));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_refuses_default_profile() {
        let root = temp_root("delete-default");
        let mut registry = load_or_migrate(&root);
        let seed_config = Config::default();

        create(&root, &mut registry, "Work", &seed_config).expect("create");

        let err = delete(&root, &mut registry, DEFAULT_ID).expect_err("delete default should fail");
        assert!(matches!(err, ProfileError::DefaultProfile));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_containment_check_refuses_target_outside_profiles() {
        let root = temp_root("delete-containment");
        // A hand-edited registry id that escapes profiles/ must be refused
        // and the outside directory left intact.
        let outside = root.join("outside");
        fs::create_dir_all(&outside).expect("create outside dir");
        fs::write(outside.join("keep.txt"), "keep").expect("write marker");

        let mut registry = Registry::default();
        registry.profiles.push(Profile {
            id: "../outside".to_string(),
            name: "Escape".to_string(),
            accent: "#ff6b6b".to_string(),
            created: 1,
            last_used: 1,
        });

        let err =
            delete(&root, &mut registry, "../outside").expect_err("escaping id should be refused");
        assert!(matches!(err, ProfileError::Io(_)));
        assert!(outside.join("keep.txt").exists());
        // Registry entry survives a refused delete.
        assert!(registry.profiles.iter().any(|p| p.id == "../outside"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reserved_suffix_still_avoids_collisions_and_length_cap() {
        let mut registry = Registry::default();
        registry.profiles.push(Profile {
            id: "default-2".to_string(),
            name: "Default 2".to_string(),
            accent: "#ff6b6b".to_string(),
            created: 1,
            last_used: 1,
        });
        assert_eq!(allocate_id(&registry, "default"), "default-3");
        assert_eq!(allocate_id(&registry, "con"), "con-2");

        let long = "a".repeat(60);
        registry.profiles.push(Profile {
            id: "a".repeat(48),
            name: "Long".to_string(),
            accent: "#ff6b6b".to_string(),
            created: 1,
            last_used: 1,
        });
        let id = allocate_id(&registry, &long);
        assert!(id.len() <= 48, "id {id} exceeds 48 chars");
        assert!(id.ends_with("-2"));
    }

    #[test]
    fn create_does_not_precreate_webview_dirs_or_adopt_orphans() {
        let root = temp_root("create-orphan");
        let mut registry = load_or_migrate(&root);
        let seed_config = Config::default();

        let profile = create(&root, &mut registry, "Work", &seed_config).expect("create");
        let dir = root.join("profiles").join(&profile.id);
        assert!(dir.join("config.json").exists());
        assert!(!dir.join("webview2").exists());
        assert!(!dir.join("webview2-gpu-off").exists());

        // An orphan directory with the next allocated id blocks adoption.
        let orphan = root.join("profiles").join("play");
        fs::create_dir_all(&orphan).expect("create orphan");
        fs::write(orphan.join("config.json"), "{}").expect("orphan config");
        let err = create(&root, &mut registry, "Play", &seed_config)
            .expect_err("orphan adoption should be refused");
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert!(registry.profiles.iter().all(|p| p.id != "play"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn default_disk_usage_tolerates_missing_gpu_off_dir() {
        let root = temp_root("disk-default-partial");
        fs::create_dir_all(root.join("webview2")).expect("create webview2");
        fs::write(root.join("webview2").join("f"), "12345").expect("write file");
        fs::write(root.join("config.json"), "{}").expect("write config");
        assert_eq!(disk_usage(&root, DEFAULT_ID), Some(7));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn registry_without_default_entry_is_repaired() {
        let root = temp_root("no-default");
        fs::write(
            root.join("profiles.json"),
            r#"{"version":1,"active_id":"ghost","profiles":[]}"#,
        )
        .expect("write registry");
        let registry = load_or_migrate(&root);
        assert_eq!(registry.active_id, DEFAULT_ID);
        assert!(registry.profiles.iter().any(|p| p.id == DEFAULT_ID));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn disk_usage_matches_summed_file_sizes() {
        let root = temp_root("disk-usage");
        let mut registry = load_or_migrate(&root);
        let seed_config = Config::default();

        let profile = create(&root, &mut registry, "Work", &seed_config).expect("create");

        // Write some known-size files
        let profile_dir = root.join("profiles").join(&profile.id);
        fs::create_dir_all(profile_dir.join("webview2")).expect("create webview2");
        fs::create_dir_all(profile_dir.join("webview2-gpu-off")).expect("create gpu-off");
        fs::write(profile_dir.join("config.json"), "{}").expect("write config");
        fs::write(profile_dir.join("webview2").join("file1"), "hello").expect("write file1");
        fs::write(profile_dir.join("webview2").join("file2"), "world").expect("write file2");
        fs::write(profile_dir.join("webview2-gpu-off").join("file3"), "test").expect("write file3");

        let usage = disk_usage(&root, &profile.id).expect("disk usage");
        // config.json (2) + file1 (5) + file2 (5) + file3 (4) = 16
        assert_eq!(usage, 16);

        // Default profile usage - create directories first
        fs::create_dir_all(root.join("webview2")).expect("create webview2");
        fs::create_dir_all(root.join("webview2-gpu-off")).expect("create webview2-gpu-off");
        fs::write(root.join("config.json"), "{}").expect("write default config");
        fs::write(root.join("webview2").join("default1"), "data").expect("write default1");
        fs::write(root.join("webview2-gpu-off").join("default2"), "info").expect("write default2");
        let default_usage = disk_usage(&root, DEFAULT_ID).expect("default disk usage");
        assert_eq!(default_usage, 2 + 4 + 4); // config.json + default1 + default2

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn human_size_formatting_at_boundaries() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(512), "512.0 B");
        assert_eq!(human_size(1023), "1023.0 B");
        assert_eq!(human_size(1024), "1.0 KiB");
        assert_eq!(human_size(1024 * 1024), "1.0 MiB");
        assert_eq!(human_size(1024 * 1024 * 1024), "1.0 GiB");
        assert_eq!(human_size(1024 * 1024 * 1024 * 1024), "1.0 TiB");
        // 412.6 MiB example
        assert_eq!(human_size(432_640_000), "412.6 MiB");
    }

    #[test]
    fn unreadable_tree_yields_none() {
        let root = temp_root("unreadable");
        // Don't create the directory, so disk_usage returns None
        let usage = disk_usage(&root, "nonexistent");
        assert_eq!(usage, None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn accent_rotation_cycles_presets_deterministically() {
        let mut registry = Registry::default();

        // First profile (after default) gets index 1
        assert_eq!(next_accent(&registry), ACCENT_PRESETS[1]);

        registry.profiles.push(Profile {
            id: "p1".to_string(),
            name: "P1".to_string(),
            accent: ACCENT_PRESETS[1].to_string(),
            created: 1,
            last_used: 1,
        });

        // Second profile gets index 2
        assert_eq!(next_accent(&registry), ACCENT_PRESETS[2]);

        // Fill up to cycle back
        for i in 2..ACCENT_PRESETS.len() + 2 {
            registry.profiles.push(Profile {
                id: format!("p{i}"),
                name: format!("P{i}"),
                accent: ACCENT_PRESETS[i % ACCENT_PRESETS.len()].to_string(),
                created: i as i64,
                last_used: i as i64,
            });
        }

        // Two profiles past the end of the preset cycle.
        assert_eq!(next_accent(&registry), ACCENT_PRESETS[2]);
    }

    #[test]
    fn initials_take_two_words_and_survive_non_ascii() {
        assert_eq!(initials("Work"), "W");
        assert_eq!(initials("work account"), "WA");
        assert_eq!(initials("  spaced   out  name"), "SO");
        assert_eq!(initials("\u{00e9}lodie \u{00fc}ser"), "\u{00c9}\u{00dc}");
        assert_eq!(initials(""), "?");
        assert_eq!(initials("   "), "?");
    }

    #[test]
    fn accent_fallback_and_text_colour_stay_honest() {
        assert_eq!(accent_or_preset("#FF6B6B", 1), "#ff6b6b");
        // A stored colour that does not validate falls back to the
        // preset for the position, wrapping past the last preset.
        assert_eq!(accent_or_preset("red", 2), ACCENT_PRESETS[1]);
        assert_eq!(
            accent_or_preset("", ACCENT_PRESETS.len() + 2),
            ACCENT_PRESETS[1]
        );
        assert_eq!(accent_or_preset("not a colour", 0), ACCENT_PRESETS[0]);
        // Every pastel preset takes dark text; a dark custom colour
        // and an unparseable one take light text.
        for preset in ACCENT_PRESETS {
            assert_eq!(accent_text_color(preset), "#000000", "{preset}");
        }
        assert_eq!(accent_text_color("#12202f"), "#f4eee9");
        assert_eq!(accent_text_color("#000000"), "#f4eee9");
        assert_eq!(accent_text_color("junk"), "#f4eee9");
    }

    #[test]
    fn switcher_label_names_the_active_profile_in_words() {
        let registry = Registry::default();
        let active = active_profile(&registry).expect("default profile");
        assert_eq!(
            switcher_label(active, &registry.active_id, 1),
            "1. Default (active) (Ctrl+Shift+1)"
        );
        assert_eq!(
            switcher_label(active, "someone-else", 2),
            "2. Default (Ctrl+Shift+2)"
        );
        // Past position 9 there is no shortcut to advertise.
        assert_eq!(switcher_label(active, "someone-else", 10), "10. Default");
        let mut dangling = registry.clone();
        dangling.active_id = "ghost".to_string();
        assert!(active_profile(&dangling).is_none());
    }

    #[test]
    fn accent_colours_parse_normalize_and_refuse_garbage() {
        assert_eq!(parse_accent("#4cc2ff"), Some((0x4c, 0xc2, 0xff)));
        assert_eq!(parse_accent(" #FF6B6B "), Some((0xff, 0x6b, 0x6b)));
        assert_eq!(normalize_accent("#FF6B6B").as_deref(), Some("#ff6b6b"));
        for bad in ["red", "#fff", "#12345g", "4cc2ff", "", "#4cc2ff00"] {
            assert_eq!(parse_accent(bad), None, "{bad}");
            assert_eq!(normalize_accent(bad), None, "{bad}");
        }
        let mut registry = Registry::default();
        set_accent(&mut registry, DEFAULT_ID, "#00FF00").expect("set accent");
        assert_eq!(registry.profiles[0].accent, "#00ff00");
        assert!(set_accent(&mut registry, DEFAULT_ID, "green").is_err());
        assert_eq!(registry.profiles[0].accent, "#00ff00");
        assert!(set_accent(&mut registry, "ghost", "#00ff00").is_err());
    }

    #[test]
    fn cycling_wraps_and_positions_are_one_based() {
        let root = temp_root("cycle");
        let mut registry = load_or_migrate(&root);
        assert!(cycle_target(&registry).is_none());
        let seed = Config::default();
        let second = create(&root, &mut registry, "Second", &seed).expect("create second");
        let third = create(&root, &mut registry, "Third", &seed).expect("create third");
        assert_eq!(
            cycle_target(&registry).map(|p| p.id.as_str()),
            Some(second.id.as_str())
        );
        registry.active_id = third.id.clone();
        assert_eq!(
            cycle_target(&registry).map(|p| p.id.as_str()),
            Some(DEFAULT_ID)
        );
        assert_eq!(
            profile_at_position(&registry, 2).map(|p| p.id.as_str()),
            Some(second.id.as_str())
        );
        assert!(profile_at_position(&registry, 0).is_none());
        assert!(profile_at_position(&registry, 4).is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copied_settings_carry_preferences_and_nothing_else() {
        let source = Config {
            oled_black: true,
            window_border: "#123456".to_string(),
            gpu_acceleration: true,
            destroy_enabled: true,
            hidden_threshold_minutes: 45,
            notifications_quiet: true,
            experimental_parallel_windows: true,
            hud_status_endpoint: Some("http://127.0.0.1:9/status".to_string()),
            dismissed_version: Some("9.9.9".to_string()),
            first_hide_notice_shown: true,
            window: crate::config::WindowState {
                width: 640,
                ..crate::config::WindowState::default()
            },
            ..Config::default()
        };
        let copied = copied_settings(&source);
        assert!(copied.oled_black);
        assert_eq!(copied.window_border, "#123456");
        assert!(copied.gpu_acceleration);
        assert!(copied.destroy_enabled);
        assert_eq!(copied.hidden_threshold_minutes, 45);
        assert!(copied.notifications_quiet);
        assert!(copied.experimental_parallel_windows);
        // Nothing private, positional, or bookkeeping travels.
        assert_eq!(copied.hud_status_endpoint, None);
        assert_eq!(copied.dismissed_version, None);
        assert!(!copied.first_hide_notice_shown);
        assert_eq!(copied.window, crate::config::WindowState::default());
        assert!(copied.window_by_profile.is_empty());
    }

    #[test]
    fn creating_a_profile_never_creates_sign_in_directories() {
        let root = temp_root("no-sign-in-copy");
        let mut registry = load_or_migrate(&root);
        let created = create(&root, &mut registry, "Fresh", &Config::default()).expect("create");
        let paths = resolve_paths(&root, &created.id);
        assert!(paths.config_file.exists());
        assert!(!paths.webview_gpu_on.exists());
        assert!(!paths.webview_gpu_off.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn last_active_profile_is_restored_on_load() {
        let root = temp_root("restore-active");
        let mut registry = load_or_migrate(&root);
        let second = create(&root, &mut registry, "Second", &Config::default()).expect("create");
        registry.active_id = second.id.clone();
        save(&root, &registry).expect("save registry");
        let reloaded = load_or_migrate(&root);
        assert_eq!(reloaded.active_id, second.id);
        assert_eq!(
            active_profile(&reloaded).map(|p| p.name.as_str()),
            Some("Second")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn slugify_handles_edge_cases() {
        assert_eq!(slugify("Hello World"), "hello-world");
        assert_eq!(slugify("Work Profile"), "work-profile");
        assert_eq!(slugify("  leading/trailing  "), "leading-trailing");
        assert_eq!(slugify("multiple---hyphens"), "multiple-hyphens");
        assert_eq!(slugify("dots..."), "dots");
        assert_eq!(slugify("CON"), "con"); // Will be rejected by allocate_id
        assert_eq!(slugify(""), "profile"); // Empty becomes fallback
        assert_eq!(slugify(&"a".repeat(60)), "a".repeat(48)); // Truncates to 48
        assert_eq!(slugify("UPPERCASE"), "uppercase");
        assert_eq!(slugify("Special@#$Chars"), "special-chars");
    }

    #[test]
    fn rename_changes_name_only() {
        let root = temp_root("rename-only");
        let mut registry = load_or_migrate(&root);
        let seed_config = Config::default();

        let profile = create(&root, &mut registry, "Original", &seed_config).expect("create");
        let original_id = profile.id.clone();

        rename(&mut registry, &original_id, "Renamed").expect("rename");
        save(&root, &registry).expect("save");

        let reloaded = load_or_migrate(&root);
        let renamed = reloaded
            .profiles
            .iter()
            .find(|p| p.id == original_id)
            .unwrap();
        assert_eq!(renamed.name, "Renamed");
        assert_eq!(renamed.id, original_id);
        assert_eq!(renamed.accent, profile.accent); // unchanged
        assert_eq!(renamed.created, profile.created); // unchanged

        let _ = fs::remove_dir_all(&root);
    }

    fn reorder_registry() -> Registry {
        let profile = |id: &str| Profile {
            id: id.to_string(),
            name: id.to_string(),
            ..Profile::default()
        };
        Registry {
            version: 1,
            active_id: "work".to_string(),
            profiles: vec![profile("default"), profile("work"), profile("side")],
        }
    }

    fn registry_ids(registry: &Registry) -> Vec<&str> {
        registry
            .profiles
            .iter()
            .map(|profile| profile.id.as_str())
            .collect()
    }

    #[test]
    fn reorder_moves_profiles_and_keeps_the_active_id() {
        let mut registry = reorder_registry();
        reorder(&mut registry, "side", 0).expect("move up");
        assert_eq!(registry_ids(&registry), ["side", "default", "work"]);
        reorder(&mut registry, "side", 2).expect("move down");
        assert_eq!(registry_ids(&registry), ["default", "work", "side"]);
        // Moving to the current position changes nothing.
        reorder(&mut registry, "work", 1).expect("no-op move");
        assert_eq!(registry_ids(&registry), ["default", "work", "side"]);
        assert_eq!(registry.active_id, "work");
        // The position lookups every surface shares follow the
        // new order, Ctrl+Shift+digit included.
        assert_eq!(
            profile_at_position(&registry, 2).map(|p| p.id.as_str()),
            Some("work")
        );
    }

    #[test]
    fn reorder_clamps_the_index_to_the_registry() {
        let mut registry = reorder_registry();
        reorder(&mut registry, "default", 99).expect("clamp to the end");
        assert_eq!(registry_ids(&registry), ["work", "side", "default"]);
        reorder(&mut registry, "default", 0).expect("back to the front");
        assert_eq!(registry_ids(&registry), ["default", "work", "side"]);
    }

    #[test]
    fn reorder_refuses_an_unknown_id_and_handles_one_profile() {
        let mut registry = reorder_registry();
        assert_eq!(
            reorder(&mut registry, "gone", 0),
            Err(ProfileError::NotFound("gone".to_string()))
        );
        assert_eq!(registry_ids(&registry), ["default", "work", "side"]);
        let mut single = Registry::default();
        reorder(&mut single, DEFAULT_ID, 5).expect("single profile clamps");
        assert_eq!(registry_ids(&single), [DEFAULT_ID]);
        assert_eq!(single.active_id, DEFAULT_ID);
    }

    #[test]
    fn reorder_persists_through_save_and_load() {
        let root = temp_root("reorder-persist");
        let mut registry = reorder_registry();
        reorder(&mut registry, "side", 0).expect("reorder");
        save(&root, &registry).expect("save registry");
        let loaded = load_or_migrate(&root);
        assert_eq!(registry_ids(&loaded), ["side", "default", "work"]);
        assert_eq!(loaded.active_id, "work");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn profile_paths_are_disjoint_between_profiles() {
        // The isolation contract (#99): a profile session lives in its own
        // config file and its own two WebView2 directories. No path of one
        // profile may equal, or sit inside, another profile directory, or a
        // second profile could read or overwrite the first profile session.
        let root = temp_root("paths-disjoint");
        let profiles_dir = root.join("profiles");
        let mut seen: Vec<PathBuf> = Vec::new();
        for id in [DEFAULT_ID, "work", "play"] {
            let paths = resolve_paths(&root, id);
            for path in [
                &paths.config_file,
                &paths.webview_gpu_on,
                &paths.webview_gpu_off,
            ] {
                assert!(
                    !seen.contains(path),
                    "{path:?} is shared with another profile"
                );
                seen.push(path.clone());
            }
            if id == DEFAULT_ID {
                // The default profile keeps the legacy root level paths, so
                // an install from before named profiles keeps its session.
                assert_eq!(paths.config_file, root.join("config.json"));
                assert!(!paths.config_file.starts_with(&profiles_dir));
            } else {
                let own_dir = profiles_dir.join(id);
                for path in [
                    &paths.config_file,
                    &paths.webview_gpu_on,
                    &paths.webview_gpu_off,
                ] {
                    assert!(
                        path.starts_with(&own_dir),
                        "{path:?} escapes the {id} profile directory"
                    );
                }
            }
        }
        // And no non-default profile directory contains another one.
        for (a, b) in [("work", "play"), ("play", "work")] {
            assert!(
                !profiles_dir.join(a).starts_with(profiles_dir.join(b)),
                "{a} sits inside {b}"
            );
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn profile_paths_keep_the_gpu_variants_apart_within_a_profile() {
        // GPU on and GPU off are separate WebView2 profiles by design (the
        // GPU off one needs its own sign-in), so their directories must
        // differ while staying inside the same profile directory.
        let root = temp_root("paths-gpu-variants");
        for id in [DEFAULT_ID, "work"] {
            let paths = resolve_paths(&root, id);
            assert_ne!(paths.webview_gpu_on, paths.webview_gpu_off);
            assert_eq!(
                paths.webview_gpu_on.parent(),
                paths.webview_gpu_off.parent(),
                "both variants live in the same profile directory"
            );
            assert_eq!(paths.config_file.parent(), paths.webview_gpu_on.parent());
        }
        let _ = fs::remove_dir_all(&root);
    }
}
