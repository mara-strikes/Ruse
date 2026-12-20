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
//! and rebuild focus flag. Since gate 4 each slot also carries a
//! most-recently-used sequence, so a summon brings forward the
//! live window the user used last and falls back to the primary
//! window when no live window has been used, and the tray can
//! register a secondary slot behind the experimental parallel
//! windows switch. Only the primary slot is created at startup;
//! a secondary slot exists only after the tray entry opens one.

use std::time::Instant;

use crate::config::{Config, WindowState};
use crate::profiles::ProfilePaths;
use crate::state::{Phase, RebuildTarget, WINDOW_LABEL};

/// How many completed muse.ai urls a slot keeps for a crash rebuild.
/// The last entry is the rebuild target.
pub const MAX_RECORDED_URLS: usize = 20;

/// The window label for the one disposable temporary chat window.
pub const TEMPORARY_LABEL: &str = "temporary-chat";

/// The slot id the temporary chat registers under. It is not a
/// profile slug, so it can never collide with a user-created profile.
pub const TEMPORARY_PROFILE_ID: &str = "__temporary__";

/// Suffix the temporary chat window appends to its title so the
/// taskbar and Alt+Tab clearly mark it as temporary. ASCII only: the
/// project bans em dashes.
pub const TEMPORARY_TITLE_SUFFIX: &str = " - Temporary chat";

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
    /// Most-recently-used order for the summon rule (issue #7,
    /// gate 4). Zero means this window has never been focused or
    /// summoned in this run; higher is more recent. The sequence
    /// is handed out by the registry, so two slots never share a
    /// value once both have been used.
    pub last_used_seq: u64,
    /// Whether this slot is the disposable temporary chat window
    /// (issue #77). A temporary chat never persists to a saved
    /// profile and is discarded on close.
    pub temporary: bool,
    /// Whether the temporary chat has unsaved input, so closing it
    /// asks for confirmation before discarding.
    pub has_unsaved_input: bool,
}

