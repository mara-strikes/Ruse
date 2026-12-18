//! Provider status strip for the tray menu.
//!
//! This shows reachability only. The status source reports whether each
//! provider probe endpoint answered, plus a checked-at timestamp and a cache
//! lifetime. It does not report remaining quota, and this module never
//! converts reachability into a headroom figure: a number that was not read
//! from the source does not appear.
//!
//! The endpoint is config file only and unset by default, so a stock install
//! makes no request at all. When set, the read happens when the tray menu
//! opens, never on a timer, so drawing the strip cannot wake a sleeping
//! host. A failed read clears the line to unavailable instead of leaving a
//! stale count looking current.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Manager};

use crate::state::AppCore;

const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const DEFAULT_CACHE_TTL_SECONDS: i64 = 120;

/// Refreshes the tray status line on a worker thread so opening the menu is
/// never blocked on the network.
pub fn refresh(app: &AppHandle) {
    let endpoint = app
        .state::<AppCore>()
        .config_snapshot()
        .hud_status_endpoint;
    let Some(endpoint) = endpoint else {
        crate::tray::set_status_line(app, "Status: not configured");
        return;
    };
    let handle = app.clone();
    thread::spawn(move || {
        let line = match fetch_status_line(&endpoint) {
            Some(line) => line,
            None => "Status: unavailable".to_string(),
        };
        crate::tray::set_status_line(&handle, &line);
    });
}

fn fetch_status_line(endpoint: &str) -> Option<String> {
    let (host, port, path) = parse_endpoint(endpoint)?;
    let address = (host.as_str(), port).to_socket_addrs().ok()?.next()?;
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .ok()?;
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .ok()?;
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"lane_health","arguments":{}}}"#;
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).ok()?;
    let mut raw = Vec::new();
    stream
        .take(MAX_RESPONSE_BYTES as u64)
        .read_to_end(&mut raw)
        .ok()?;
    let text = String::from_utf8_lossy(&raw);
    let payload = health_payload(&text)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    format_status(&payload, now)
}

/// Only plain HTTP endpoints are accepted. The status service is a private
/// network service; this shell does not gain a TLS stack or a new dependency
/// to draw a status line, and an https endpoint is refused rather than
/// silently downgraded.
pub fn parse_endpoint(endpoint: &str) -> Option<(String, u16, String)> {
    let rest = endpoint.strip_prefix("http://")?;
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, port.parse::<u16>().ok()?),
        None => (authority, 80),
    };
    if host.is_empty() {
        return None;
    }
    Some((host.to_string(), port, path.to_string()))
}

/// Extracts the health payload from an HTTP response carrying a JSON-RPC
/// result whose first content item is the payload as JSON text.
pub fn health_payload(http_response: &str) -> Option<serde_json::Value> {
    let (headers, body) = http_response.split_once("\r\n\r\n")?;
    if !headers.starts_with("HTTP/1.1 200") && !headers.starts_with("HTTP/1.0 200") {
        return None;
    }
    let body = if headers
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        decode_chunked(body)?
    } else {
        body.to_string()
    };
    let envelope: serde_json::Value = serde_json::from_str(body.trim()).ok()?;
    let text = envelope
        .get("result")?
        .get("content")?
        .get(0)?
        .get("text")?
        .as_str()?;
    serde_json::from_str(text).ok()
}

fn decode_chunked(body: &str) -> Option<String> {
    let mut rest = body;
    let mut out = String::new();
    loop {
        let (size_line, after) = rest.split_once("\r\n")?;
        let size = usize::from_str_radix(size_line.trim(), 16).ok()?;
        if size == 0 {
            return Some(out);
        }
        if after.len() < size {
            return None;
        }
        out.push_str(&after[..size]);
        rest = after[size..].strip_prefix("\r\n")?;
    }
}

/// The strip text. Reachable is the word, never available or remaining: the
/// probe is unauthenticated for key gated providers, so an answer means the
/// endpoint responded, not that quota was verified. Age is always shown, and
/// past the cache lifetime the line says stale.
pub fn format_status(payload: &serde_json::Value, now_epoch: i64) -> Option<String> {
    let providers = payload.get("providers")?.as_array()?;
    if providers.is_empty() {
        return None;
    }
    let reachable = providers
        .iter()
        .filter(|provider| provider.get("up").and_then(|up| up.as_bool()) == Some(true))
        .count();
    let checked_at = payload
        .get("checked_at")
        .and_then(|value| value.as_str())
        .and_then(parse_rfc3339_epoch);
    let ttl = payload
        .get("cache_ttl_s")
        .and_then(|value| value.as_i64())
        .unwrap_or(DEFAULT_CACHE_TTL_SECONDS);
    match checked_at {
        Some(checked) => {
            let age = (now_epoch - checked).max(0);
            let stale = if age > ttl { ", stale" } else { "" };
            Some(format!(
                "Providers reachable: {reachable}/{}, checked {age}s ago{stale}",
                providers.len()
            ))
        }
        None => Some(format!(
            "Providers reachable: {reachable}/{}, checked time unknown, stale",
            providers.len()
        )),
    }
}

