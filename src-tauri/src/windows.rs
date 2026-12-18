//! Per-window state, keyed by profile (issue #7, staged).
//!
//! Live multi-account windows need every piece of window state to belong
//! to one window, not to the process. This module is that container: a
//! registry of window slots, one per profile, each carrying its own
//! phase, hidden clock, destroy and rebuild flags, recorded pages and
//! resolved profile paths.
//!
//! Only the primary slot is created today, for the active profile, and
//! it keeps the historical `main` label so every existing lookup keeps
//! working. No second window is built yet. The remaining work before a
//! second window may open is listed in `docs/multi-window.md`. Each
//! slot owns its profile's config (gate 1 of `docs/multi-window.md`),
//! loaded from and saved to that profile's own config file, so a
//! second window can never write its settings into the primary
//! profile's file. Since gate 2a the state accessors and the
//! windowing actions are label-keyed and mini mode geometry lives in
//! the slot; since gate 2b the per-window handlers (zoom, downloads,
//! permissions, webview hooks, profile keys, shell chrome host
//! routing) act on the window they were invoked for. Since gate 3
//! the lifecycle is per slot too: the threshold watch iterates the
//! live slots, and each slot carries its own download-hold log flag
//! and rebuild focus flag. The tray and the single-instance summon
//! rule remain primary-addressed until gate 4.

use std::time::Instant;

use crate::config::{Config, WindowState};
use crate::profiles::ProfilePaths;
use crate::state::{Phase, RebuildTarget, WINDOW_LABEL};

/// How many completed muse.ai urls a slot keeps for a crash rebuild.
/// The last entry is the rebuild target.
pub const MAX_RECORDED_URLS: usize = 20;

/// The Tauri window label for a profile's window.
///
/// The primary window keeps `main` whichever profile is active, so
/// existing lookups, the tray and the capability file keep matching
/// it.
/// A secondary window gets `profile-<id>`. Profile ids are slugs, but a
/// hand-edited registry can hold anything, so an id outside the slug
/// alphabet is refused instead of being turned into a label that could
/// collide with `main` or with a shell chrome overlay label.
pub fn label_for_profile(profile_id: &str, primary: bool) -> Option<String> {
    if primary {
        return Some(WINDOW_LABEL.to_string());
    }
    let slug = !profile_id.is_empty()
        && profile_id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    slug.then(|| format!("profile-{profile_id}"))
}

/// Everything that used to be a process-wide singleton in `AppCore`,
/// owned by one window instead.
pub struct WindowSlot {
    pub profile_id: String,
    pub label: String,
    /// This profile's config file and WebView2 directories, resolved
    /// once when the slot is created. Window creation consumes these,
    /// so a second window can never be built on the primary profile's
    /// data directory by mistake.
    pub paths: ProfilePaths,
    /// This profile's config, loaded from `paths.config_file` when the
    /// slot is created and saved back to the same file on update. It
    /// lives in the slot, not in `AppCore`, so two live windows can
    /// never share one config or write into each other's file
    /// (issue #7, gate 1).
    pub config: Config,
    pub phase: Phase,
    pub hidden_since: Option<Instant>,
    /// Set right before a deliberate window destroy so the close
    /// handler lets it through.
    pub destroy_allowed: bool,
    /// A summon that arrived while a destroy was in flight. The
    /// destroyed event rebuilds the window once the old one has really
    /// gone (B12, N1).
    pub summon_pending: bool,
    /// Why a window lost while it was alive has to come back, so the
    /// new window lands where the old one was (N2).
    pub rebuild_target: Option<RebuildTarget>,
    /// Set when a window was lost without being closed on purpose, so
    /// the destroyed event knows to build it again (N3).
    pub rebuild_pending: bool,
    /// Completed muse.ai urls for this window, oldest first.
    pub last_urls: Vec<String>,
    /// Mini mode pre-collapse geometry for this window, in memory
    /// only. `Some` means this window is collapsed to the strip.
    /// Per slot since gate 2a of `docs/multi-window.md`: one
    /// window's strip geometry must never be restored onto, or
    /// saved over, another window's normal geometry.
    pub mini_restore: Option<WindowState>,
    /// Trailing-edge geometry save bookkeeping for this window:
    /// the generation of the latest move or resize, and whether a
    /// settle worker is already waiting on it. Per slot for the
    /// same reason as `mini_restore`; a shared generation would
    /// let one window's drag cancel another window's save.
    pub settle_generation: u64,
    pub settle_worker: bool,
    /// Set once this slot's threshold destroy has been held back by
    /// a running download, so that line appears once per hidden
    /// period for this window instead of every fifteen seconds
    /// (N8). Per slot since gate 3 of `docs/multi-window.md`: one
    /// window's held destroy must not silence, or be silenced by,
    /// another window's hold line.
    pub threshold_hold_logged: bool,
    /// Set by a crash rebuild of this window while it was on screen
    /// but not focused, so the rebuilt window comes back without
    /// taking focus (P8). Per slot since gate 3, for the same
    /// reason as `threshold_hold_logged`: a summon of one window
    /// must not clear another window's pending focus choice.
    pub rebuild_without_focus: bool,
}

