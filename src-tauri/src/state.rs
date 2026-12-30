use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::Url;

use crate::config::Config;
use crate::profiles::{ProfilePaths, Registry};
use crate::windows::{WindowRegistry, WindowSlot, MAX_RECORDED_URLS};

pub const WINDOW_LABEL: &str = "main";
pub const START_URL: &str = "https://muse.ai";

/// A page a crash or destroy rebuild may go back to: https on a muse.ai host
/// only. Checked when a url is recorded and again before the rebuild opens it
/// (P9, 1.1.5).
pub fn is_restorable_muse_url(url: &Url) -> bool {
    url.scheme() == "https" && crate::navigation::is_muse_host(url.host_str().unwrap_or_default())
}

/// Passed by the autostart entry so a launch from the registry is known to be
/// an automatic one.
pub const AUTOSTART_ARG: &str = "--autostart";

/// Where the shell is in its life cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Visible,
    /// Minimized to the taskbar: the webview is suspended but the window still
    /// exists and is not hidden, so no destroy clock runs (B8).
    Minimized,
    HiddenSuspended,
    /// The destroy has been asked for but the window may still exist. Kept
    /// separate from `Destroyed` so a summon in between can never race a
    /// half dead window.
    Destroying,
    Destroyed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Summon,
    Hide,
    Threshold,
    Minimize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Show,
    Focus,
    Resume,
    Suspend,
    HideWindow,
    Destroy,
    Recreate,
}

/// Where a window that has to be rebuilt lands. A rebuild is not a summon: a
/// window the user left hidden or minimized comes back the way it was, instead
/// of appearing on top of whatever they are doing (N2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebuildTarget {
    Visible,
    Minimized,
    Hidden,
}

/// The state a rebuilt window comes back in, read from the phase it was in
/// before it was lost. A window lost while already destroyed never showed at
/// all (an automatic start into the tray), so it comes back hidden, and a window
/// lost while a destroy was in flight was hidden when that destroy started.
pub fn rebuild_target(previous: Phase) -> RebuildTarget {
    match previous {
        Phase::Visible => RebuildTarget::Visible,
        Phase::Minimized => RebuildTarget::Minimized,
        Phase::HiddenSuspended | Phase::Destroying | Phase::Destroyed => RebuildTarget::Hidden,
    }
}

/// The whole weight design is this function. It is pure so it can be tested
/// without a WebView, and it owns the phase of the state machine. The exceptions
/// are named: `windowing.rs` sets the phase directly where only the live window
/// can say what happened, namely a window built, a close that landed, a failed
/// close that is retried, and a window lost to a WebView2 process failure.
pub fn decide(phase: Phase, event: Event, destroy_enabled: bool) -> (Phase, Vec<Action>) {
    use Action::*;
    use Event::*;
    use Phase::*;

    match (phase, event) {
        (Visible, Summon) => (Visible, vec![Show, Focus]),
        // The window has to be hidden before TrySuspend is requested: WebView2
        // refuses to suspend a visible controller.
        (Visible, Hide) => (HiddenSuspended, vec![HideWindow, Suspend]),
        (Visible, Threshold) => (Visible, Vec::new()),
        // Minimize is not hide: the window stays where the user left it, the
        // taskbar button stays, and no destroy clock starts (B8).
        (Visible, Minimize) => (Minimized, vec![Suspend]),
        (Minimized, Minimize) => (Minimized, Vec::new()),
        (Minimized, Summon) => (Visible, vec![Resume, Show, Focus]),
        (Minimized, Hide) => (HiddenSuspended, vec![HideWindow, Suspend]),
        (Minimized, Threshold) => (Minimized, Vec::new()),
        (HiddenSuspended, Minimize) => (HiddenSuspended, Vec::new()),
        (HiddenSuspended, Summon) => (Visible, vec![Resume, Show, Focus]),
        (HiddenSuspended, Hide) => (HiddenSuspended, Vec::new()),
        (HiddenSuspended, Threshold) => {
            if destroy_enabled {
                (Destroying, vec![Destroy])
            } else {
                (HiddenSuspended, Vec::new())
            }
        }
        // A summon while the destroy is in flight must not be lost. Recreate
        // shows the existing window if it is still alive and builds a new one
        // only when the destroy really completed.
        (Destroying, Summon) => (Visible, vec![Recreate]),
        (Destroying, Hide) => (Destroying, Vec::new()),
        (Destroying, Threshold) => (Destroying, Vec::new()),
        (Destroying, Minimize) => (Destroying, Vec::new()),
        (Destroyed, Summon) => (Visible, vec![Recreate]),
        (Destroyed, Hide) => (Destroyed, Vec::new()),
        (Destroyed, Threshold) => (Destroyed, Vec::new()),
        (Destroyed, Minimize) => (Destroyed, Vec::new()),
    }
}

/// Shared check for the watch and the final locked threshold decision.
pub fn hidden_threshold_elapsed(since: Option<Instant>, minutes: u32, now: Instant) -> bool {
    since.is_some_and(|since| {
        now.saturating_duration_since(since) >= Duration::from_secs(u64::from(minutes) * 60)
    })
}

pub struct Paths {
    /// The app local data directory. The default profile lives directly in
    /// it; other profiles live under `root/profiles/<id>/`.
    pub root: PathBuf,
    pub registry_file: PathBuf,
}

/// One live slot as the threshold watch sees it (issue #7, gate 3):
/// the label to act on, and that slot's own phase, destroy choice,
/// hidden threshold and hidden clock, copied under one windows lock
/// so the watch can check downloads and dispatch without holding
/// the lock. Dispatch re-reads the phase and destroy choice under
/// the lock, so a summon that lands between the snapshot and the
/// dispatch still wins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThresholdSlot {
    pub label: String,
    pub phase: Phase,
    pub destroy_enabled: bool,
    pub hidden_threshold_minutes: u32,
    pub hidden_since: Option<Instant>,
}

/// Process-wide state. Per-window state (phase, hidden clock, destroy
/// and rebuild flags, recorded pages, profile paths, the profile's
/// config since gate 1 of `docs/multi-window.md`, mini mode
/// geometry since gate 2a, and the threshold hold and rebuild focus
/// flags since gate 3) lives in the window
/// registry, keyed by profile; see `windows.rs`.
///
/// Lock order, where locks nest: registry, then windows, then
/// last_ram_mib. No path takes them in the opposite order. The config
/// used to have its own lock ahead of the windows lock; it now lives
/// inside the window slot, so the windows lock is the config lock.
/// That means `update_config_for` holds the windows lock across the
/// config file write, exactly as the old config lock was held across
/// it, so two updates can never save out of order. The cost is that
/// phase and clock accessors wait for one small JSON write, the same
/// wait config readers already had.
pub struct AppCore {
    pub paths: Paths,
    pub downloads_dir: PathBuf,
    pub registry: Mutex<Registry>,
    pub windows: Mutex<WindowRegistry>,
    /// Latest process-tree private working set from the memory
    /// watchdog, in MiB. `None` until the first successful read.
    pub last_ram_mib: Mutex<Option<u64>>,
}

impl AppCore {
    pub fn new(
        paths: Paths,
        downloads_dir: PathBuf,
        registry: Registry,
        primary: WindowSlot,
    ) -> Self {
        Self {
            paths,
            downloads_dir,
            registry: Mutex::new(registry),
            windows: Mutex::new(WindowRegistry::new(primary)),
            last_ram_mib: Mutex::new(None),
        }
    }
}

impl AppCore {
    /// The primary profile's id. The primary slot is registered at
    /// construction and never removed, so this always resolves.
    pub fn primary_profile_id(&self) -> String {
        self.windows
            .lock()
            .expect("windows lock")
            .primary_profile_id()
            .to_string()
    }

    /// A copy of one profile's config, or `None` when that profile has
    /// no window slot. The copy is the slot's own config, loaded from
    /// that profile's config file; it is never another profile's.
    pub fn config_snapshot_for(&self, profile_id: &str) -> Option<Config> {
        self.windows
            .lock()
            .expect("windows lock")
            .get(profile_id)
            .map(|slot| slot.config.clone())
    }

    /// Reads, changes and writes one profile's config as one step under
    /// one lock, saving to that profile's own config file, so two
    /// changes made at the same moment cannot overwrite each other and
    /// an update for one profile can never land in another profile's
    /// file. `None` when the profile has no window slot; the change is
    /// not run in that case.
    pub fn update_config_for<T>(
        &self,
        profile_id: &str,
        change: impl FnOnce(&mut Config) -> T,
    ) -> Option<(T, std::io::Result<()>)> {
        let mut windows = self.windows.lock().expect("windows lock");
        let slot = windows.get_mut(profile_id)?;
        let result = change(&mut slot.config);
        slot.config.sanitize();
        let saved = crate::config::save(&slot.paths.config_file, &slot.config);
        Some((result, saved))
    }