/// Seconds since the Unix epoch for an RFC 3339 timestamp such as
/// 2026-12-17T23:11:51Z, with an optional fraction and numeric offset.
pub fn parse_rfc3339_epoch(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() < 20 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'T' {
        return None;
    }
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let year = number(0..4)?;
    let month = number(5..7)?;
    let day = number(8..10)?;
    let hour = number(11..13)?;
    let minute = number(14..16)?;
    let second = number(17..19)?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    let mut rest = &text[19..];
    if let Some(fraction) = rest.strip_prefix('.') {
        let digits = fraction
            .find(|character: char| !character.is_ascii_digit())
            .unwrap_or(fraction.len());
        rest = &fraction[digits..];
    }
    let offset_seconds = if rest == "Z" {
        0
    } else if rest.len() == 6 && (rest.starts_with('+') || rest.starts_with('-')) {
        let sign = if rest.starts_with('-') { -1 } else { 1 };
        let hours: i64 = rest.get(1..3)?.parse().ok()?;
        let minutes: i64 = rest.get(4..6)?.parse().ok()?;
        sign * (hours * 3600 + minutes * 60)
    } else {
        return None;
    };
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset_seconds)
}

/// Howard Hinnant days-from-civil algorithm, days since 1970-01-01.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload() -> serde_json::Value {
        serde_json::json!({
            "checked_at": "2026-12-17T23:11:51Z",
            "cache_ttl_s": 120,
            "cached": false,
            "providers": [
                {"id": "kilo-anonymous", "up": true, "quota": "200 req/hr/IP"},
                {"id": "ovh-ai-endpoints-anonymous", "up": true},
                {"id": "groq", "up": false}
            ]
        })
    }

    #[test]
    fn the_strip_counts_reachable_providers_and_shows_age() {
        let checked = parse_rfc3339_epoch("2026-12-17T23:11:51Z").expect("parse timestamp");
        assert_eq!(checked, 1_797_549_111);
        assert_eq!(
            format_status(&payload(), checked + 30).expect("format"),
            "Providers reachable: 2/3, checked 30s ago"
        );
    }

    #[test]
    fn past_the_cache_lifetime_the_strip_says_stale() {
        let checked = parse_rfc3339_epoch("2026-12-17T23:11:51Z").expect("parse timestamp");
        assert_eq!(
            format_status(&payload(), checked + 600).expect("format"),
            "Providers reachable: 2/3, checked 600s ago, stale"
        );
    }

    #[test]
    fn no_providers_means_no_strip() {
        assert_eq!(
            format_status(&serde_json::json!({"providers": []}), 0),
            None
        );
        assert_eq!(format_status(&serde_json::json!({}), 0), None);
    }

    #[test]
    fn only_plain_http_endpoints_are_accepted() {
        assert_eq!(
            parse_endpoint("http://192.0.2.10:4300/mcp"),
            Some(("192.0.2.10".to_string(), 4300, "/mcp".to_string()))
        );
        assert_eq!(parse_endpoint("https://example.com/mcp"), None);
        assert_eq!(parse_endpoint("http://"), None);
        assert_eq!(parse_endpoint("http://user@example.com/mcp"), None);
    }

    #[test]
    fn a_chunked_json_rpc_response_yields_the_payload() {
        let inner = serde_json::json!({
            "result": {"content": [{"type": "text", "text": payload().to_string()}]}
        })
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            inner.len(),
            inner
        );
        let parsed = health_payload(&response).expect("parse response");
        assert_eq!(parsed["providers"].as_array().expect("providers").len(), 3);
        assert_eq!(health_payload("HTTP/1.1 500 Error\r\n\r\n{}"), None);
    }

    #[test]
    fn offsets_and_fractions_parse() {
        assert_eq!(
            parse_rfc3339_epoch("2026-12-17T15:11:51.5-08:00"),
            parse_rfc3339_epoch("2026-12-17T23:11:51Z")
        );
        assert_eq!(parse_rfc3339_epoch("not a timestamp"), None);
    }
}