impl WindowSlot {
    pub fn new(
        profile_id: String,
        label: String,
        paths: ProfilePaths,
        config: Config,
        phase: Phase,
    ) -> Self {
        Self {
            profile_id,
            label,
            paths,
            config,
            phase,
            hidden_since: None,
            destroy_allowed: false,
            summon_pending: false,
            rebuild_target: None,
            rebuild_pending: false,
            last_urls: Vec::new(),
            mini_restore: None,
            settle_generation: 0,
            settle_worker: false,
            threshold_hold_logged: false,
            rebuild_without_focus: false,
        }
    }

    /// A window counts as live while it exists or is being built. A
    /// destroyed slot holds no WebView and costs no memory.
    pub fn is_live(&self) -> bool {
        self.phase != Phase::Destroyed
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisterError {
    /// One window per profile: a second slot for the same profile
    /// would share one WebView2 data directory between two windows.
    DuplicateProfile(String),
    /// Labels address windows, so two slots may never share one.
    DuplicateLabel(String),
}

impl std::fmt::Display for RegisterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RegisterError::DuplicateProfile(id) => {
                write!(f, "a window slot already exists for profile {id}")
            }
            RegisterError::DuplicateLabel(label) => {
                write!(f, "a window slot already uses label {label}")
            }
        }
    }
}

/// The window slots, with the primary profile named. The primary slot
/// is the one the existing single-window code paths operate on.
pub struct WindowRegistry {
    slots: Vec<WindowSlot>,
    primary_profile_id: String,
}

impl WindowRegistry {
    pub fn new(primary: WindowSlot) -> Self {
        let primary_profile_id = primary.profile_id.clone();
        Self {
            slots: vec![primary],
            primary_profile_id,
        }
    }

    pub fn primary_profile_id(&self) -> &str {
        &self.primary_profile_id
    }

    pub fn primary(&self) -> &WindowSlot {
        self.get(&self.primary_profile_id)
            .expect("the primary slot is registered at construction and never removed")
    }

    pub fn get(&self, profile_id: &str) -> Option<&WindowSlot> {
        self.slots.iter().find(|slot| slot.profile_id == profile_id)
    }

    pub fn get_mut(&mut self, profile_id: &str) -> Option<&mut WindowSlot> {
        self.slots
            .iter_mut()
            .find(|slot| slot.profile_id == profile_id)
    }

    /// The slot addressed by a window label, if one is registered.
    /// Window events arrive by label, including events for shell
    /// chrome overlays, which have no slot and are not handled as
    /// profile windows.
    pub fn get_by_label(&self, label: &str) -> Option<&WindowSlot> {
        self.slots.iter().find(|slot| slot.label == label)
    }

    pub fn get_by_label_mut(&mut self, label: &str) -> Option<&mut WindowSlot> {
        self.slots.iter_mut().find(|slot| slot.label == label)
    }

    /// Registers a secondary window slot. Refuses a profile that
    /// already has a slot and a label that is already taken, so two
    /// windows can never share a data directory or an address.
    ///
    /// Staged for issue #7: the first production caller is the tray
    /// new-window entry, which lands with per-window tray and hotkey
    /// routing. Until then this is exercised by tests only.
    #[allow(dead_code)]
    pub fn register(&mut self, slot: WindowSlot) -> Result<(), RegisterError> {
        if self.get(&slot.profile_id).is_some() {
            return Err(RegisterError::DuplicateProfile(slot.profile_id));
        }
        if self.slots.iter().any(|held| held.label == slot.label) {
            return Err(RegisterError::DuplicateLabel(slot.label));
        }
        self.slots.push(slot);
        Ok(())
    }

