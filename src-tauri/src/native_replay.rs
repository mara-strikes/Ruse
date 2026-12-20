//! Shell wiring for the experimental native replay surface
//! (issue #40, accessibility audit in #42).
//!
//! The replay page in `ui/native-replay/` renders synthetic local
//! fixture data only: no live transport, no sign-in, no network
//! access. It is not the native client and it has not shipped as
//! one. Opening it from the shell creates a local WebView window,
//! so this wiring makes no claim about WebView2 process counts;
//! that proof belongs to the renderer technology decision and a
//! measured Windows session.
//!
//! The single decision point is `Config::native_replay_enabled`:
//! the experimental flag must be on and the retirement switch
//! (#44) must be off. Retirement wins here exactly as it does in
//! the config gate, both for the tray entry and for opening the
//! window, so a stale menu can never open the surface after the
//! switch is turned on.

use tauri::{AppHandle, Manager, Url, WebviewUrl, WebviewWindowBuilder};

use crate::config::Config;
use crate::state::AppCore;

/// Window label for the replay surface. The capability file lists
/// it with the same empty permission set as every other window:
/// the local page gets no Tauri API access.
pub const WINDOW_LABEL: &str = "native-replay";

/// The window title labels the surface as experimental and its
/// data as synthetic, so it cannot be mistaken for a live chat.
pub const WINDOW_TITLE: &str = "Ruse native replay (experimental, synthetic data)";

/// Tray menu label, shown only while the gate allows the surface.
pub const TRAY_LABEL: &str = "Native replay (experimental, synthetic data)";

const PAGE_PATH: &str = "native-replay/index.html";

/// Whether the tray entry exists at all. The entry is absent, not
/// greyed out, while the experimental flag is off or the
/// retirement switch is on.
pub fn tray_entry_visible(config: &Config) -> bool {
    config.native_replay_enabled()
}

/// The opt-in the shell passes to the local page, in the shape
/// `ui/native-replay/flag.js` already accepts as a stored opt-in
/// from the shell. It is only ever set after the config gate has
/// allowed the surface, and it carries no retirement override:
/// retirement is decided in the shell before any window exists.
fn opt_in_script(profile_id: &str) -> String {
    let id = serde_json::to_string(profile_id).expect("profile id serializes");
    format!(
        "window.__ruseNativeReplayOptIn = {{ experimental: true }}; window.__ruseReplayProfileId = {id};"
    )
}

/// Whether a navigation inside the replay window may proceed.
/// Only the bundled replay page itself may load, including its
/// own query string (the manual `?experimental=1` link); every
/// other destination is refused, so the window cannot become a
/// browser and the surface keeps its no-network property.
fn navigation_allowed(url: &Url) -> bool {
    let bundled_origin = matches!(
        (url.scheme(), url.host_str()),
        ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost"))
    );
    bundled_origin
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == format!("/{PAGE_PATH}")
}

/// Opens the replay window, or brings the existing one forward.
/// Re-checks the gate at open time: with the flag off or the
/// retirement switch on, nothing opens and the stock shell is
/// untouched. Closing the window likewise leaves the stock shell
/// exactly as it was; only the primary slot's stable id is read.
pub fn open(app: &AppHandle) {
    let core = app.state::<AppCore>();
    let config = core.config_snapshot();
    // The primary slot is fixed for the lifetime of this process, just
    // like the singleton replay window. Profile switches restart it.
    let profile_id = core.primary_profile_id();
    if !config.native_replay_enabled() {
        log::info!("native replay open refused: experimental flag off or native mode retired");
        return;
    }
    if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    let data_directory = match app.path().app_local_data_dir() {
        Ok(dir) => dir.join("native-replay-webview2"),
        Err(error) => {
            log::warn!("could not resolve the native replay data directory: {error}");
            return;
        }
    };
    // The replay page keeps its own small WebView2 profile, like
    // the shell chrome strips. Profile data directories and their
    // sign-ins are never touched.
    let builder = WebviewWindowBuilder::new(app, WINDOW_LABEL, WebviewUrl::App(PAGE_PATH.into()))
        .title(WINDOW_TITLE)
        .inner_size(900.0, 700.0)
        .min_inner_size(320.0, 240.0)
        .data_directory(data_directory)
        .disable_drag_drop_handler()
        .initialization_script(opt_in_script(&profile_id))
        .on_navigation(|url| {
            let allowed = navigation_allowed(url);
            if !allowed {
                log::info!("native replay navigation refused");
            }
            allowed
        });
    match builder.build() {
        Ok(window) => {
            log::info!("native replay window opened (synthetic local data)");
            let _ = window.set_focus();
        }
        Err(error) => log::warn!("could not open the native replay window: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(experimental: bool, retired: bool) -> Config {
        Config {
            experimental_native_replay: experimental,
            native_mode_retired: retired,
            ..Config::default()
        }
    }

    #[test]
    fn tray_entry_exists_only_when_the_gate_allows_the_surface() {
        assert!(!tray_entry_visible(&config(false, false)));
        assert!(tray_entry_visible(&config(true, false)));
        // The retirement switch wins over the experimental flag.
        assert!(!tray_entry_visible(&config(true, true)));
        assert!(!tray_entry_visible(&config(false, true)));
    }

    #[test]
    fn the_surface_is_labelled_experimental_and_synthetic() {
        assert!(WINDOW_TITLE.contains("experimental"));
        assert!(WINDOW_TITLE.contains("synthetic"));
        assert!(TRAY_LABEL.contains("experimental"));
        assert!(TRAY_LABEL.contains("synthetic"));
    }

    #[test]
    fn replay_script_binds_distinct_primary_profiles() {
        let a = opt_in_script("profile-a");
        let b = opt_in_script("profile-b");
        assert!(a.contains(r#"window.__ruseReplayProfileId = "profile-a";"#));
        assert!(b.contains(r#"window.__ruseReplayProfileId = "profile-b";"#));
        assert_ne!(a, b);
        assert!(a.contains("experimental: true"));
    }

    #[test]
    fn only_the_bundled_replay_page_may_load() {
        let page = Url::parse("tauri://localhost/native-replay/index.html").unwrap();
        assert!(navigation_allowed(&page));
        let opt_in =
            Url::parse("http://tauri.localhost/native-replay/index.html?experimental=1").unwrap();
        assert!(navigation_allowed(&opt_in));
        let external = Url::parse("https://muse.ai/chat").unwrap();
        assert!(!navigation_allowed(&external));
        let lookalike = Url::parse("https://example.com/native-replay/index.html").unwrap();
        assert!(!navigation_allowed(&lookalike));
        let other_page = Url::parse("tauri://localhost/shell-chrome.html").unwrap();
        assert!(!navigation_allowed(&other_page));
        for destination in [
            "http://localhost:8080/native-replay/index.html",
            "http://tauri.localhost:8080/native-replay/index.html",
            "http://tauri.localhost/other/native-replay/index.html",
            "http://user@tauri.localhost/native-replay/index.html",
            "tauri://other/native-replay/index.html",
        ] {
            assert!(!navigation_allowed(&Url::parse(destination).unwrap()));
        }
    }
}