impl WindowSlot {
    pub fn new(
        profile_id: String,
        label: String,
        paths: ProfilePaths,
        config: Config,
        phase: Phase,
        temporary: bool,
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
            last_used_seq: 0,
            temporary,
            has_unsaved_input: false,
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
    /// Next most-recently-used sequence to hand out. Starts after
    /// the primary slot's opening value.
    next_use_seq: u64,
}

impl WindowRegistry {
    pub fn new(mut primary: WindowSlot) -> Self {
        let primary_profile_id = primary.profile_id.clone();
        // The primary window is the opening most-recently-used
        // window, so a summon before any focus event still means
        // the window the user started with.
        primary.last_used_seq = 1;
        Self {
            slots: vec![primary],
            primary_profile_id,
            next_use_seq: 2,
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

    /// Whether any registered slot already uses `label`.
    pub fn has_label(&self, label: &str) -> bool {
        self.slots.iter().any(|slot| slot.label == label)
    }

    /// The disposable temporary chat slot (issue #77), if one is
    /// registered, whether live or destroyed.
    pub fn temporary(&self) -> Option<&WindowSlot> {
        self.slots.iter().find(|slot| slot.temporary)
    }

    pub fn temporary_mut(&mut self) -> Option<&mut WindowSlot> {
        self.slots.iter_mut().find(|slot| slot.temporary)
    }

    /// The label of the temporary chat slot, if one is registered.
    pub fn temporary_label(&self) -> Option<String> {
        self.temporary().map(|slot| slot.label.clone())
    }

    /// Registers a secondary window slot. Refuses a profile that
    /// already has a slot and a label that is already taken, so two
    /// windows can never share a data directory or an address.
    /// The tray new-window entry is the production caller (issue
    /// #7, gate 4), behind the memory guard and the experimental
    /// parallel windows switch.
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
    /// `ram.rs` prices a new window against this count, and the
    /// tray tooltip reports it beside the process-tree total.
    pub fn live_count(&self) -> usize {
        self.slots.iter().filter(|slot| slot.is_live()).count()
    }

    /// Records that the window addressed by `label` was focused or
    /// summoned, making it the most recently used window. An
    /// unregistered label changes nothing.
    pub fn note_used(&mut self, label: &str) {
        let seq = self.next_use_seq;
        self.next_use_seq = self.next_use_seq.saturating_add(1);
        if let Some(slot) = self.get_by_label_mut(label) {
            slot.last_used_seq = seq;
        }
    }

    /// The label a summon brings forward (issue #7, gate 4): the
    /// most recently used live window. A destroyed window is
    /// skipped even when it was used last, so the summon lands on
    /// the next live window instead of rebuilding a window the
    /// user left destroyed while another is still up. When no
    /// window is live the primary label is the fallback, so a
    /// summon from the tray or a second launch recreates the
    /// primary window exactly as the single-window shell did.
    pub fn summon_target_label(&self) -> String {
        self.slots
            .iter()
            .filter(|slot| slot.is_live())
            .max_by_key(|slot| slot.last_used_seq)
            .map(|slot| slot.label.clone())
            .unwrap_or_else(|| self.primary().label.clone())
    }

    /// Removes a destroyed secondary slot, for profile deletion.
    /// A live slot and the primary slot are never removed: a live
    /// window owns its data directory, and the primary slot is
    /// registered for the whole run. Returns whether a slot went.
    pub fn remove_destroyed(&mut self, profile_id: &str) -> bool {
        if profile_id == self.primary_profile_id {
            return false;
        }
        let Some(index) = self
            .slots
            .iter()
            .position(|slot| slot.profile_id == profile_id && slot.phase == Phase::Destroyed)
        else {
            return false;
        };
        self.slots.remove(index);
        true
    }

    /// Removes the temporary chat slot once it is destroyed (issue
    /// #77), so the next temporary chat gets a fresh slot and data
    /// directory. A live temporary window is never removed. A
    /// converted temporary chat that was closed also lands here, by
    /// its temporary profile id prefix, so its dead slot is dropped
    /// too.
    pub fn remove_destroyed_temporary(&mut self) -> bool {
        let Some(index) = self.slots.iter().position(|slot| {
            slot.phase == Phase::Destroyed
                && (slot.temporary || slot.profile_id.starts_with(TEMPORARY_PROFILE_ID))
        }) else {
            return false;
        };
        self.slots.remove(index);
        true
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
            false,
        )
    }

    #[test]
    fn a_slot_is_not_temporary_by_default() {
        let slot = slot("default", true);
        assert!(!slot.temporary);
        assert!(!slot.has_unsaved_input);
    }

    #[test]
    fn a_primary_window_keeps_the_main_label_for_any_profile() {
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
    fn a_summon_brings_forward_the_most_recently_used_live_window() {
        let mut registry = WindowRegistry::new(slot("default", true));
        registry.register(slot("work", false)).expect("registers");
        // Nothing focused yet: the primary window is the opening
        // most recently used window.
        assert_eq!(registry.summon_target_label(), "main");
        registry.note_used("profile-work");
        assert_eq!(registry.summon_target_label(), "profile-work");
        registry.note_used("main");
        assert_eq!(registry.summon_target_label(), "main");
        // An unregistered label changes nothing.
        registry.note_used("shell-chrome-left");
        assert_eq!(registry.summon_target_label(), "main");
    }

    #[test]
    fn a_destroyed_most_recent_window_falls_back_to_the_next_live_one() {
        let mut registry = WindowRegistry::new(slot("default", true));
        registry.register(slot("work", false)).expect("registers");
        registry.note_used("profile-work");
        registry.get_mut("work").expect("work slot").phase = Phase::Destroyed;
        assert_eq!(
            registry.summon_target_label(),
            "main",
            "a destroyed window must not be rebuilt while another is live"
        );
        // With nothing live, the primary window is recreated.
        registry.get_mut("default").expect("primary slot").phase = Phase::Destroyed;
        assert_eq!(registry.summon_target_label(), "main");
        assert_eq!(registry.live_count(), 0);
    }

    #[test]
    fn only_a_destroyed_secondary_slot_can_be_removed() {
        let mut registry = WindowRegistry::new(slot("default", true));
        registry.register(slot("work", false)).expect("registers");
        assert!(!registry.remove_destroyed("work"), "a live slot stays");
        assert!(!registry.remove_destroyed("default"), "the primary stays");
        registry.get_mut("work").expect("work slot").phase = Phase::Destroyed;
        assert!(registry.remove_destroyed("work"));
        assert!(registry.get("work").is_none());
        assert!(!registry.remove_destroyed("work"), "already gone");
    }

    #[test]
    fn the_capability_file_covers_secondary_windows_and_grants_nothing() {
        // The Tauri capability schema takes glob patterns in the
        // windows list (for example `admin-*`), so `profile-*`
        // matches every secondary label `label_for_profile` can
        // produce. The permission set stays empty: a secondary
        // window gets exactly the Tauri API access the primary
        // window has, which is none (issue #7, gate 2b). The
        // native-replay window (issue #40) is listed explicitly
        // under the same empty permission set, so the local
        // replay page gets no Tauri API access either.
        let text = include_str!("../capabilities/default.json");
        let value: serde_json::Value =
            serde_json::from_str(text).expect("the capability file is valid JSON");
        assert_eq!(
            value["windows"],
            serde_json::json!(["main", "profile-*", "native-replay"]),
            "every window shares one capability that grants nothing"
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
