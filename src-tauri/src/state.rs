use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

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

pub struct Paths {
    /// The app local data directory. The default profile lives directly in
    /// it; other profiles live under `root/profiles/<id>/`.
    pub root: PathBuf,
    pub registry_file: PathBuf,
}

/// Process-wide state. Per-window state (phase, hidden clock, destroy
/// and rebuild flags, recorded pages, profile paths) lives in the
/// window registry, keyed by profile; see `windows.rs`. The config is
/// still the active profile's alone, which is one of the gates in
/// `docs/multi-window.md` before a second window may open.
///
/// Lock order, where locks nest: config, then registry, then windows,
/// then last_ram_mib. No path takes them in the opposite order.
pub struct AppCore {
    pub paths: Paths,
    pub downloads_dir: PathBuf,
    pub config: Mutex<Config>,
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
        config: Config,
        registry: Registry,
        primary: WindowSlot,
    ) -> Self {
        Self {
            paths,
            downloads_dir,
            config: Mutex::new(config),
            registry: Mutex::new(registry),
            windows: Mutex::new(WindowRegistry::new(primary)),
            last_ram_mib: Mutex::new(None),
        }
    }
}

impl AppCore {
    pub fn config_snapshot(&self) -> Config {
        self.config.lock().expect("config lock").clone()
    }

    /// Reads, changes and writes the config as one step under one lock, so two
    /// changes made at the same moment cannot overwrite each other.
    pub fn update_config<T>(
        &self,
        change: impl FnOnce(&mut Config) -> T,
    ) -> (T, std::io::Result<()>) {
        let mut config = self.config.lock().expect("config lock");
        let result = change(&mut config);
        config.sanitize();
        let config_file = self.primary_paths().config_file;
        let saved = crate::config::save(&config_file, &config);
        (result, saved)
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

    pub fn phase_now(&self) -> Phase {
        self.windows.lock().expect("windows lock").primary().phase
    }

    pub fn set_phase(&self, next: Phase) {
        self.windows
            .lock()
            .expect("windows lock")
            .primary_mut()
            .phase = next;
    }

    pub fn hidden_since(&self) -> Option<Instant> {
        self.windows
            .lock()
            .expect("windows lock")
            .primary()
            .hidden_since
    }

    pub fn set_summon_pending(&self, pending: bool) {
        self.windows
            .lock()
            .expect("windows lock")
            .primary_mut()
            .summon_pending = pending;
    }

    pub fn take_summon_pending(&self) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let slot = windows.primary_mut();
        let pending = slot.summon_pending;
        slot.summon_pending = false;
        pending
    }

    pub fn set_rebuild_pending(&self, pending: bool) {
        self.windows
            .lock()
            .expect("windows lock")
            .primary_mut()
            .rebuild_pending = pending;
    }