    /// Every registered slot, primary first. The threshold watch
    /// iterates this (gate 3) so each live window is checked
    /// against its own config and hidden clock; callers filter by
    /// `WindowSlot::is_live` where a destroyed slot must be skipped.
    pub fn slots(&self) -> impl Iterator<Item = &WindowSlot> {
        self.slots.iter()
    }

    /// How many windows currently hold a WebView. The memory guard in
    /// `ram.rs` prices a new window against this count.
    pub fn live_count(&self) -> usize {
        self.slots.iter().filter(|slot| slot.is_live()).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn paths(id: &str) -> ProfilePaths {
        ProfilePaths {
            config_file: PathBuf::from(format!("/data/profiles/{id}/config.json")),
            webview_gpu_on: PathBuf::from(format!("/data/profiles/{id}/webview2")),
            webview_gpu_off: PathBuf::from(format!("/data/profiles/{id}/webview2-gpu-off")),
        }
    }

    fn slot(id: &str, primary: bool) -> WindowSlot {
        let label = label_for_profile(id, primary).expect("test ids are slugs");
        WindowSlot::new(
            id.to_string(),
            label,
            paths(id),
            Config::default(),
            Phase::Visible,
        )
    }

    #[test]
    fn the_primary_window_keeps_the_main_label_for_any_profile() {
        assert_eq!(label_for_profile("default", true).as_deref(), Some("main"));
        assert_eq!(label_for_profile("work", true).as_deref(), Some("main"));
    }

    #[test]
    fn a_secondary_window_is_labelled_by_profile() {
        assert_eq!(
            label_for_profile("work", false).as_deref(),
            Some("profile-work")
        );
        assert_eq!(
            label_for_profile("work-2", false).as_deref(),
            Some("profile-work-2")
        );
    }

    #[test]
    fn a_non_slug_profile_id_gets_no_secondary_label() {
        for id in ["", "Work", "work profile", "../work", "main", "work:1"] {
            if id == "main" {
                // A slug, but its label is still namespaced, so it can
                // never collide with the primary window.
                assert_eq!(
                    label_for_profile(id, false).as_deref(),
                    Some("profile-main")
                );
            } else {
                assert_eq!(label_for_profile(id, false), None, "{id:?} must be refused");
            }
        }
    }

    #[test]
    fn a_second_slot_for_one_profile_is_refused() {
        let mut registry = WindowRegistry::new(slot("default", true));
        let again = slot("default", false);
        assert_eq!(
            registry.register(again),
            Err(RegisterError::DuplicateProfile("default".to_string()))
        );
        assert_eq!(registry.live_count(), 1);
    }

    #[test]
    fn a_second_slot_with_a_taken_label_is_refused() {
        let mut registry = WindowRegistry::new(slot("default", true));
        let mut squatter = slot("work", false);
        squatter.label = WINDOW_LABEL.to_string();
        assert_eq!(
            registry.register(squatter),
            Err(RegisterError::DuplicateLabel("main".to_string()))
        );
    }

    #[test]
    fn slots_keep_their_own_paths_and_phase() {
        let mut registry = WindowRegistry::new(slot("default", true));
        registry.register(slot("work", false)).expect("registers");
        registry.get_mut("work").expect("work slot").phase = Phase::Destroyed;
        assert_eq!(registry.primary().phase, Phase::Visible);
        assert_eq!(
            registry
                .get("work")
                .expect("work slot")
                .paths
                .webview_gpu_on,
            PathBuf::from("/data/profiles/work/webview2")
        );
        // The destroyed slot holds no WebView, so the memory guard
        // only prices the primary window.
        assert_eq!(registry.live_count(), 1);
    }

    #[test]
    fn the_capability_file_covers_secondary_windows_and_grants_nothing() {
        // The Tauri capability schema takes glob patterns in the
        // windows list (for example `admin-*`), so `profile-*`
        // matches every secondary label `label_for_profile` can
        // produce. The permission set stays empty: a secondary
        // window gets exactly the Tauri API access the primary
        // window has, which is none (issue #7, gate 2b).
        let text = include_str!("../capabilities/default.json");
        let value: serde_json::Value =
            serde_json::from_str(text).expect("the capability file is valid JSON");
        assert_eq!(
            value["windows"],
            serde_json::json!(["main", "profile-*"]),
            "primary and secondary windows share one capability"
        );
        assert_eq!(
            value["permissions"],
            serde_json::json!([]),
            "the capability grants nothing"
        );
        let secondary = label_for_profile("work", false).expect("slug id");
        assert!(
            secondary.starts_with("profile-"),
            "secondary labels fall under the profile-* pattern"
        );
    }
}
