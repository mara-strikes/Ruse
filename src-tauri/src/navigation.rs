use tauri::Url;

/// The hosts that are muse.ai itself. Native permissions are granted only here,
/// never to a sign in partner that happens to be allowlisted for navigation.
pub const MUSE_HOSTS: &[&str] = &["muse.ai"];

/// Hosts allowed inside the window. The sign in flow may need one more; add it
/// narrowly here and record why in CHANGELOG.md.
pub const ALLOWED_HOSTS: &[&str] = &[
    "muse.ai",
    // Meta account sign in. facebook.com comes from the blocked origin in the
    // 0.1.0 log; meta.com and instagram.com are the account pages the same flow
    // can reach after the Facebook step. See CHANGELOG.md, 0.1.1.
    "facebook.com",
    "meta.com",
    "instagram.com",
];

pub fn is_allowed_host(host: &str) -> bool {
    host_is_in(host, ALLOWED_HOSTS)
}

/// True only for muse.ai itself, however it is prefixed or cased.
pub fn is_muse_host(host: &str) -> bool {
    host_is_in(host, MUSE_HOSTS)
}

fn host_is_in(host: &str, hosts: &[&str]) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    hosts
        .iter()
        .any(|allowed| host == *allowed || host.ends_with(&format!(".{allowed}")))
}

pub fn is_allowed(url: &Url) -> bool {
    matches!(url.scheme(), "https" | "http")
        && url.host_str().map(is_allowed_host).unwrap_or_default()
}

/// The local page shown when muse.ai cannot load at all. Served by Tauri's asset
/// protocol on Windows, which is http rather than https by default.
pub const OFFLINE_PAGE: &str = "http://tauri.localhost/offline.html";

/// The app's own pages are the one exception to the host allowlist: the offline
/// page is served from tauri.localhost by the asset protocol, and the allowlist
/// blocked it (B4).
pub fn is_own_page(url: &Url) -> bool {
    // The offline page may carry one query parameter, the Retry target the
    // shell validated before building the address (see `offline_page_url`).
    // The asset is the same either way, so the path is what is pinned here.
    url.scheme() == "http"
        && url.host_str() == Some("tauri.localhost")
        && url.path() == "/offline.html"
        && url.fragment().is_none()
}

/// The offline page address for one window, carrying the remembered
/// conversation as the Retry target when there is a trusted one (#120).
/// Only an https muse.ai page is carried, the same bar a crash rebuild
/// must clear; anything else, or nothing remembered, keeps the plain
/// page whose Retry link goes to the home page. The page script checks
/// the target again before using it, so a hand built address cannot
/// point Retry anywhere else.
pub fn offline_page_url(remembered: Option<&str>, reason: Option<&str>) -> Url {
    let mut page: Url = OFFLINE_PAGE.parse().expect("the offline page is valid");
    // Only the two reasons the page knows how to word are carried; anything
    // else keeps the network wording the asset ships with.
    if let Some(reason) = reason.filter(|r| matches!(*r, "network" | "service")) {
        page.query_pairs_mut().append_pair("reason", reason);
    }
    if let Some(target) = remembered.and_then(|text| text.parse::<Url>().ok()) {
        if target.scheme() == "https" && target.host_str().map(is_muse_host).unwrap_or_default() {
            page.query_pairs_mut().append_pair("retry", target.as_str());
        }
    }
    page
}

/// Whether a new window request is answered outside the app, in the default
/// browser. Every one is, and the URL is deliberately not consulted: taking
/// over the current window would replace the chat and the draft being typed
/// there, and that is as true for a sign in partner page as for a muse.ai link
/// (B10, 1.1.3). Sign in itself is normal navigation, which `is_allowed` keeps
/// inside the window, so only the new window path changed.
pub fn new_window_opens_in_browser(_url: &Url) -> bool {
    true
}

/// Scheme and host only. Never the path, never the query, never anything typed.
pub fn origin_label(url: &Url) -> String {
    match (url.scheme(), url.host_str()) {
        (scheme, Some(host)) => format!("{scheme}://{host}"),
        (scheme, None) => scheme.to_string(),
    }
}

/// Whether the click script forwards a plain anchor click to the default
/// browser. Only a click on a muse.ai document whose target is not muse.ai
/// leaves: a partner link inside a chat (facebook.com, meta.com, instagram.com
/// and subdomains) opens in the browser instead of navigating the window in
/// place and replacing the chat and the draft being typed there (B10, 1.1.4).
/// A muse.ai anchor stays, so the app's own navigation keeps working. On any
/// other document, a sign in partner page included, the script does nothing at
/// all, so the sign in flow is untouched.
#[cfg(test)]
pub fn click_opens_in_browser(document_host: &str, anchor: &Url) -> bool {
    if !is_muse_host(document_host) {
        return false;
    }
    if !matches!(anchor.scheme(), "http" | "https") {
        return false;
    }
    !anchor.host_str().map(is_muse_host).unwrap_or(false)
}