    /// Persist an edited destroy delay before allowing it to affect the
    /// live slot. A failed write leaves the old timer intact.
    pub fn set_hidden_threshold_for(
        &self,
        profile_id: &str,
        minutes: u32,
    ) -> Option<std::io::Result<()>> {
        let mut windows = self.windows.lock().expect("windows lock");
        let slot = windows.get_mut(profile_id)?;
        if !(crate::config::MIN_THRESHOLD_MINUTES..=crate::config::MAX_THRESHOLD_MINUTES)
            .contains(&minutes)
        {
            return Some(Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid hidden threshold",
            )));
        }
        let mut candidate = slot.config.clone();
        candidate.hidden_threshold_minutes = minutes;
        if let Err(error) = crate::config::save(&slot.paths.config_file, &candidate) {
            return Some(Err(error));
        }
        slot.config = candidate;
        Some(Ok(()))
    }

    /// Persist a validated native border policy before changing the live slot.
    pub fn set_window_border_for(
        &self,
        profile_id: &str,
        setting: &str,
    ) -> Option<std::io::Result<()>> {
        let mut windows = self.windows.lock().expect("windows lock");
        let slot = windows.get_mut(profile_id)?;
        let Some(setting) = crate::config::normalize_window_border(setting) else {
            return Some(Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid window border",
            )));
        };
        let mut candidate = slot.config.clone();
        candidate.window_border = setting;
        if let Err(error) = crate::config::save(&slot.paths.config_file, &candidate) {
            return Some(Err(error));
        }
        slot.config = candidate;
        Some(Ok(()))
    }

    /// The primary profile's config, for the callers that mean the
    /// primary window (tray, global hotkeys, the compact shell
    /// strips, the command palette). Handlers
    /// invoked for a specific window read that window's config
    /// through `config_snapshot_for_label` (gate 2b).
    pub fn config_snapshot(&self) -> Config {
        let primary = self.primary_profile_id();
        self.config_snapshot_for(&primary)
            .expect("the primary slot is registered at construction and never removed")
    }

    /// Reads, changes and writes the primary profile's config as one
    /// step under one lock, so two changes made at the same moment
    /// cannot overwrite each other. Primary-slot wrapper around
    /// `update_config_for`; see `config_snapshot` for why the wrapper
    /// exists.
    pub fn update_config<T>(
        &self,
        change: impl FnOnce(&mut Config) -> T,
    ) -> (T, std::io::Result<()>) {
        let primary = self.primary_profile_id();
        self.update_config_for(&primary, change)
            .expect("the primary slot is registered at construction and never removed")
    }

    pub fn registry_snapshot(&self) -> Registry {
        self.registry.lock().expect("registry lock").clone()
    }

    /// Reads, changes and writes the profile registry as one step under one
    /// lock, mirroring `update_config`.
    pub fn update_registry<T>(
        &self,
        change: impl FnOnce(&mut Registry) -> T,
    ) -> (T, std::io::Result<()>) {
        let mut registry = self.registry.lock().expect("registry lock");
        let result = change(&mut registry);
        let saved = crate::profiles::save_to(&self.paths.registry_file, &registry);
        (result, saved)
    }

    /// The primary window's label. Existing single-window code paths
    /// address the window through this instead of a literal, so the
    /// label has one owner: the slot.
    pub fn primary_label(&self) -> String {
        self.windows
            .lock()
            .expect("windows lock")
            .primary()
            .label
            .clone()
    }

    /// The primary profile's resolved paths: its config file and
    /// WebView2 directories.
    pub fn primary_paths(&self) -> ProfilePaths {
        self.windows
            .lock()
            .expect("windows lock")
            .primary()
            .paths
            .clone()
    }

    /// Whether `label` addresses the primary window. Primary-only
    /// side effects (compact shell overlays, the command palette,
    /// zoom) check this instead of comparing against an allocated
    /// copy of the primary label.
    pub fn is_primary_label(&self, label: &str) -> bool {
        self.windows.lock().expect("windows lock").primary().label == label
    }

    /// The profile id of the slot addressed by `label`, if any.
    /// Window events and handlers arrive by label; config writes
    /// are keyed by profile, and this is the one translation.
    pub fn profile_id_for_label(&self, label: &str) -> Option<String> {
        self.windows
            .lock()
            .expect("windows lock")
            .get_by_label(label)
            .map(|slot| slot.profile_id.clone())
    }

    /// Whether a slot is registered for `label`. Shell chrome
    /// overlay windows have no slot, so their events are not
    /// profile window events.
    pub fn has_slot_for_label(&self, label: &str) -> bool {
        self.windows
            .lock()
            .expect("windows lock")
            .get_by_label(label)
            .is_some()
    }

    /// A copy of the config of the slot addressed by `label`.
    pub fn config_snapshot_for_label(&self, label: &str) -> Option<Config> {
        self.windows
            .lock()
            .expect("windows lock")
            .get_by_label(label)
            .map(|slot| slot.config.clone())
    }

    /// The resolved paths of the slot addressed by `label`.
    pub fn paths_for_label(&self, label: &str) -> Option<ProfilePaths> {
        self.windows
            .lock()
            .expect("windows lock")
            .get_by_label(label)
            .map(|slot| slot.paths.clone())
    }

    // Label-keyed accessors (issue #7, gate 2a). Every handler that
    // was invoked for a specific window acts on that window's slot
    // through these; an unregistered label changes nothing and
    // reports `None` or `false`, so an event for one window can
    // never mutate another window's phase, clock, flags or
    // recorded pages. The un-suffixed names below remain as
    // primary-slot wrappers for the callers that still mean the
    // primary window (tray toggles, the compact shell strips).
    // A summon no longer means the primary window: it resolves
    // the most recently used live window (gate 4).

    pub fn phase_now_for(&self, label: &str) -> Option<Phase> {
        self.windows
            .lock()
            .expect("windows lock")
            .get_by_label(label)
            .map(|slot| slot.phase)
    }

    pub fn phase_now(&self) -> Phase {
        self.phase_now_for(&self.primary_label())
            .expect("the primary slot is registered at construction and never removed")
    }

    pub fn set_phase_for(&self, label: &str, next: Phase) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label_mut(label) else {
            return false;
        };
        slot.phase = next;
        true
    }

    /// The hidden clock of one slot: outer `None` for an
    /// unregistered label, inner `None` for a window that is not
    /// hidden.
    ///
    /// The threshold watch reads every live slot's clock through
    /// `live_threshold_slots` (gate 3), so this single-slot read
    /// is exercised by tests only.
    #[allow(dead_code)]
    pub fn hidden_since_for(&self, label: &str) -> Option<Option<Instant>> {
        self.windows
            .lock()
            .expect("windows lock")
            .get_by_label(label)
            .map(|slot| slot.hidden_since)
    }

    pub fn set_summon_pending_for(&self, label: &str, pending: bool) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label_mut(label) else {
            return false;
        };
        slot.summon_pending = pending;
        true
    }

    pub fn take_summon_pending_for(&self, label: &str) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label_mut(label) else {
            return false;
        };
        let taken = slot.summon_pending;
        slot.summon_pending = false;
        taken
    }

    pub fn set_rebuild_pending_for(&self, label: &str, pending: bool) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label_mut(label) else {
            return false;
        };
        slot.rebuild_pending = pending;
        true
    }

    pub fn take_rebuild_pending_for(&self, label: &str) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label_mut(label) else {
            return false;
        };
        let taken = slot.rebuild_pending;
        slot.rebuild_pending = false;
        taken
    }

    pub fn set_rebuild_target_for(&self, label: &str, target: Option<RebuildTarget>) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label_mut(label) else {
            return false;
        };
        slot.rebuild_target = target;
        true
    }

    pub fn take_rebuild_target_for(&self, label: &str) -> Option<RebuildTarget> {
        self.windows
            .lock()
            .expect("windows lock")
            .get_by_label_mut(label)
            .and_then(|slot| slot.rebuild_target.take())
    }

    /// Every live slot as the threshold watch sees it (issue #7,
    /// gate 3), primary first. A destroyed slot holds no WebView
    /// and has no clock to check, so it is left out; every other
    /// slot carries its own config's destroy choice and threshold
    /// and its own hidden clock, so one window's settings or clock
    /// can never destroy another window.
    pub fn live_threshold_slots(&self) -> Vec<ThresholdSlot> {
        self.windows
            .lock()
            .expect("windows lock")
            .slots()
            .filter(|slot| slot.is_live())
            .map(|slot| ThresholdSlot {
                label: slot.label.clone(),
                phase: slot.phase,
                destroy_enabled: slot.config.destroy_enabled,
                hidden_threshold_minutes: slot.config.hidden_threshold_minutes,
                hidden_since: slot.hidden_since,
            })
            .collect()
    }

    /// Raises one slot's threshold-hold log flag and returns what
    /// it was, so the hold line is written once per hidden period
    /// for that window (N8). `None` for an unregistered label, so
    /// a stale label writes no line and touches no other slot.
    pub fn swap_threshold_hold_logged_for(&self, label: &str) -> Option<bool> {
        let mut windows = self.windows.lock().expect("windows lock");
        let slot = windows.get_by_label_mut(label)?;
        Some(std::mem::replace(&mut slot.threshold_hold_logged, true))
    }

    /// Clears one slot's threshold-hold log flag: its hidden
    /// period ended, its destroy choice is off, or its window was
    /// destroyed. Only that slot's flag moves.
    pub fn clear_threshold_hold_logged_for(&self, label: &str) {
        if let Some(slot) = self
            .windows
            .lock()
            .expect("windows lock")
            .get_by_label_mut(label)
        {
            slot.threshold_hold_logged = false;
        }
    }

    /// Records whether a crash rebuild of the window addressed by
    /// `label` must come back without taking focus (P8). Only
    /// that slot's flag moves.
    pub fn set_rebuild_without_focus_for(&self, label: &str, without_focus: bool) {
        if let Some(slot) = self
            .windows
            .lock()
            .expect("windows lock")
            .get_by_label_mut(label)
        {
            slot.rebuild_without_focus = without_focus;
        }
    }

    /// Takes one slot's rebuild focus flag, clearing it. A summon
    /// or a visible rebuild of one window never consumes another
    /// window's pending focus choice.
    pub fn take_rebuild_without_focus_for(&self, label: &str) -> bool {
        self.windows
            .lock()
            .expect("windows lock")
            .get_by_label_mut(label)
            .map(|slot| std::mem::take(&mut slot.rebuild_without_focus))
            .unwrap_or(false)
    }

    /// How many windows currently hold a WebView.
    pub fn live_window_count(&self) -> usize {
        self.windows.lock().expect("windows lock").live_count()
    }

    /// Records a watchdog measurement for the memory guard.
    pub fn set_last_ram_mib(&self, mib: u64) {
        *self.last_ram_mib.lock().expect("ram lock") = Some(mib);
    }

    /// Whether a window for `profile_id` may open under the memory
    /// guard, priced from the latest watchdog measurement against
    /// the user's warning threshold. The tray new-window entry
    /// consults this first, before the experimental parallel
    /// windows switch, so a refusal always carries the figures
    /// (issue #7, gate 4).
    pub fn window_admission(&self, profile_id: &str) -> crate::ram::Admission {
        let threshold_mib = self.config_snapshot().ram_warning_threshold_mib;
        let already_open = {
            let windows = self.windows.lock().expect("windows lock");
            windows
                .get(profile_id)
                .map(|slot| slot.is_live())
                .unwrap_or(false)
        };
        let current_mib = *self.last_ram_mib.lock().expect("ram lock");
        crate::ram::admit_additional_window(already_open, current_mib, threshold_mib)
    }

    /// Records that the window addressed by `label` was focused
    /// or summoned, for the most-recently-used summon rule
    /// (issue #7, gate 4).
    pub fn note_window_used(&self, label: &str) {
        self.windows.lock().expect("windows lock").note_used(label);
    }

    /// The label a summon brings forward: the most recently used
    /// live window, or the primary window when none is live.
    pub fn summon_target_label(&self) -> String {
        self.windows
            .lock()
            .expect("windows lock")
            .summon_target_label()
    }

    /// The label of the slot registered for `profile_id`, if any.
    /// The tray new-window entry uses this to focus or recreate
    /// the window a profile already has instead of registering a
    /// second slot on the same data directory.
    pub fn label_for_profile_id(&self, profile_id: &str) -> Option<String> {
        self.windows
            .lock()
            .expect("windows lock")
            .get(profile_id)
            .map(|slot| slot.label.clone())
    }

    /// The phase of the slot registered for `profile_id`, or
    /// `None` when that profile has no window slot. The tray
    /// profile rows read live, destroyed and not open from this
    /// (issue #7, gate 4): no slot is not open, a destroyed slot
    /// is destroyed, and every other phase holds a WebView.
    pub fn phase_for_profile(&self, profile_id: &str) -> Option<Phase> {
        self.windows
            .lock()
            .expect("windows lock")
            .get(profile_id)
            .map(|slot| slot.phase)
    }

    /// Registers a secondary slot for `profile_id` with that
    /// profile's own paths and config, returning its label. The
    /// slot starts destroyed; the caller builds the window
    /// through `windowing::create_window_for`, which reads the
    /// label, paths and config from the slot, so the new window
    /// can never land on another profile's data directory. A
    /// non-slug profile id gets no label and registers nothing.
    pub fn register_secondary_slot(
        &self,
        profile_id: &str,
        paths: ProfilePaths,
        config: Config,
    ) -> Result<String, String> {
        let label = crate::windows::label_for_profile(profile_id, false)
            .ok_or_else(|| format!("profile id {profile_id} cannot be a window label"))?;
        let slot = WindowSlot::new(
            profile_id.to_string(),
            label.clone(),
            paths,
            config,
            Phase::Destroyed,
            false,
        );
        self.windows
            .lock()
            .expect("windows lock")
            .register(slot)
            .map(|()| label)
            .map_err(|error| error.to_string())
    }

    /// Removes a destroyed secondary slot before its profile is
    /// deleted. A live slot is left registered, and the caller
    /// must refuse the deletion in that case.
    pub fn unregister_destroyed_slot(&self, profile_id: &str) -> bool {
        self.windows
            .lock()
            .expect("windows lock")
            .remove_destroyed(profile_id)
    }

    // Temporary chat accessors (issue #77). The disposable temporary
    // chat has one slot of its own, addressed by its label like every
    // other window-facing accessor.

    /// Whether a live temporary chat is registered.
    pub fn temporary_chat(&self) -> bool {
        let windows = self.windows.lock().expect("windows lock");
        windows
            .temporary()
            .map(|slot| slot.is_live())
            .unwrap_or(false)
    }

    pub fn temporary_chat_for(&self, label: &str) -> bool {
        self.windows
            .lock()
            .expect("windows lock")
            .get_by_label(label)
            .map(|slot| slot.temporary)
            .unwrap_or(false)
    }

    /// Marks the temporary chat slot as temporary or saved. Used
    /// when a temporary chat is converted into a saved chat: the slot
    /// stops being disposable and its discard warning no longer applies.
    pub fn set_temporary_chat(&self, temporary: bool) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.temporary_mut() else {
            return false;
        };
        slot.temporary = temporary;
        true
    }

    /// Records that the addressed temp window has unsaved input, so a
    /// close asks before discarding it.
    pub fn mark_unsaved_input(&self) -> bool {
        self.mark_unsaved_input_for_label(&self.temporary_label_or_default())
    }

    pub fn mark_unsaved_input_for_label(&self, label: &str) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label_mut(label) else {
            return false;
        };
        slot.has_unsaved_input = true;
        true
    }

    /// Clears the unsaved-input flag for the temporary chat, for a
    /// window that was sent or emptied.
    pub fn clear_unsaved_input(&self) -> bool {
        self.clear_unsaved_input_for_label(&self.temporary_label_or_default())
    }

    pub fn clear_unsaved_input_for_label(&self, label: &str) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label_mut(label) else {
            return false;
        };
        slot.has_unsaved_input = false;
        true
    }

    /// Whether the temporary chat has unsaved input that a close
    /// would discard. `false` when no temporary chat exists.
    pub fn has_unsaved_input(&self) -> bool {
        self.windows
            .lock()
            .expect("windows lock")
            .temporary()
            .map(|slot| slot.has_unsaved_input)
            .unwrap_or(false)
    }

    pub fn has_unsaved_input_for(&self, label: &str) -> bool {
        self.windows
            .lock()
            .expect("windows lock")
            .get_by_label(label)
            .map(|slot| slot.has_unsaved_input)
            .unwrap_or(false)
    }

    /// Whether the slot addressed by `label` is a disposable temporary
    /// chat slot, or a temporary chat slot that was converted to a
    /// saved chat. Both keep the temporary profile id prefix so their
    /// destroyed slot and data folder can be cleaned up.
    pub fn is_temporary_profile_label(&self, label: &str) -> bool {
        self.windows
            .lock()
            .expect("windows lock")
            .get_by_label(label)
            .map(|slot| {
                slot.profile_id
                    .starts_with(crate::windows::TEMPORARY_PROFILE_ID)
            })
            .unwrap_or(false)
    }

    /// The temporary chat window's label, if one is registered.
    pub fn temporary_label(&self) -> Option<String> {
        self.windows.lock().expect("windows lock").temporary_label()
    }

    fn temporary_label_or_default(&self) -> String {
        self.temporary_label()
            .unwrap_or_else(|| crate::windows::TEMPORARY_LABEL.to_string())
    }

    /// Registers the temporary chat slot with its own fresh per-profile
    /// data directory (issue #77). Refuses if a temporary chat is
    /// already registered, so Ctrl+Shift+N focuses the existing one
    /// instead of building a second disposable window.
    pub fn register_temporary_slot(
        &self,
        paths: ProfilePaths,
        config: Config,
    ) -> Result<String, String> {
        let mut windows = self.windows.lock().expect("windows lock");
        if windows.temporary().is_some() {
            return Err("a temporary chat is already open".to_string());
        }
        let mut label = crate::windows::TEMPORARY_LABEL.to_string();
        let mut profile_id = crate::windows::TEMPORARY_PROFILE_ID.to_string();
        let mut suffix = 2u32;
        while windows.has_label(&label) || windows.get(&profile_id).is_some() {
            label = format!("{}-{suffix}", crate::windows::TEMPORARY_LABEL);
            profile_id = format!("{}-{suffix}", crate::windows::TEMPORARY_PROFILE_ID);
            suffix += 1;
        }
        let slot = WindowSlot::new(
            profile_id,
            label.clone(),
            paths,
            config,
            Phase::Destroyed,
            true,
        );
        windows
            .register(slot)
            .map(|()| label)
            .map_err(|error| error.to_string())
    }

    /// Removes a destroyed temporary chat slot once its window is gone,
    /// so the next Ctrl+Shift+N builds a fresh one with a fresh data
    /// directory. A live temporary slot is never removed.
    pub fn unregister_destroyed_temporary(&self) -> bool {
        self.windows
            .lock()
            .expect("windows lock")
            .remove_destroyed_temporary()
    }

    /// Puts one slot's hidden clock back to now. A failed destroy
    /// uses this so the next attempt waits another full threshold
    /// instead of firing on the next tick (B11).
    pub fn rearm_hidden_for(&self, label: &str) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label_mut(label) else {
            return false;
        };
        slot.hidden_since = Some(Instant::now());
        true
    }

    /// The last muse.ai URL one window's webview settled on, kept
    /// so a crash rebuild of that window can go back to the chat
    /// the user was reading instead of the home page (N2, 1.1.4).
    /// Every address change on an https muse.ai page is recorded,
    /// in-page chat moves included (P1, P9, 1.1.5). If the shell
    /// never saw one, the list is empty and the rebuild starts at
    /// the home page: WebView2 does not hand its session history
    /// to the host, so there is nothing else to go on, and the
    /// README and TESTING say so plainly.
    pub fn record_muse_url_for(&self, label: &str, url: &Url) {
        if !is_restorable_muse_url(url) {
            return;
        }
        let uri = url.as_str().to_string();
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label_mut(label) else {
            return;
        };
        let urls = &mut slot.last_urls;
        if urls.last().map(|last| last == &uri).unwrap_or(false) {
            return;
        }
        urls.push(uri);
        let keep = urls.len().saturating_sub(MAX_RECORDED_URLS);
        urls.drain(..keep);
    }

    /// The rebuild target of one crashed window: the newest
    /// recorded muse.ai URL for that slot, or `None` when nothing
    /// was recorded and the rebuild must use the home page.
    pub fn last_muse_url_for(&self, label: &str) -> Option<String> {
        self.windows
            .lock()
            .expect("windows lock")
            .get_by_label(label)
            .and_then(|slot| slot.last_urls.last().cloned())
    }

    /// Reads one slot's `destroy_allowed` under the windows lock,
    /// so the read cannot land between the phase moving to
    /// Destroying and the flag being set (B12, M1).
    pub fn destroy_in_flight_for(&self, label: &str) -> bool {
        self.windows
            .lock()
            .expect("windows lock")
            .get_by_label(label)
            .map(|slot| slot.destroy_allowed)
            .unwrap_or(false)
    }

    /// Clears one slot's `destroy_allowed` under the windows lock
    /// and returns what it was. The close handler uses this so a
    /// user close and a destroy starting on another thread agree
    /// about who owns the close (B12).
    pub fn take_destroy_allowed_for(&self, label: &str) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label_mut(label) else {
            return false;
        };
        let taken = slot.destroy_allowed;
        slot.destroy_allowed = false;
        taken
    }

    /// Clears one slot's `destroy_allowed` under the windows lock,
    /// for a destroy that failed to close the window or a summon
    /// that took the live window back (B12).
    pub fn clear_destroy_allowed_for(&self, label: &str) {
        self.set_destroy_allowed_for(label, false);
    }

    pub fn set_destroy_allowed_for(&self, label: &str, allowed: bool) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label_mut(label) else {
            return false;
        };
        slot.destroy_allowed = allowed;
        true
    }

    /// Why Destroy now must not run for one window, or `None` when
    /// it may. That profile's Enable destroy has to be on, and no
    /// destroy may already be closing that window (M1, 1.1.4).
    /// This is the one gate the tray and `windowing::destroy_now`
    /// both use, read from the slot's own config so one profile's
    /// destroy choice never gates another profile's window.
    pub fn destroy_now_refusal_for(&self, label: &str) -> Option<&'static str> {
        let windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label(label) else {
            return Some("no window is registered for that label");
        };
        if !slot.config.destroy_enabled {
            return Some("destroy is disabled");
        }
        if slot.destroy_allowed {
            return Some("a destroy is already closing the window");
        }
        None
    }

    /// Moves one slot's phase to Destroying and raises its
    /// `destroy_allowed` as one step, so a summon that reads the
    /// phase cannot miss the close that follows (B12, M1).
    pub fn begin_destroy_for(&self, label: &str) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label_mut(label) else {
            return false;
        };
        slot.destroy_allowed = true;
        slot.phase = Phase::Destroying;
        true
    }

    /// Whether one window is collapsed to the mini strip. The
    /// pre-collapse geometry lives in the slot (gate 2a), so the
    /// save guard and the expand path read the same window's
    /// state they act on.
    pub fn mini_active_for(&self, label: &str) -> bool {
        self.windows
            .lock()
            .expect("windows lock")
            .get_by_label(label)
            .map(|slot| slot.mini_restore.is_some())
            .unwrap_or(false)
    }

    pub fn set_mini_restore_for(
        &self,
        label: &str,
        restore: Option<crate::config::WindowState>,
    ) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label_mut(label) else {
            return false;
        };
        slot.mini_restore = restore;
        true
    }

    /// Takes one window's pre-collapse geometry for expand,
    /// clearing its mini state. Another window's geometry is
    /// never handed back.
    pub fn take_mini_restore_for(&self, label: &str) -> Option<crate::config::WindowState> {
        self.windows
            .lock()
            .expect("windows lock")
            .get_by_label_mut(label)
            .and_then(|slot| slot.mini_restore.take())
    }

    /// Drops one window's mini state, returning whether it had
    /// any. A destroyed or rebuilt window comes back at normal
    /// geometry, so the lost window's strip state goes with it.
    pub fn clear_mini_restore_for(&self, label: &str) -> bool {
        self.take_mini_restore_for(label).is_some()
    }

    /// Advances one slot's settle generation for a move or resize
    /// burst and returns the new generation, or `None` for an
    /// unregistered label.
    pub fn bump_settle_generation_for(&self, label: &str) -> Option<u64> {
        let mut windows = self.windows.lock().expect("windows lock");
        let slot = windows.get_by_label_mut(label)?;
        slot.settle_generation = slot.settle_generation.wrapping_add(1);
        Some(slot.settle_generation)
    }

    pub fn settle_generation_for(&self, label: &str) -> Option<u64> {
        self.windows
            .lock()
            .expect("windows lock")
            .get_by_label(label)
            .map(|slot| slot.settle_generation)
    }

    /// Claims the settle worker for one slot. `true` when the
    /// caller must spawn it; `false` when a worker is already
    /// waiting or the label is unregistered.
    pub fn claim_settle_worker_for(&self, label: &str) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label_mut(label) else {
            return false;
        };
        !std::mem::replace(&mut slot.settle_worker, true)
    }

    pub fn release_settle_worker_for(&self, label: &str) {
        if let Some(slot) = self
            .windows
            .lock()
            .expect("windows lock")
            .get_by_label_mut(label)
        {
            slot.settle_worker = false;
        }
    }

    /// Runs one event through one slot's state machine and
    /// returns the work to do. The destroy choice comes from that
    /// slot's own config, read under the same lock as the phase
    /// move. An unregistered label does no work.
    pub fn dispatch_for(&self, label: &str, event: Event) -> Vec<Action> {
        self.dispatch_for_at(label, event, Instant::now())
    }

    #[cfg(test)]
    pub(crate) fn dispatch_threshold_at(&self, label: &str, now: Instant) -> Vec<Action> {
        self.dispatch_for_at(label, Event::Threshold, now)
    }

    fn dispatch_for_at(&self, label: &str, event: Event, now: Instant) -> Vec<Action> {
        let mut windows = self.windows.lock().expect("windows lock");
        let Some(slot) = windows.get_by_label_mut(label) else {
            return Vec::new();
        };
        // A user can extend the delay after the watcher took its snapshot.
        if event == Event::Threshold
            && !hidden_threshold_elapsed(
                slot.hidden_since,
                slot.config.hidden_threshold_minutes,
                now,
            )
        {
            return Vec::new();
        }
        let (next, actions) = decide(slot.phase, event, slot.config.destroy_enabled);
        slot.phase = next;
        // Raised before the lock is released, so a summon that runs between this
        // decision and the window actually closing cannot take the window back
        // and then watch it close underneath the user (B12, M1).
        if actions.contains(&Action::Destroy) {
            slot.destroy_allowed = true;
        }

        match event {
            Event::Hide => slot.hidden_since = Some(now),
            Event::Summon => slot.hidden_since = None,
            // Minimized is not hidden, so the clock stays where it is.
            Event::Minimize => {}
            Event::Threshold => {
                if next == Phase::Destroyed || next == Phase::Destroying {
                    slot.hidden_since = None;
                }
            }
        }

        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hiding_a_visible_window_hides_before_it_suspends() {
        let (phase, actions) = decide(Phase::Visible, Event::Hide, false);
        assert_eq!(phase, Phase::HiddenSuspended);
        assert_eq!(actions, vec![Action::HideWindow, Action::Suspend]);
    }

    #[test]
    fn summoning_a_suspended_window_resumes_before_showing() {
        let (phase, actions) = decide(Phase::HiddenSuspended, Event::Summon, false);
        assert_eq!(phase, Phase::Visible);
        assert_eq!(actions, vec![Action::Resume, Action::Show, Action::Focus]);
    }

    #[test]
    fn threshold_destroys_the_webview_when_destroy_is_enabled() {
        let (phase, actions) = decide(Phase::HiddenSuspended, Event::Threshold, true);
        assert_eq!(phase, Phase::Destroying);
        assert_eq!(actions, vec![Action::Destroy]);
    }

    #[test]
    fn threshold_never_destroys_when_destroy_is_disabled() {
        let (phase, actions) = decide(Phase::HiddenSuspended, Event::Threshold, false);
        assert_eq!(phase, Phase::HiddenSuspended);
        assert!(actions.is_empty());
    }

    #[test]
    fn toggling_destroy_off_while_hidden_keeps_the_phase_and_state() {
        // The window is hidden and suspended, then the owner unticks Enable
        // destroy. The next threshold tick must not touch the phase, so the
        // chat, the draft text and the attachment all stay where they were.
        let (phase, actions) = decide(Phase::HiddenSuspended, Event::Threshold, false);
        assert_eq!(phase, Phase::HiddenSuspended);
        assert!(actions.is_empty());
        // Ticking it again resumes the destroy without a fresh Hide.
        let (phase, actions) = decide(phase, Event::Threshold, true);
        assert_eq!(phase, Phase::Destroying);
        assert_eq!(actions, vec![Action::Destroy]);
    }

    #[test]
    fn toggling_destroy_while_destroyed_leaves_the_shell_destroyed() {
        // Unchecked: no automatic destroy can fire from Destroyed either way.
        for enabled in [false, true] {
            let (phase, actions) = decide(Phase::Destroyed, Event::Threshold, enabled);
            assert_eq!(phase, Phase::Destroyed);
            assert!(actions.is_empty());
        }
        // And a summon recreates the window in both modes.
        for enabled in [false, true] {
            let (phase, actions) = decide(Phase::Destroyed, Event::Summon, enabled);
            assert_eq!(phase, Phase::Visible);
            assert_eq!(actions, vec![Action::Recreate]);
        }
    }

    #[test]
    fn summoning_a_destroyed_window_recreates_it() {
        let (phase, actions) = decide(Phase::Destroyed, Event::Summon, false);
        assert_eq!(phase, Phase::Visible);
        assert_eq!(actions, vec![Action::Recreate]);
    }

    #[test]
    fn a_summon_during_the_destroy_is_not_lost() {
        let (phase, actions) = decide(Phase::Destroying, Event::Summon, false);
        assert_eq!(phase, Phase::Visible);
        assert_eq!(actions, vec![Action::Recreate]);
    }

    #[test]
    fn destroying_is_sticky_against_hide_and_threshold() {
        for event in [Event::Hide, Event::Threshold] {
            let (phase, actions) = decide(Phase::Destroying, event, false);
            assert_eq!(phase, Phase::Destroying);
            assert!(actions.is_empty());
        }
    }

    #[test]
    fn threshold_never_fires_while_visible() {
        let (phase, actions) = decide(Phase::Visible, Event::Threshold, false);
        assert_eq!(phase, Phase::Visible);
        assert!(actions.is_empty());
    }

    #[test]
    fn hide_while_already_destroyed_does_nothing() {
        let (phase, actions) = decide(Phase::Destroyed, Event::Hide, false);
        assert_eq!(phase, Phase::Destroyed);
        assert!(actions.is_empty());
    }

    #[test]
    fn minimizing_suspends_the_page_and_keeps_the_taskbar_button() {
        let (phase, actions) = decide(Phase::Visible, Event::Minimize, true);
        assert_eq!(phase, Phase::Minimized);
        assert_eq!(actions, vec![Action::Suspend]);
    }

    #[test]
    fn a_minimized_window_never_triggers_the_threshold() {
        // The clock belongs to hiding, not minimizing, so a window on the
        // taskbar is never destroyed however long it sits there.
        for enabled in [false, true] {
            let (phase, actions) = decide(Phase::Minimized, Event::Threshold, enabled);
            assert_eq!(phase, Phase::Minimized);
            assert!(actions.is_empty());
        }
        let (phase, actions) = decide(Phase::Minimized, Event::Minimize, true);
        assert_eq!(phase, Phase::Minimized);
        assert!(actions.is_empty());
    }

    #[test]
    fn a_minimized_window_resumes_instead_of_reloading() {
        let (phase, actions) = decide(Phase::Minimized, Event::Summon, true);
        assert_eq!(phase, Phase::Visible);
        assert_eq!(actions, vec![Action::Resume, Action::Show, Action::Focus]);
        let (phase, actions) = decide(Phase::Minimized, Event::Hide, true);
        assert_eq!(phase, Phase::HiddenSuspended);
        assert_eq!(actions, vec![Action::HideWindow, Action::Suspend]);
    }

    #[test]
    fn repeated_cycles_always_return_to_the_same_phase() {
        for _ in 0..5 {
            let (phase, _) = decide(Phase::Visible, Event::Hide, false);
            assert_eq!(phase, Phase::HiddenSuspended);
            let (phase, _) = decide(phase, Event::Threshold, true);
            assert_eq!(phase, Phase::Destroying);
            let (phase, _) = decide(phase, Event::Summon, false);
            assert_eq!(phase, Phase::Visible);
        }
    }

    fn core_for_urls() -> AppCore {
        AppCore::new(
            Paths {
                root: PathBuf::new(),
                registry_file: PathBuf::new(),
            },
            PathBuf::new(),
            Registry::default(),
            WindowSlot::new(
                crate::profiles::DEFAULT_ID.to_string(),
                WINDOW_LABEL.to_string(),
                ProfilePaths {
                    config_file: PathBuf::new(),
                    webview_gpu_on: PathBuf::new(),
                    webview_gpu_off: PathBuf::new(),
                },
                Config::default(),
                Phase::Visible,
                false,
            ),
        )
    }

    #[test]
    fn destroy_now_is_refused_while_off_or_while_a_destroy_is_closing() {
        let core = core_for_urls();
        assert_eq!(
            core.destroy_now_refusal_for(WINDOW_LABEL),
            Some("destroy is disabled")
        );
        core.windows
            .lock()
            .expect("windows lock")
            .get_by_label_mut(WINDOW_LABEL)
            .expect("primary slot")
            .config
            .destroy_enabled = true;
        assert_eq!(core.destroy_now_refusal_for(WINDOW_LABEL), None);
        core.begin_destroy_for(WINDOW_LABEL);
        assert_eq!(
            core.destroy_now_refusal_for(WINDOW_LABEL),
            Some("a destroy is already closing the window")
        );
        core.clear_destroy_allowed_for(WINDOW_LABEL);
        assert_eq!(core.destroy_now_refusal_for(WINDOW_LABEL), None);
    }

    #[test]
    fn a_completed_muse_page_becomes_the_rebuild_target() {
        let core = core_for_urls();
        core.record_muse_url_for(
            WINDOW_LABEL,
            &Url::parse("https://muse.ai/v/first-video").unwrap(),
        );
        assert_eq!(
            core.last_muse_url_for(WINDOW_LABEL).as_deref(),
            Some("https://muse.ai/v/first-video")
        );
        core.record_muse_url_for(
            WINDOW_LABEL,
            &Url::parse("https://muse.ai/v/second-video").unwrap(),
        );
        assert_eq!(
            core.last_muse_url_for(WINDOW_LABEL).as_deref(),
            Some("https://muse.ai/v/second-video")
        );
    }

    #[test]
    fn an_off_allowlist_page_is_never_the_rebuild_target() {
        let core = core_for_urls();
        core.record_muse_url_for(
            WINDOW_LABEL,
            &Url::parse("https://example.com/watch").unwrap(),
        );
        assert_eq!(core.last_muse_url_for(WINDOW_LABEL), None);
        core.record_muse_url_for(WINDOW_LABEL, &Url::parse("https://muse.ai/v/kept").unwrap());
        core.record_muse_url_for(
            WINDOW_LABEL,
            &Url::parse("https://accounts.google.com/signin").unwrap(),
        );
        assert_eq!(
            core.last_muse_url_for(WINDOW_LABEL).as_deref(),
            Some("https://muse.ai/v/kept")
        );
    }

    #[test]
    fn a_plain_http_muse_page_is_never_recorded_or_restored() {
        // P9: the rebuild only ever opens an https muse.ai page.
        let core = core_for_urls();
        let plain = Url::parse("http://muse.ai/v/plain").unwrap();
        assert!(!is_restorable_muse_url(&plain));
        core.record_muse_url_for(WINDOW_LABEL, &plain);
        assert_eq!(core.last_muse_url_for(WINDOW_LABEL), None);
        let secure = Url::parse("https://muse.ai/v/secure").unwrap();
        assert!(is_restorable_muse_url(&secure));
        core.record_muse_url_for(WINDOW_LABEL, &secure);
        core.record_muse_url_for(WINDOW_LABEL, &plain);
        assert_eq!(
            core.last_muse_url_for(WINDOW_LABEL).as_deref(),
            Some("https://muse.ai/v/secure")
        );
    }

    #[test]
    fn the_same_page_in_a_row_is_logged_once() {
        let core = core_for_urls();
        let page = Url::parse("https://muse.ai/v/reloaded").unwrap();
        for _ in 0..3 {
            core.record_muse_url_for(WINDOW_LABEL, &page);
        }
        let recorded = core
            .windows
            .lock()
            .expect("windows lock")
            .primary()
            .last_urls
            .clone();
        assert_eq!(recorded, vec!["https://muse.ai/v/reloaded".to_string()]);
        core.record_muse_url_for(
            WINDOW_LABEL,
            &Url::parse("https://muse.ai/v/other").unwrap(),
        );
        core.record_muse_url_for(WINDOW_LABEL, &page);
        assert_eq!(
            core.last_muse_url_for(WINDOW_LABEL).as_deref(),
            Some("https://muse.ai/v/reloaded")
        );
    }

    #[test]
    fn only_the_newest_twenty_pages_are_kept() {
        let core = core_for_urls();
        for index in 0..MAX_RECORDED_URLS + 5 {
            let url = Url::parse(&format!("https://muse.ai/v/page-{index}")).unwrap();
            core.record_muse_url_for(WINDOW_LABEL, &url);
        }
        let recorded = core
            .windows
            .lock()
            .expect("windows lock")
            .primary()
            .last_urls
            .clone();
        assert_eq!(recorded.len(), MAX_RECORDED_URLS);
        assert_eq!(
            recorded.first().map(String::as_str),
            Some("https://muse.ai/v/page-5")
        );
        let newest = format!("https://muse.ai/v/page-{}", MAX_RECORDED_URLS + 4);
        assert_eq!(
            core.last_muse_url_for(WINDOW_LABEL).as_deref(),
            Some(newest.as_str())
        );
    }

    /// Two slots with real config files on disk, for the per-slot
    /// config tests. Returns the core and the scratch directory.
    fn core_with_two_slots(name: &str) -> (AppCore, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "ruse-per-slot-config-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let paths_for = |id: &str| ProfilePaths {
            config_file: root.join(id).join("config.json"),
            webview_gpu_on: root.join(id).join("webview2"),
            webview_gpu_off: root.join(id).join("webview2-gpu-off"),
        };
        let primary_config = Config {
            hidden_threshold_minutes: 30,
            ..Config::default()
        };
        let work_config = Config {
            hidden_threshold_minutes: 45,
            oled_black: true,
            ..Config::default()
        };
        crate::config::save(&paths_for("default").config_file, &primary_config)
            .expect("primary config saves");
        crate::config::save(&paths_for("work").config_file, &work_config)
            .expect("work config saves");
        let core = AppCore::new(
            Paths {
                root: root.clone(),
                registry_file: root.join("profiles.json"),
            },
            PathBuf::new(),
            Registry::default(),
            WindowSlot::new(
                "default".to_string(),
                WINDOW_LABEL.to_string(),
                paths_for("default"),
                primary_config,
                Phase::Visible,
                false,
            ),
        );
        core.windows
            .lock()
            .expect("windows lock")
            .register(WindowSlot::new(
                "work".to_string(),
                "profile-work".to_string(),
                paths_for("work"),
                work_config,
                Phase::Visible,
                false,
            ))
            .expect("secondary slot registers");
        (core, root)
    }

    #[test]
    fn each_slot_snapshots_its_own_config() {
        let (core, root) = core_with_two_slots("snapshot");
        assert_eq!(
            core.config_snapshot_for("default")
                .expect("primary slot")
                .hidden_threshold_minutes,
            30
        );
        let work = core.config_snapshot_for("work").expect("work slot");
        assert_eq!(work.hidden_threshold_minutes, 45);
        assert!(work.oled_black);
        assert_eq!(core.config_snapshot_for("missing"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn updating_one_slot_saves_only_to_that_profiles_file() {
        let (core, root) = core_with_two_slots("isolation");
        let primary_file = root.join("default").join("config.json");
        let work_file = root.join("work").join("config.json");
        let primary_before = std::fs::read(&primary_file).expect("primary file reads");

        let (returned, saved) = core
            .update_config_for("work", |config| {
                config.hidden_threshold_minutes = 60;
                // Sanitizing still runs on the per-slot path.
                config.zoom_factor = 99.0;
                "changed"
            })
            .expect("work slot exists");
        assert_eq!(returned, "changed");
        saved.expect("work config saves");

        // The other profile's file is byte-identical and its in-memory
        // config is untouched; the updated profile persisted.
        assert_eq!(
            std::fs::read(&primary_file).expect("primary file reads"),
            primary_before
        );
        assert_eq!(core.config_snapshot().hidden_threshold_minutes, 30);
        let work = core.config_snapshot_for("work").expect("work slot");
        assert_eq!(work.hidden_threshold_minutes, 60);
        assert_eq!(work.zoom_factor, crate::config::MAX_ZOOM_FACTOR);
        let reloaded = crate::config::load(&work_file);
        assert_eq!(reloaded.hidden_threshold_minutes, 60);
        assert!(reloaded.oled_black);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn edited_threshold_is_persisted_for_only_its_profile() {
        let (core, root) = core_with_two_slots("edit-threshold");
        let primary_file = root.join("default").join("config.json");
        let before = std::fs::read(&primary_file).unwrap();
        core.set_hidden_threshold_for("work", 15).unwrap().unwrap();
        assert_eq!(core.config_snapshot().hidden_threshold_minutes, 30);
        assert_eq!(std::fs::read(primary_file).unwrap(), before);
        assert_eq!(
            crate::config::load(&root.join("work").join("config.json")).hidden_threshold_minutes,
            15
        );
        assert!(core.set_hidden_threshold_for("work", 0).unwrap().is_err());
        assert!(core.set_hidden_threshold_for("missing", 20).is_none());
        assert_eq!(
            core.config_snapshot_for("work")
                .unwrap()
                .hidden_threshold_minutes,
            15
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_delay_save_preserves_the_previous_live_value() {
        let (core, root) = core_with_two_slots("delay-save-failure");
        {
            let mut windows = core.windows.lock().expect("windows lock");
            let work = windows.get_mut("work").unwrap();
            work.paths.config_file = root.join("default").join("config.json").join("never.json");
        }
        assert!(core.set_hidden_threshold_for("work", 1).unwrap().is_err());
        assert_eq!(
            core.config_snapshot_for("work")
                .unwrap()
                .hidden_threshold_minutes,
            45
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn window_border_save_is_profile_local_and_transactional() {
        let (core, root) = core_with_two_slots("window-border");
        let primary_file = root.join("default").join("config.json");
        let before = std::fs::read(&primary_file).unwrap();
        core.set_window_border_for("work", "#AABBCC")
            .unwrap()
            .unwrap();
        assert_eq!(std::fs::read(&primary_file).unwrap(), before);
        assert_eq!(core.config_snapshot().window_border, "system");
        assert_eq!(
            crate::config::load(&root.join("work").join("config.json")).window_border,
            "#aabbcc"
        );
        assert!(core
            .set_window_border_for("work", "invalid")
            .unwrap()
            .is_err());
        assert!(core.set_window_border_for("missing", "none").is_none());
        {
            let mut windows = core.windows.lock().expect("windows lock");
            let work = windows.get_mut("work").unwrap();
            work.paths.config_file = primary_file.join("never.json");
        }
        assert!(core.set_window_border_for("work", "none").unwrap().is_err());
        assert_eq!(
            core.config_snapshot_for("work").unwrap().window_border,
            "#aabbcc"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn threshold_dispatch_rechecks_extended_delay_under_lock() {
        let (core, root) = core_with_two_slots("extended-threshold");
        let hidden_since = Instant::now();
        let now = hidden_since + Duration::from_secs(120);
        {
            let mut windows = core.windows.lock().expect("windows lock");
            let work = windows.get_mut("work").unwrap();
            work.config.destroy_enabled = true;
            work.config.hidden_threshold_minutes = 1;
            work.phase = Phase::HiddenSuspended;
            work.hidden_since = Some(hidden_since);
        }
        let snapshot = core
            .live_threshold_slots()
            .into_iter()
            .find(|slot| slot.label == "profile-work")
            .unwrap();
        assert!(hidden_threshold_elapsed(
            snapshot.hidden_since,
            snapshot.hidden_threshold_minutes,
            now
        ));
        core.set_hidden_threshold_for("work", 60).unwrap().unwrap();
        assert!(core.dispatch_threshold_at("profile-work", now).is_empty());
        assert_eq!(
            core.phase_now_for("profile-work"),
            Some(Phase::HiddenSuspended)
        );
        core.set_hidden_threshold_for("work", 1).unwrap().unwrap();
        assert_eq!(
            core.dispatch_threshold_at("profile-work", now),
            vec![Action::Destroy]
        );
        assert_eq!(core.phase_now(), Phase::Visible);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_primary_wrappers_are_the_primary_slot() {
        let (core, root) = core_with_two_slots("wrappers");
        let work_file = root.join("work").join("config.json");
        let work_before = std::fs::read(&work_file).expect("work file reads");

        assert_eq!(core.primary_profile_id(), "default");
        assert_eq!(
            core.config_snapshot(),
            core.config_snapshot_for("default").expect("primary slot")
        );

        let (_, saved) = core.update_config(|config| {
            config.hidden_threshold_minutes = 15;
        });
        saved.expect("primary config saves");
        assert_eq!(core.config_snapshot().hidden_threshold_minutes, 15);
        assert_eq!(
            core.config_snapshot_for("default")
                .expect("primary slot")
                .hidden_threshold_minutes,
            15
        );
        // The wrapper wrote the primary file only.
        assert_eq!(
            crate::config::load(&root.join("default").join("config.json")).hidden_threshold_minutes,
            15
        );
        assert_eq!(
            std::fs::read(&work_file).expect("work file reads"),
            work_before
        );
        assert_eq!(
            core.config_snapshot_for("work")
                .expect("work slot")
                .hidden_threshold_minutes,
            45
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn updating_a_profile_with_no_slot_changes_nothing() {
        let (core, root) = core_with_two_slots("missing");
        let ran = std::cell::Cell::new(false);
        let outcome = core.update_config_for("missing", |config| {
            ran.set(true);
            config.hidden_threshold_minutes = 1;
        });
        assert!(outcome.is_none());
        assert!(!ran.get(), "the change must not run without a slot");
        assert_eq!(core.config_snapshot().hidden_threshold_minutes, 30);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_event_for_one_slot_never_mutates_the_other() {
        // Gate 2a routing: hide, record, flag and destroy work
        // addressed to the secondary label must leave the primary
        // slot's phase, clock, flags and recorded pages untouched,
        // and the destroy choice is read from the addressed
        // profile's own config.
        let (core, root) = core_with_two_slots("routing");
        core.windows
            .lock()
            .expect("windows lock")
            .get_mut("work")
            .expect("work slot")
            .config
            .destroy_enabled = true;

        let actions = core.dispatch_for("profile-work", Event::Hide);
        assert_eq!(actions, vec![Action::HideWindow, Action::Suspend]);
        assert_eq!(
            core.phase_now_for("profile-work"),
            Some(Phase::HiddenSuspended)
        );
        assert!(matches!(
            core.hidden_since_for("profile-work"),
            Some(Some(_))
        ));
        core.record_muse_url_for(
            "profile-work",
            &Url::parse("https://muse.ai/v/work-chat").unwrap(),
        );
        core.set_summon_pending_for("profile-work", true);
        core.set_rebuild_pending_for("profile-work", true);
        core.set_rebuild_target_for("profile-work", Some(RebuildTarget::Hidden));

        // The primary slot saw none of it.
        assert_eq!(core.phase_now(), Phase::Visible);
        assert_eq!(core.hidden_since_for(WINDOW_LABEL), Some(None));
        assert_eq!(core.last_muse_url_for(WINDOW_LABEL), None);
        assert!(!core.take_summon_pending_for(WINDOW_LABEL));
        assert!(!core.take_rebuild_pending_for(WINDOW_LABEL));
        assert_eq!(core.take_rebuild_target_for(WINDOW_LABEL), None);
        assert!(!core.destroy_in_flight_for(WINDOW_LABEL));

        // Destroy now is gated by each profile's own config: the
        // primary profile has it off, the work profile on.
        assert_eq!(
            core.destroy_now_refusal_for(WINDOW_LABEL),
            Some("destroy is disabled")
        );
        assert_eq!(core.destroy_now_refusal_for("profile-work"), None);
        assert!(core.begin_destroy_for("profile-work"));
        assert_eq!(core.phase_now_for("profile-work"), Some(Phase::Destroying));
        assert!(core.destroy_in_flight_for("profile-work"));
        assert_eq!(
            core.destroy_now_refusal_for("profile-work"),
            Some("a destroy is already closing the window")
        );
        assert_eq!(core.phase_now(), Phase::Visible);
        assert!(!core.destroy_in_flight_for(WINDOW_LABEL));

        // Threshold dispatch on the hidden work slot uses the work
        // config; a summon for the primary does not clear the work
        // slot's clock or flags.
        assert!(core.take_summon_pending_for("profile-work"));
        assert!(core.take_rebuild_pending_for("profile-work"));
        assert_eq!(
            core.take_rebuild_target_for("profile-work"),
            Some(RebuildTarget::Hidden)
        );
        assert_eq!(
            core.last_muse_url_for("profile-work").as_deref(),
            Some("https://muse.ai/v/work-chat")
        );
        core.dispatch_for(WINDOW_LABEL, Event::Summon);
        assert!(matches!(
            core.hidden_since_for("profile-work"),
            Some(Some(_))
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unregistered_label_changes_nothing() {
        // Overlay windows and stale labels have no slot. Every
        // label-keyed accessor must be a no-op for them rather
        // than falling back to the primary slot.
        let (core, root) = core_with_two_slots("unknown-label");
        assert!(!core.has_slot_for_label("shell-chrome-left"));
        assert_eq!(core.phase_now_for("shell-chrome-left"), None);
        assert_eq!(core.hidden_since_for("shell-chrome-left"), None);
        assert!(!core.set_phase_for("shell-chrome-left", Phase::Destroyed));
        assert!(core
            .dispatch_for("shell-chrome-left", Event::Hide)
            .is_empty());
        assert!(!core.begin_destroy_for("shell-chrome-left"));
        assert!(!core.rearm_hidden_for("shell-chrome-left"));
        core.record_muse_url_for(
            "shell-chrome-left",
            &Url::parse("https://muse.ai/v/overlay").unwrap(),
        );
        assert_eq!(
            core.destroy_now_refusal_for("shell-chrome-left"),
            Some("no window is registered for that label")
        );
        assert_eq!(core.phase_now(), Phase::Visible);
        assert_eq!(core.hidden_since_for(WINDOW_LABEL), Some(None));
        assert_eq!(core.last_muse_url_for(WINDOW_LABEL), None);
        assert!(!core.destroy_in_flight_for(WINDOW_LABEL));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn mini_geometry_belongs_to_one_slot() {
        // One window's pre-collapse geometry is never the other
        // window's expand target, and clearing one slot's mini
        // state leaves the other's strip standing.
        let (core, root) = core_with_two_slots("mini-isolation");
        let work_geometry = crate::config::WindowState {
            width: 1400,
            height: 900,
            x: Some(120),
            y: Some(80),
            maximized: false,
        };
        assert!(core.set_mini_restore_for("profile-work", Some(work_geometry.clone())));
        assert!(core.mini_active_for("profile-work"));
        assert!(!core.mini_active_for(WINDOW_LABEL));
        assert_eq!(core.take_mini_restore_for(WINDOW_LABEL), None);
        assert!(core.mini_active_for("profile-work"));
        assert_eq!(
            core.take_mini_restore_for("profile-work"),
            Some(work_geometry)
        );
        assert!(!core.mini_active_for("profile-work"));
        assert!(!core.clear_mini_restore_for("profile-work"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_threshold_watch_sees_each_live_slot_with_its_own_settings() {
        // Gate 3: the watch iterates live slots, and each snapshot
        // carries that profile's own destroy choice, threshold,
        // phase and hidden clock. A destroyed slot is left out.
        let (core, root) = core_with_two_slots("threshold-slots");
        {
            let mut windows = core.windows.lock().expect("windows lock");
            let primary = windows.get_mut("default").expect("primary slot");
            primary.config.destroy_enabled = true;
            primary.phase = Phase::Visible;
            let work = windows.get_mut("work").expect("work slot");
            work.config.destroy_enabled = false;
            work.phase = Phase::HiddenSuspended;
            work.hidden_since = Some(Instant::now());
        }
        let slots = core.live_threshold_slots();
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[0].label, WINDOW_LABEL);
        assert!(slots[0].destroy_enabled);
        assert_eq!(slots[0].hidden_threshold_minutes, 30);
        assert_eq!(slots[0].phase, Phase::Visible);
        assert_eq!(slots[0].hidden_since, None);
        assert_eq!(slots[1].label, "profile-work");
        assert!(!slots[1].destroy_enabled);
        assert_eq!(slots[1].hidden_threshold_minutes, 45);
        assert_eq!(slots[1].phase, Phase::HiddenSuspended);
        assert!(slots[1].hidden_since.is_some());

        core.set_phase_for("profile-work", Phase::Destroyed);
        let slots = core.live_threshold_slots();
        assert_eq!(slots.len(), 1, "a destroyed slot has no clock to check");
        assert_eq!(slots[0].label, WINDOW_LABEL);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn lifecycle_flags_belong_to_one_slot() {
        // Gate 3: the threshold hold line and the rebuild focus
        // choice are per slot. Raising, clearing or taking one
        // window's flag never moves the other's, and an
        // unregistered label writes nothing.
        let (core, root) = core_with_two_slots("lifecycle-flags");
        assert_eq!(
            core.swap_threshold_hold_logged_for("profile-work"),
            Some(false)
        );
        assert_eq!(
            core.swap_threshold_hold_logged_for("profile-work"),
            Some(true)
        );
        assert_eq!(
            core.swap_threshold_hold_logged_for(WINDOW_LABEL),
            Some(false),
            "the work hold must not silence the primary hold line"
        );
        core.clear_threshold_hold_logged_for("profile-work");
        assert_eq!(
            core.swap_threshold_hold_logged_for("profile-work"),
            Some(false)
        );
        assert_eq!(
            core.swap_threshold_hold_logged_for(WINDOW_LABEL),
            Some(true),
            "clearing the work flag must not clear the primary flag"
        );
        assert_eq!(
            core.swap_threshold_hold_logged_for("shell-chrome-left"),
            None
        );

        core.set_rebuild_without_focus_for("profile-work", true);
        assert!(!core.take_rebuild_without_focus_for(WINDOW_LABEL));
        assert!(core.take_rebuild_without_focus_for("profile-work"));
        assert!(!core.take_rebuild_without_focus_for("profile-work"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_rebuild_target_is_per_slot() {
        // Gate 3: a crash rebuild lands where that window was.
        // Two slots holding different targets hand back their own,
        // and taking one leaves the other standing.
        let (core, root) = core_with_two_slots("rebuild-target");
        core.set_rebuild_target_for(WINDOW_LABEL, Some(RebuildTarget::Visible));
        core.set_rebuild_target_for("profile-work", Some(RebuildTarget::Hidden));
        assert_eq!(
            core.take_rebuild_target_for("profile-work"),
            Some(RebuildTarget::Hidden)
        );
        assert_eq!(
            core.take_rebuild_target_for(WINDOW_LABEL),
            Some(RebuildTarget::Visible),
            "taking the work target must not consume the primary target"
        );
        assert_eq!(core.take_rebuild_target_for("profile-work"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn window_admission_prices_a_second_window_from_the_watchdog() {
        use crate::ram::Admission;
        let core = core_for_urls();
        core.windows
            .lock()
            .expect("windows lock")
            .get_by_label_mut(WINDOW_LABEL)
            .expect("primary slot")
            .config
            .ram_warning_threshold_mib = 1_500;
        // The primary profile already has its window.
        assert_eq!(
            core.window_admission(crate::profiles::DEFAULT_ID),
            Admission::AlreadyOpen
        );
        // No measurement yet: an additional window is refused rather
        // than priced against a guess.
        assert_eq!(core.window_admission("work"), Admission::RefuseUnmeasured);
        core.set_last_ram_mib(900);
        assert_eq!(core.window_admission("work"), Admission::Allow);
        core.set_last_ram_mib(901);
        assert_eq!(
            core.window_admission("work"),
            Admission::RefuseMemory {
                projected_mib: 1_501,
                threshold_mib: 1_500,
            }
        );
    }

    #[test]
    fn the_summon_target_is_the_most_recently_used_live_window() {
        let (core, root) = core_with_two_slots("summon-mru");
        assert_eq!(core.summon_target_label(), WINDOW_LABEL);
        core.note_window_used("profile-work");
        assert_eq!(core.summon_target_label(), "profile-work");
        assert_eq!(
            core.label_for_profile_id("work").as_deref(),
            Some("profile-work")
        );
        assert_eq!(core.phase_for_profile("work"), Some(Phase::Visible));
        assert_eq!(core.phase_for_profile("missing"), None);
        // The most recently used window destroyed: the summon
        // falls back to the live primary instead of rebuilding it.
        core.set_phase_for("profile-work", Phase::Destroyed);
        assert_eq!(core.summon_target_label(), WINDOW_LABEL);
        // A destroyed secondary slot can be unregistered for
        // profile deletion; the primary slot cannot.
        assert!(core.unregister_destroyed_slot("work"));
        assert_eq!(core.phase_for_profile("work"), None);
        assert!(!core.unregister_destroyed_slot("default"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_temporary_chat_tracks_its_unsaved_input_and_conversion() {
        let core = core_for_urls();
        let paths = ProfilePaths {
            config_file: PathBuf::from("/tmp/temp-chat/config.json"),
            webview_gpu_on: PathBuf::from("/tmp/temp-chat/webview2"),
            webview_gpu_off: PathBuf::from("/tmp/temp-chat/webview2-gpu-off"),
        };
        assert!(!core.temporary_chat(), "no temporary chat yet");
        let label = core
            .register_temporary_slot(paths, Config::default())
            .expect("temporary slot registers");
        assert_eq!(label, crate::windows::TEMPORARY_LABEL);
        assert!(core.temporary_chat_for(&label));
        assert!(!core.temporary_chat(), "destroyed until built");
        // A second temporary chat refuses while one is registered, so
        // Ctrl+Shift+N focuses the existing window instead.
        assert!(core
            .register_temporary_slot(
                ProfilePaths {
                    config_file: PathBuf::new(),
                    webview_gpu_on: PathBuf::new(),
                    webview_gpu_off: PathBuf::new(),
                },
                Config::default(),
            )
            .is_err());
        core.set_phase_for(&label, Phase::Visible);
        assert!(core.temporary_chat());
        assert!(!core.has_unsaved_input());
        assert!(core.mark_unsaved_input());
        assert!(core.has_unsaved_input());
        assert!(core.has_unsaved_input_for(&label));
        assert!(core.clear_unsaved_input());
        assert!(!core.has_unsaved_input());
        // Converting stops the window being disposable.
        assert!(core.set_temporary_chat(false));
        assert!(!core.temporary_chat_for(&label));
        // The primary slot is unaffected by every temporary accessor.
        assert!(!core.temporary_chat_for(WINDOW_LABEL));
        assert!(!core.has_unsaved_input_for(WINDOW_LABEL));
        assert!(!core.set_temporary_chat(true));
        assert!(!core.mark_unsaved_input_for_label("missing"));
        assert!(!core.clear_unsaved_input_for_label("missing"));
        // An unregistered temporary chat reports no unsaved input.
        assert!(!core.has_unsaved_input());
    }

    #[test]
    fn a_destroyed_temporary_slot_is_removed_but_a_live_one_stays() {
        let core = core_for_urls();
        core.register_temporary_slot(
            ProfilePaths {
                config_file: PathBuf::from("/tmp/temp-chat-2/config.json"),
                webview_gpu_on: PathBuf::from("/tmp/temp-chat-2/webview2"),
                webview_gpu_off: PathBuf::from("/tmp/temp-chat-2/webview2-gpu-off"),
            },
            Config::default(),
        )
        .expect("temporary slot registers");
        // It starts destroyed, so the first removal takes it.
        assert!(core.unregister_destroyed_temporary());
        assert!(core.temporary_label().is_none());
        // Recreate it and mark it live: removal must refuse.
        let label = core
            .register_temporary_slot(
                ProfilePaths {
                    config_file: PathBuf::from("/tmp/temp-chat-3/config.json"),
                    webview_gpu_on: PathBuf::from("/tmp/temp-chat-3/webview2"),
                    webview_gpu_off: PathBuf::from("/tmp/temp-chat-3/webview2-gpu-off"),
                },
                Config::default(),
            )
            .expect("temporary slot registers");
        core.set_phase_for(&label, Phase::Visible);
        assert!(!core.unregister_destroyed_temporary());
        assert_eq!(core.temporary_label().as_deref(), Some(label.as_str()));
    }
}