    pub fn take_rebuild_pending(&self) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let slot = windows.primary_mut();
        let pending = slot.rebuild_pending;
        slot.rebuild_pending = false;
        pending
    }

    pub fn set_rebuild_target(&self, target: Option<RebuildTarget>) {
        self.windows
            .lock()
            .expect("windows lock")
            .primary_mut()
            .rebuild_target = target;
    }

    pub fn take_rebuild_target(&self) -> Option<RebuildTarget> {
        self.windows
            .lock()
            .expect("windows lock")
            .primary_mut()
            .rebuild_target
            .take()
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
    /// the user's warning threshold.
    ///
    /// Staged for issue #7: the first production caller is the tray
    /// new-window entry. Until then this is exercised by tests only.
    #[allow(dead_code)]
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

    /// Puts the hidden clock back to now. A failed destroy uses this so the next
    /// attempt waits another full threshold instead of firing on the next tick
    /// (B11).
    pub fn rearm_hidden(&self) {
        self.windows
            .lock()
            .expect("windows lock")
            .primary_mut()
            .hidden_since = Some(Instant::now());
    }

    /// The last muse.ai URL the webview settled on, kept so a crash rebuild can
    /// go back to the chat the user was reading instead of the home page (N2,
    /// 1.1.4). Every address change on an https muse.ai page is recorded,
    /// in-page chat moves included (P1, P9, 1.1.5). If the shell never
    /// saw one, the list is empty and the rebuild starts at the home page:
    /// WebView2 does not hand its session history to the host, so there is
    /// nothing else to go on, and the README and TESTING say so plainly.
    pub fn record_muse_url(&self, url: &Url) {
        if !is_restorable_muse_url(url) {
            return;
        }
        let uri = url.as_str().to_string();
        let mut windows = self.windows.lock().expect("windows lock");
        let urls = &mut windows.primary_mut().last_urls;
        if urls.last().map(|last| last == &uri).unwrap_or(false) {
            return;
        }
        urls.push(uri);
        let keep = urls.len().saturating_sub(MAX_RECORDED_URLS);
        urls.drain(..keep);
    }

    /// The rebuild target of a crashed window: the newest recorded muse.ai URL,
    /// or `None` when nothing was recorded and the rebuild must use the home
    /// page.
    pub fn last_muse_url(&self) -> Option<String> {
        self.windows
            .lock()
            .expect("windows lock")
            .primary()
            .last_urls
            .last()
            .cloned()
    }

    /// Reads `destroy_allowed` under the windows lock, so the read cannot land
    /// between the phase moving to Destroying and the flag being set (B12, M1).
    pub fn destroy_in_flight(&self) -> bool {
        self.windows
            .lock()
            .expect("windows lock")
            .primary()
            .destroy_allowed
    }

    /// Clears `destroy_allowed` under the windows lock and returns what it was.
    /// The close handler uses this so a user close and a destroy starting on
    /// another thread agree about who owns the close (B12).
    pub fn take_destroy_allowed(&self) -> bool {
        let mut windows = self.windows.lock().expect("windows lock");
        let slot = windows.primary_mut();
        let allowed = slot.destroy_allowed;
        slot.destroy_allowed = false;
        allowed
    }

    /// Clears `destroy_allowed` under the windows lock, for a destroy that failed
    /// to close the window or a summon that took the live window back (B12).
    pub fn clear_destroy_allowed(&self) {
        self.set_destroy_allowed(false);
    }

    pub fn set_destroy_allowed(&self, allowed: bool) {
        self.windows
            .lock()
            .expect("windows lock")
            .primary_mut()
            .destroy_allowed = allowed;
    }

    /// Why Destroy now must not run, or `None` when it may. Enable destroy has
    /// to be on, and no destroy may already be closing the window (M1, 1.1.4).
    /// This is the one gate the tray and `windowing::destroy_now` both use.
    pub fn destroy_now_refusal(&self) -> Option<&'static str> {
        if !self.config_snapshot().destroy_enabled {
            return Some("destroy is disabled");
        }
        if self.destroy_in_flight() {
            return Some("a destroy is already closing the window");
        }
        None
    }

    /// Moves the phase to Destroying and raises `destroy_allowed` as one step,
    /// so a summon that reads the phase cannot miss the close that follows
    /// (B12, M1).
    pub fn begin_destroy(&self) {
        let mut windows = self.windows.lock().expect("windows lock");
        let slot = windows.primary_mut();
        slot.destroy_allowed = true;
        slot.phase = Phase::Destroying;
    }

    /// Runs one event through the state machine and returns the work to do.
    pub fn dispatch(&self, event: Event) -> Vec<Action> {
        let destroy_enabled = self.config_snapshot().destroy_enabled;
        let mut windows = self.windows.lock().expect("windows lock");
        let slot = windows.primary_mut();
        let (next, actions) = decide(slot.phase, event, destroy_enabled);
        slot.phase = next;
        // Raised before the lock is released, so a summon that runs between this
        // decision and the window actually closing cannot take the window back
        // and then watch it close underneath the user (B12, M1).
        if actions.contains(&Action::Destroy) {
            slot.destroy_allowed = true;
        }

        match event {
            Event::Hide => slot.hidden_since = Some(Instant::now()),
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
            Config::default(),
            Registry::default(),
            WindowSlot::new(
                crate::profiles::DEFAULT_ID.to_string(),
                WINDOW_LABEL.to_string(),
                ProfilePaths {
                    config_file: PathBuf::new(),
                    webview_gpu_on: PathBuf::new(),
                    webview_gpu_off: PathBuf::new(),
                },
                Phase::Visible,
            ),
        )
    }

    #[test]
    fn destroy_now_is_refused_while_off_or_while_a_destroy_is_closing() {
        let core = core_for_urls();
        assert_eq!(core.destroy_now_refusal(), Some("destroy is disabled"));
        core.config.lock().expect("config lock").destroy_enabled = true;
        assert_eq!(core.destroy_now_refusal(), None);
        core.begin_destroy();
        assert_eq!(
            core.destroy_now_refusal(),
            Some("a destroy is already closing the window")
        );
        core.clear_destroy_allowed();
        assert_eq!(core.destroy_now_refusal(), None);
    }

    #[test]
    fn a_completed_muse_page_becomes_the_rebuild_target() {
        let core = core_for_urls();
        core.record_muse_url(&Url::parse("https://muse.ai/v/first-video").unwrap());
        assert_eq!(
            core.last_muse_url().as_deref(),
            Some("https://muse.ai/v/first-video")
        );
        core.record_muse_url(&Url::parse("https://muse.ai/v/second-video").unwrap());
        assert_eq!(
            core.last_muse_url().as_deref(),
            Some("https://muse.ai/v/second-video")
        );
    }

    #[test]
    fn an_off_allowlist_page_is_never_the_rebuild_target() {
        let core = core_for_urls();
        core.record_muse_url(&Url::parse("https://example.com/watch").unwrap());
        assert_eq!(core.last_muse_url(), None);
        core.record_muse_url(&Url::parse("https://muse.ai/v/kept").unwrap());
        core.record_muse_url(&Url::parse("https://accounts.google.com/signin").unwrap());
        assert_eq!(
            core.last_muse_url().as_deref(),
            Some("https://muse.ai/v/kept")
        );
    }

    #[test]
    fn a_plain_http_muse_page_is_never_recorded_or_restored() {
        // P9: the rebuild only ever opens an https muse.ai page.
        let core = core_for_urls();
        let plain = Url::parse("http://muse.ai/v/plain").unwrap();
        assert!(!is_restorable_muse_url(&plain));
        core.record_muse_url(&plain);
        assert_eq!(core.last_muse_url(), None);
        let secure = Url::parse("https://muse.ai/v/secure").unwrap();
        assert!(is_restorable_muse_url(&secure));
        core.record_muse_url(&secure);
        core.record_muse_url(&plain);
        assert_eq!(
            core.last_muse_url().as_deref(),
            Some("https://muse.ai/v/secure")
        );
    }

    #[test]
    fn the_same_page_in_a_row_is_logged_once() {
        let core = core_for_urls();
        let page = Url::parse("https://muse.ai/v/reloaded").unwrap();
        for _ in 0..3 {
            core.record_muse_url(&page);
        }
        let recorded = core
            .windows
            .lock()
            .expect("windows lock")
            .primary()
            .last_urls
            .clone();
        assert_eq!(recorded, vec!["https://muse.ai/v/reloaded".to_string()]);
        core.record_muse_url(&Url::parse("https://muse.ai/v/other").unwrap());
        core.record_muse_url(&page);
        assert_eq!(
            core.last_muse_url().as_deref(),
            Some("https://muse.ai/v/reloaded")
        );
    }

    #[test]
    fn only_the_newest_twenty_pages_are_kept() {
        let core = core_for_urls();
        for index in 0..MAX_RECORDED_URLS + 5 {
            let url = Url::parse(&format!("https://muse.ai/v/page-{index}")).unwrap();
            core.record_muse_url(&url);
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
        assert_eq!(core.last_muse_url().as_deref(), Some(newest.as_str()));
    }
    #[test]
    fn window_admission_prices_a_second_window_from_the_watchdog() {
        use crate::ram::Admission;
        let core = core_for_urls();
        core.config
            .lock()
            .expect("config lock")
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
}