/// How the shell answers a WebView2 process failure kind.
#[derive(Debug, PartialEq, Eq)]
pub enum FailureResponse {
    /// A subprocess died. The page still works; log only.
    Ignore,
    /// The whole browser process died. Only a new window brings the page back.
    Rebuild,
    /// The renderer died or hung. Offer a reload, once.
    OfferReload,
}

/// WebView2's failure kinds by number: 0 browser process exited, 1 renderer
/// exited, 2 renderer unresponsive, 3 and up subprocesses and plugins. Every
/// unknown value is treated as a subprocess, so a future kind can never stack
/// crash dialogs (B7).
pub fn failure_response(kind: i32) -> FailureResponse {
    match kind {
        0 => FailureResponse::Rebuild,
        1 | 2 => FailureResponse::OfferReload,
        _ => FailureResponse::Ignore,
    }
}

/// WebView2 status values whose request never reached a server: server
/// unreachable, timeout, connection aborted, connection reset, disconnected,
/// cannot connect, host name not resolved.
pub fn is_network_failure(status: i32) -> bool {
    matches!(status, 6 | 7 | 9 | 10 | 11 | 12 | 13)
}

/// Why a first load failed, in the two wordings the offline page carries:
/// the request never reached a server ("network"), or the service answered
/// with an invalid response or a sign-in redirect that never finished
/// ("service", WebView2 statuses 8 and 15, #120). Certificate errors, the
/// authentication prompts (17, 18: replacing them would break the prompt),
/// cancellation and unknown statuses get no recovery page.
pub fn recovery_reason(status: i32) -> Option<&'static str> {
    if is_network_failure(status) {
        Some("network")
    } else if matches!(status, 8 | 15) {
        Some("service")
    } else {
        None
    }
}

/// The offline page is for a first load that really failed. A failure after
/// a successful load and a page already showing the offline view are both
/// left alone (B5).
pub fn offline_fallback_allowed(status: i32, loaded_before: bool, already_shown: bool) -> bool {
    !already_shown && !loaded_before && recovery_reason(status).is_some()
}

#[cfg(test)]
mod failure_tests {
    use super::*;

    #[test]
    fn a_dead_browser_process_rebuilds_the_window() {
        assert_eq!(failure_response(0), FailureResponse::Rebuild);
    }

    #[test]
    fn a_dead_or_hung_renderer_offers_one_reload() {
        assert_eq!(failure_response(1), FailureResponse::OfferReload);
        assert_eq!(failure_response(2), FailureResponse::OfferReload);
    }

    #[test]
    fn subprocesses_and_unknown_kinds_only_log() {
        for kind in [3, 4, 5, 6, 7, 8, 9, 42, -1] {
            assert_eq!(failure_response(kind), FailureResponse::Ignore);
        }
    }

    #[test]
    fn the_offline_page_needs_a_network_failure_on_a_first_load() {
        for status in [6, 7, 9, 10, 11, 12, 13] {
            assert!(offline_fallback_allowed(status, false, false));
        }
        for status in [0, 1, 2, 5, 14, 16, 17, 18] {
            assert!(!offline_fallback_allowed(status, false, false));
        }
        // A service error on a first load gets the recovery page too, with
        // service wording instead of blaming the connection (#120).
        for status in [8, 15] {
            assert!(offline_fallback_allowed(status, false, false));
            assert_eq!(recovery_reason(status), Some("service"));
        }
        assert_eq!(recovery_reason(6), Some("network"));
        assert_eq!(recovery_reason(17), None);
    }

    #[test]
    fn the_offline_page_never_replaces_a_loaded_chat() {
        assert!(!offline_fallback_allowed(6, true, false));
        assert!(!offline_fallback_allowed(6, false, true));
    }
}

#[cfg(test)]
mod new_window_tests {
    use super::*;

    fn parse(text: &str) -> Url {
        Url::parse(text).expect("test url")
    }

    /// The decision the NewWindowRequested handler actually makes, in its
    /// order: the forwarding rule never consults the URL, and the scheme gate
    /// inside `open_blocked` drops what the browser cannot open. Both gates
    /// must agree with the handler for every request.
    fn new_window_request_leaves(url: &Url) -> bool {
        crate::webview_hooks::browser_can_open(url.scheme()) && new_window_opens_in_browser(url)
    }

    #[test]
    fn a_new_window_never_replaces_the_chat() {
        // Every web URL is forwarded, partner hosts, muse pages and bare
        // addresses alike: the rule does not consult the URL, so a partner
        // page can never land in the window.
        for text in [
            "https://www.facebook.com/dialog",
            "https://www.meta.com/",
            "https://www.instagram.com/p/abc",
            "https://muse.ai/watch/abc",
            "https://github.com/sameraskar/rusty-muse",
            "http://127.0.0.1:8080/",
        ] {
            assert!(
                new_window_request_leaves(&parse(text)),
                "{text} opens in the browser and the chat stays"
            );
        }
        // Non-web schemes are dropped by the scheme gate, so a `mailto:` or a
        // `file:` new window cannot take the window away either.
        for text in ["mailto:a@b.c", "file:///C:/x", "ms-settings://display"] {
            assert!(
                !new_window_request_leaves(&parse(text)),
                "{text} is dropped, not handed to the browser or the window"
            );
        }
    }

    #[test]
    fn a_sign_in_navigation_stays_inside_the_window() {
        // The other path, unchanged: a normal navigation to an allowlisted
        // partner during sign in is still answered in the window.
        for text in [
            "https://www.facebook.com/dialog/oauth",
            "https://accounts.meta.com/",
            "https://www.instagram.com/",
        ] {
            assert!(is_allowed(&parse(text)));
        }
    }

    #[test]
    fn a_partner_link_clicked_in_a_chat_leaves_for_the_browser() {
        // B10, 1.1.4: the same-window remainder. An ordinary link to a sign in
        // partner inside a chat must open the browser, never navigate the
        // window in place, which would replace the chat and the draft.
        for target in [
            "https://www.facebook.com/somepage",
            "https://facebook.com/",
            "https://accounts.meta.com/",
            "https://www.instagram.com/p/abc",
        ] {
            assert!(
                click_opens_in_browser("muse.ai", &parse(target)),
                "{target} clicked in a chat goes to the browser"
            );
        }
    }

    #[test]
    fn a_click_on_a_partner_page_never_leaves() {
        // The sign in flow runs on the partner's own page. The script does
        // nothing there, so sign in navigation is exactly what it was.
        for (document, target) in [
            ("www.facebook.com", "https://www.facebook.com/help"),
            ("accounts.meta.com", "https://www.instagram.com/"),
            ("www.instagram.com", "https://facebook.com/"),
        ] {
            assert!(
                !click_opens_in_browser(document, &parse(target)),
                "a click on {document} stays in the sign in flow"
            );
        }
    }

    #[test]
    fn a_muse_anchor_and_non_web_schemes_stay_in_the_window() {
        assert!(!click_opens_in_browser(
            "muse.ai",
            &parse("https://muse.ai/watch/abc")
        ));
        assert!(!click_opens_in_browser(
            "muse.ai",
            &parse("https://app.muse.ai/")
        ));
        assert!(!click_opens_in_browser("muse.ai", &parse("file:///C:/x")));
        assert!(!click_opens_in_browser("muse.ai", &parse("mailto:a@b.c")));
    }

    #[test]
    fn the_offline_page_is_the_only_own_page_allowed() {
        assert!(is_own_page(&parse(OFFLINE_PAGE)));
        assert!(!is_own_page(&parse("http://tauri.localhost/other.html")));
        // The Retry target rides in the query; the asset path stays pinned.
        assert!(is_own_page(&parse(
            "http://tauri.localhost/offline.html?retry=https%3A%2F%2Fmuse.ai%2Fchat%2Fabc"
        )));
        assert!(!is_own_page(&parse("https://tauri.localhost/offline.html")));
        assert!(!is_own_page(&parse(
            "http://tauri.localhost/offline.html#retry"
        )));
    }
}

#[cfg(test)]
mod browser_scheme_tests {
    use crate::webview_hooks::browser_can_open;

    #[test]
    fn only_web_schemes_reach_the_default_browser() {
        assert!(browser_can_open("http"));
        assert!(browser_can_open("https"));
        for scheme in ["file", "ms-settings", "javascript", "mailto", "muse"] {
            assert!(!browser_can_open(scheme));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(value: &str) -> Url {
        value.parse().expect("valid url")
    }

    #[test]
    fn muse_hosts_are_allowed() {
        assert!(is_allowed(&parse("https://muse.ai")));
        assert!(is_allowed(&parse("https://www.muse.ai/chat")));
        assert!(is_allowed(&parse("https://app.muse.ai/auth?next=/")));
        assert!(is_allowed(&parse("http://muse.ai")));
    }

    #[test]
    fn lookalike_hosts_are_blocked() {
        assert!(!is_allowed(&parse("https://muse.ai.example.com")));
        assert!(!is_allowed(&parse("https://notmuse.ai")));
        assert!(!is_allowed(&parse("https://example.com/muse.ai")));
        assert!(!is_allowed(&parse("https://muse.ai.example")));
    }

    #[test]
    fn meta_sign_in_hosts_are_allowed() {
        assert!(is_allowed(&parse("https://www.facebook.com")));
        assert!(is_allowed(&parse("https://accounts.meta.com")));
        assert!(is_allowed(&parse("https://www.instagram.com")));
        assert!(is_allowed(&parse("https://facebook.com/dialog/oauth")));
    }

    #[test]
    fn meta_lookalike_hosts_are_blocked() {
        assert!(!is_allowed(&parse("https://facebook.com.example.com")));
        assert!(!is_allowed(&parse("https://notfacebook.com")));
        assert!(!is_allowed(&parse("https://meta.com.example.com")));
        assert!(!is_allowed(&parse("https://notinstagram.com")));
    }

    #[test]
    fn non_web_schemes_are_blocked() {
        assert!(!is_allowed(&parse("file:///C:/Windows/System32/cmd.exe")));
        assert!(!is_allowed(&parse("ms-settings:privacy")));
    }

    #[test]
    fn logged_origin_never_contains_a_path_or_query() {
        let url = parse("https://accounts.example.com/signin?email=samer%40example.com");
        assert_eq!(origin_label(&url), "https://accounts.example.com");
        let url = parse("https://muse.ai/chat?draft=secret");
        assert_eq!(origin_label(&url), "https://muse.ai");
    }

    #[test]
    fn host_matching_ignores_case_and_a_trailing_dot() {
        // The login boundary smoke check (#99): DNS names are case
        // insensitive and a trailing dot names the same host. A case or dot
        // variant of an allowlisted host must stay on the same side of the
        // boundary as the plain host, or sign in breaks on a variant, and a
        // lookalike must stay blocked in every spelling.
        assert!(is_allowed_host("MUSE.AI"));
        assert!(is_allowed_host("Www.Facebook.Com"));
        assert!(is_allowed_host("muse.ai."));
        assert!(is_allowed_host("accounts.META.com."));
        assert!(is_muse_host("App.Muse.AI."));
        assert!(!is_allowed_host("MUSE.AI.EXAMPLE.COM"));
        assert!(!is_allowed_host("NotFacebook.com."));
        assert!(!is_muse_host("muse.ai.example.com."));
    }

    #[test]
    fn offline_retry_keeps_the_remembered_conversation() {
        // #120: a first load that fails at the network must not lose the
        // user's place. When the shell remembers a restorable muse.ai
        // page for the window, the offline page carries it as the Retry
        // target instead of always landing on the home page.
        let page = offline_page_url(Some("https://muse.ai/chat/abc?x=1"), Some("service"));
        assert!(is_own_page(&page));
        let retry = page
            .query_pairs()
            .find(|(key, _)| key == "retry")
            .map(|(_, value)| value.into_owned());
        assert_eq!(retry.as_deref(), Some("https://muse.ai/chat/abc?x=1"));
        let reason = page
            .query_pairs()
            .find(|(key, _)| key == "reason")
            .map(|(_, value)| value.into_owned());
        assert_eq!(reason.as_deref(), Some("service"));
        // An unknown reason is dropped, never worded by the page.
        assert_eq!(
            offline_page_url(None, Some("whatever")).as_str(),
            OFFLINE_PAGE
        );
    }

    #[test]
    fn offline_retry_falls_back_home_without_a_trusted_target() {
        // Absent, plain http, sign in partner, lookalike and local targets
        // are never carried into the offline page: Retry stays the home
        // page link the asset ships with.
        for remembered in [
            None,
            Some("http://muse.ai/chat/abc"),
            Some("https://www.facebook.com/dialog"),
            Some("https://muse.ai.example.com/chat/abc"),
            Some("http://tauri.localhost/offline.html"),
            Some("not a url"),
        ] {
            assert_eq!(
                offline_page_url(remembered, None).as_str(),
                OFFLINE_PAGE,
                "{remembered:?} must not become the Retry target"
            );
        }
    }

    #[test]
    fn the_offline_page_asset_carries_the_retry_the_shell_points_at() {
        // The offline recovery smoke check (#99): OFFLINE_PAGE is only a
        // string until it is tied to the shipped page. If ui/offline.html
        // loses its Retry link back to muse.ai, a network failure strands
        // the user on a dead page, and no other test would notice.
        assert!(OFFLINE_PAGE.ends_with("/offline.html"));
        let asset = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("ui")
            .join("offline.html");
        let page = std::fs::read_to_string(&asset)
            .expect("the bundled offline page exists next to the shell");
        assert!(
            page.contains("class=\"retry\" href=\"https://muse.ai\""),
            "the offline page keeps its Retry link to muse.ai"
        );
        // The remembered-conversation upgrade (#120) re-checks the target
        // in the page: https and a muse.ai host, or the home page stands.
        assert!(
            page.contains("url.protocol === \"https:\"")
                && page.contains("host.endsWith(\".muse.ai\")"),
            "the offline page only upgrades Retry to an https muse.ai target"
        );
    }
}
