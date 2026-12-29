//! Experimental compact shell chrome (issues 34, 25, 33 and 36).
//!
//! The hosted page owns its own sidebar and inspector, and this shell
//! cannot collapse page owned panels without injecting into the page,
//! which the project rules forbid outside the click forwarder. So the
//! compact shell is shell owned chrome instead: two slim overlay
//! strips, one at each edge of the main window, drawn by a local page
//! in their own windows. Expanding a strip resizes only the overlay,
//! never the page webview, so there is no WebView resize stutter and
//! no chat reflow. The page is not injected into, read or restyled.
//!
//! The mode is off by default (`experimental_compact_shell` in the
//! config file). While it is off no chrome window exists and the
//! in-window keys below pass through untouched, so the stock shell is
//! restored exactly. The chrome page holds no Tauri API access: its
//! buttons navigate to `ruse-shell://action/...`, which the navigation
//! handler intercepts, cancels and turns into a shell action. The
//! bridge also accepts the parameterized palette and rail forms
//! (`palette-activate/<entry-id>`, `rail-switch/<profile-id>`,
//! `rail-menu/<profile-id>`, `rail-reorder/<profile-id>/<index>`),
//! revalidated against the
//! registry at dispatch; see `parse_shell_url`. State
//! goes back the other way as a JSON assignment in the chrome window
//! only, never in the hosted page.
//!
//! Cost, stated plainly: each strip is a WebView2 window with its own
//! profile folder under the app data directory (`shell-chrome-webview2-left`
//! and `shell-chrome-webview2-right`), so the mode spends memory the stock
//! shell does not. That is part of why it is opt-in.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde::Serialize;
use tauri::menu::{
    CheckMenuItem, IsMenuItem, Menu, MenuBuilder, MenuItem, PredefinedMenuItem, SubmenuBuilder,
};
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, Position, Size, Url, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder, Wry,
};

use crate::config::{CompactLeftMode, CompactRightTab, Config};
use crate::profiles::Registry;
use crate::state::{AppCore, Phase, START_URL};
use crate::{command_palette, dialogs, hotkeys, profiles, ram, tray, windowing, zoom};

pub const LEFT_LABEL: &str = "shell-left";
pub const RIGHT_LABEL: &str = "shell-right";

/// Slim strip width. It is also the minimum touch target, so the strip
/// never gets narrower than a finger even though the icons are small.
pub const STRIP_WIDTH: f64 = 44.0;
/// Expanded panel width before the window size caps it.
pub const EXPANDED_WIDTH: f64 = 280.0;

/// Hover intent delays, sent to ui/shell-chrome.html in the state
/// JSON (the page keeps these numbers only as a fallback): long enough
/// that crossing the edge does not open a panel, short enough that a
/// deliberate hover feels immediate. Collapse waits longer so a small
/// overshoot does not slam the panel shut.
pub const HOVER_EXPAND_MS: u64 = 180;
pub const HOVER_COLLAPSE_MS: u64 = 350;
/// Long-press is the touch equivalent of right-click (issue 36).
pub const LONG_PRESS_MS: u64 = 550;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn label(self) -> &'static str {
        match self {
            Side::Left => LEFT_LABEL,
            Side::Right => RIGHT_LABEL,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
        }
    }
}

/// What the chrome can ask the shell to do. Parsed from the intercepted
/// `ruse-shell://action/<name>` navigation, so the page can only ever
/// name one of these fixed actions, never a path or a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Back,
    Forward,
    Reload,
    Home,
    ExpandLeft,
    CollapseLeft,
    ToggleLeft,
    PinLeft,
    ModeExpanded,
    ModeSlim,
    ModeHover,
    ExpandRight,
    CollapseRight,
    ToggleRight,
    PinRight,
    TabShell,
    TabWindow,
    Screenshot,
    Downloads,
    RefreshMemory,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    CompactOff,
    MenuLeft,
    MenuRight,
    PaletteOpen,
    SettingsOpen,
    PaletteClose,
    RailAdd,
}

/// What a shell page can ask for over the cancelled-navigation bridge:
/// the fixed chrome actions above, plus the parameterized forms the
/// command palette (issue 78) and the account rail (issue 24) need.
/// A parameter only ever names a palette entry or a profile; it is
/// never a path, a command, a URL or config text, and dispatch
/// revalidates it against the registry (see `validate_request`)
/// before anything acts on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellRequest {
    Chrome(Action),
    /// `palette-activate/<entry-id>`, entry ids are `profile:<id>`,
    /// `action:<name>` or `setting:<name>`.
    PaletteActivate(String),
    /// `rail-switch/<profile-id>`.
    RailSwitch(String),
    /// `rail-menu/<profile-id>`: open that account's native menu.
    RailMenu(String),
    /// `rail-reorder/<profile-id>/<index>`. The index is clamped to
    /// the registry bounds when the reorder itself lands; parsing
    /// only requires a plain non-negative integer.
    RailReorder {
        id: String,
        index: usize,
    },
}

/// The slug charset `profiles::allocate_id` hands out: lowercase
/// ASCII letters, digits and single interior hyphens, at most 48
/// characters. Anything else, percent-encoding included, is refused
/// rather than decoded, so an encoded segment can never smuggle a
/// separator or a traversal past the parser.
fn is_slug_id(text: &str) -> bool {
    let slug_byte = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
    !text.is_empty()
        && text.len() <= 48
        && !text.starts_with('-')
        && !text.ends_with('-')
        && !text.contains("--")
        && text.bytes().all(slug_byte)
}

/// A palette entry id: one known kind prefix and a slug after it.
/// The kind set is closed, so a page cannot invent a new namespace
/// for the dispatcher to misread later.
fn is_palette_entry_id(text: &str) -> bool {
    let slug = text
        .strip_prefix("profile:")
        .or_else(|| text.strip_prefix("action:"))
        .or_else(|| text.strip_prefix("setting:"));
    slug.is_some_and(is_slug_id)
}

/// A reorder index in the only form the shell page generates: plain
/// decimal, no sign, no leading zero unless the value is zero.
fn parse_index(text: &str) -> Option<usize> {
    if text.is_empty()
        || !text.bytes().all(|byte| byte.is_ascii_digit())
        || (text.len() > 1 && text.starts_with('0'))
    {
        return None;
    }
    text.parse().ok()
}

fn fixed_action(name: &str) -> Option<Action> {
    Some(match name {
        "back" => Action::Back,
        "forward" => Action::Forward,
        "reload" => Action::Reload,
        "home" => Action::Home,
        "expand-left" => Action::ExpandLeft,
        "collapse-left" => Action::CollapseLeft,
        "toggle-left" => Action::ToggleLeft,
        "pin-left" => Action::PinLeft,
        "mode-expanded" => Action::ModeExpanded,
        "mode-slim" => Action::ModeSlim,
        "mode-hover" => Action::ModeHover,
        "expand-right" => Action::ExpandRight,
        "collapse-right" => Action::CollapseRight,
        "toggle-right" => Action::ToggleRight,
        "pin-right" => Action::PinRight,
        "tab-shell" => Action::TabShell,
        "tab-window" => Action::TabWindow,
        "screenshot" => Action::Screenshot,
        "downloads" => Action::Downloads,
        "refresh-memory" => Action::RefreshMemory,
        "zoom-in" => Action::ZoomIn,
        "zoom-out" => Action::ZoomOut,
        "zoom-reset" => Action::ZoomReset,
        "compact-off" => Action::CompactOff,
        "menu-left" => Action::MenuLeft,
        "menu-right" => Action::MenuRight,
        "palette-open" => Action::PaletteOpen,
        "settings-open" => Action::SettingsOpen,
        "palette-close" => Action::PaletteClose,
        "rail-add" => Action::RailAdd,
        _ => return None,
    })
}

/// Parses one bridge navigation. The accepted shapes are exactly
/// `ruse-shell://action/<fixed-name>`,
/// `ruse-shell://action/palette-activate/<entry-id>`,
/// `ruse-shell://action/rail-switch/<profile-id>`,
/// `ruse-shell://action/rail-menu/<profile-id>` and
/// `ruse-shell://action/rail-reorder/<profile-id>/<index>`.
/// Credentials, a port, a query, a fragment, empty or extra path
/// segments and unknown names are all refused, and the navigation
/// is cancelled either way, exactly as before this extension.
pub fn parse_shell_url(url: &Url) -> Option<ShellRequest> {
    if url.scheme() != "ruse-shell"
        || url.host_str() != Some("action")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let segments: Vec<&str> = url.path().split('/').collect();
    match segments.as_slice() {
        ["", name] => fixed_action(name).map(ShellRequest::Chrome),
        ["", "palette-activate", entry_id] if is_palette_entry_id(entry_id) => {
            Some(ShellRequest::PaletteActivate((*entry_id).to_string()))
        }
        ["", "rail-switch", profile_id] if is_slug_id(profile_id) => {
            Some(ShellRequest::RailSwitch((*profile_id).to_string()))
        }
        ["", "rail-menu", profile_id] if is_slug_id(profile_id) => {
            Some(ShellRequest::RailMenu((*profile_id).to_string()))
        }
        ["", "rail-reorder", profile_id, index] if is_slug_id(profile_id) => parse_index(index)
            .map(|index| ShellRequest::RailReorder {
                id: (*profile_id).to_string(),
                index,
            }),
        _ => None,
    }
}

/// Dispatch-time revalidation, the security boundary of the bridge.
/// Parsing proves a parameter is shaped like an id; this proves it
/// names something that exists right now, in a fresh registry
/// snapshot, so a stale or hand-crafted navigation cannot act on a
/// profile that is not there. Palette entries are checked against
/// a freshly built catalog, so only an entry the shell is
/// offering right now can be activated.
pub fn validate_request(request: &ShellRequest, registry: &Registry, config: &Config) -> bool {
    let profile_exists = |id: &str| registry.profiles.iter().any(|profile| profile.id == id);
    match request {
        ShellRequest::Chrome(_) => true,
        ShellRequest::PaletteActivate(entry_id) => {
            // Navigation state only disables rows; it never removes
            // them, so existence does not depend on it here.
            // Activation checks the enabled flag itself.
            let entries = command_palette::catalog(registry, config, (true, true));
            command_palette::catalog_contains(&entries, entry_id)
        }
        ShellRequest::RailSwitch(id) => profile_exists(id),
        ShellRequest::RailMenu(id) => profile_exists(id),
        ShellRequest::RailReorder { id, .. } => profile_exists(id),
    }
}

/// One overlay rectangle in logical pixels, relative to the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Panel widths for a window of this width. An expanded panel never
/// covers the opposite strip, and when both sides are expanded they
/// share the window instead of overlapping. At the 200 pixel minimum
/// an expanded panel is 156 wide and the other strip stays reachable.
pub fn panel_widths(window_width: f64, left_expanded: bool, right_expanded: bool) -> (f64, f64) {
    let width = window_width.max(STRIP_WIDTH * 2.0);
    let expanded_cap = match (left_expanded, right_expanded) {
        (true, true) => (width / 2.0).max(STRIP_WIDTH),
        (true, false) | (false, true) => (width - STRIP_WIDTH).max(STRIP_WIDTH),
        (false, false) => STRIP_WIDTH,
    };
    let expanded = EXPANDED_WIDTH.min(expanded_cap);
    (
        if left_expanded { expanded } else { STRIP_WIDTH },
        if right_expanded {
            expanded
        } else {
            STRIP_WIDTH
        },
    )
}

/// Where the two overlays sit over a main window inner rectangle. The
/// overlays span the full inner height and hug their edge; the page
/// underneath keeps its size and position in every state.
pub fn overlay_rects(
    inner_x: f64,
    inner_y: f64,
    inner_width: f64,
    inner_height: f64,
    left_expanded: bool,
    right_expanded: bool,
) -> (Rect, Rect) {
    let (left_width, right_width) = panel_widths(inner_width, left_expanded, right_expanded);
    (
        Rect {
            x: inner_x,
            y: inner_y,
            width: left_width,
            height: inner_height,
        },
        Rect {
            x: inner_x + inner_width - right_width,
            y: inner_y,
            width: right_width,
            height: inner_height,
        },
    )
}

/// In-window keys while compact mode is on. Ctrl+Shift is used because
/// Ctrl+Alt arrives as AltGr on many layouts and belongs to the page
/// (the same rule the zoom keys follow). While compact mode is off
/// every key passes through, so the stock shell keeps its keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCommand {
    ToggleLeft,
    ToggleRight,
    CompactOff,
}

const VK_B: u32 = 0x42;
const VK_C: u32 = 0x43;
const VK_I: u32 = 0x49;

pub fn key_command(
    virtual_key: u32,
    ctrl_down: bool,
    shift_down: bool,
    alt_down: bool,
    compact_enabled: bool,
) -> Option<KeyCommand> {
    if !compact_enabled || !ctrl_down || !shift_down || alt_down {
        return None;
    }
    match virtual_key {
        VK_B => Some(KeyCommand::ToggleLeft),
        VK_I => Some(KeyCommand::ToggleRight),
        VK_C => Some(KeyCommand::CompactOff),
        _ => None,
    }
}

/// What one inspector toggle (the avatar strip button or
/// Ctrl+Shift+I) should do, issue 33. Showing the panel by keyboard
/// must also move focus into it, or there is no keyboard path to
/// navigate it: the strip is its own window, so Tab from the chat
/// never reaches it. A pinned panel stays open on toggle, the same
/// rule Esc and hover leave already follow; only the pin button
/// unpins it. Hover summon stays on `ExpandRight` and never takes
/// focus from the composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightToggle {
    ExpandAndFocus,
    FocusInspector,
    CollapseToHost,
    StayPinnedFocusHost,
}

/// What one pin press does to the left strip mode (issue 25). The
/// pin button, its pressed state, the context menu check and
/// TESTING.md all describe a toggle, so pinning from either
/// unpinned mode lands on Expanded in one press and unpinning
/// returns to Hover, the default summon behaviour. Slim stays an
/// explicit choice on the mode switch, never a stop on the way to
/// pinned: cycling Hover to Slim would silently take hover-expand
/// away from a user who only asked to pin.
pub fn pin_left_mode(current: CompactLeftMode) -> CompactLeftMode {
    match current {
        CompactLeftMode::Expanded => CompactLeftMode::Hover,
        CompactLeftMode::Hover | CompactLeftMode::Slim => CompactLeftMode::Expanded,
    }
}

/// Collapsing a pinned strip must restore hover summon instead of leaving an
/// invisible, still-pinned strip that cannot expand on hover. Slim remains
/// an explicit user choice; transient expansion never changes unpinned modes.
pub fn left_mode_after_toggle(current: CompactLeftMode, expanded: bool) -> CompactLeftMode {
    if current == CompactLeftMode::Expanded && expanded {
        CompactLeftMode::Hover
    } else {
        current
    }
}

pub fn right_toggle(expanded: bool, pinned: bool, strip_focused: bool) -> RightToggle {
    match (expanded, pinned, strip_focused) {
        (false, _, _) => RightToggle::ExpandAndFocus,
        (true, _, false) => RightToggle::FocusInspector,
        (true, true, true) => RightToggle::StayPinnedFocusHost,
        (true, false, true) => RightToggle::CollapseToHost,
    }
}

/// One context menu row (issue 36): a fixed id the shell dispatches, a
/// label, and a check state where the row is a toggle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub checked: Option<bool>,
}

/// Menu id prefix for one switch account row. The profile id follows
/// it, so a row can only ever name a profile from the registry.
pub const SWITCH_PROFILE_PREFIX: &str = "shell-profile-switch:";

/// Escapes text that came from the user (a profile name) for a
/// native menu label. In a menu label a single `&` marks the next
/// character as the access key and is not shown, so a profile
/// named "Fish & Chips" would render as "Fish Chips" and steal
/// the C key. Doubling it shows a literal ampersand instead.
fn escape_menu_text(text: &str) -> String {
    text.replace('&', "&&")
}

/// The sidebar and inspector context menu. Contextual and short: every
/// row acts on the shell chrome it was opened from, toggles carry
/// their state, and nothing here duplicates a settings page. The
/// switch account row expands to one checked row per profile when the
/// menu is built; its label says switching restarts Ruse, because in
/// the current model it does. Every row carries a unique access key
/// (the `&` in its label, underlined when the menu is opened from
/// the keyboard), so type-ahead works in the native menu.
pub fn context_menu(config: &Config) -> Vec<MenuSpec> {
    vec![
        MenuSpec {
            id: "shell-reload",
            label: "&Reload page",
            checked: None,
        },
        MenuSpec {
            id: "shell-home",
            label: "&Home",
            checked: None,
        },
        MenuSpec {
            id: "shell-pin-left",
            label: "&Pin sidebar",
            checked: Some(config.compact_left_mode == CompactLeftMode::Expanded),
        },
        MenuSpec {
            id: "shell-pin-right",
            label: "Pin &inspector",
            checked: Some(config.compact_right_pinned),
        },
        MenuSpec {
            id: "shell-screenshot",
            label: "&Screenshot to clipboard",
            checked: None,
        },
        MenuSpec {
            id: "shell-switch-account",
            label: "S&witch account (restarts Ruse)",
            checked: None,
        },
        MenuSpec {
            id: "shell-add-account",
            label: "&Add account\u{2026}",
            checked: None,
        },
        MenuSpec {
            id: "shell-compact-off",
            label: "&Compact shell (experimental)",
            checked: Some(config.experimental_compact_shell),
        },
    ]
}

/// One account rail button (issue 24), as the left strip renders
/// it. Everything is computed in Rust: the page only paints what it
/// is given, with `textContent`, so a profile name can never become
/// markup and a stored accent can never reach CSS unvalidated.
/// There is no avatar source in the shell, so the icon is the
/// accent colour with initials. There is no unread badge either:
/// no reliable signal exists, and the rail does not invent one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RailProfile {
    pub id: String,
    pub name: String,
    pub initials: String,
    pub accent: String,
    pub accent_text: &'static str,
    pub active: bool,
    /// Only the active profile can be live in the restart based
    /// model, so this is only ever true for it.
    pub live: bool,
    /// One based registry position, the same order the tray menu,
    /// the palette and Ctrl+Shift+digit use.
    pub position: usize,
    /// Printed only while the direct profile keys are enabled and
    /// the position has one, so the rail never advertises a
    /// shortcut that does not exist.
    pub shortcut: Option<String>,
    pub state_label: String,
}

/// Builds the rail payload from one registry and config snapshot.
/// `active_live` says whether the active profile's window exists
/// right now; inactive profiles never claim a live state.
pub fn rail_profiles(registry: &Registry, config: &Config, active_live: bool) -> Vec<RailProfile> {
    let direct_keys = hotkeys::direct_hotkeys_enabled(config.profile_direct_hotkeys.as_deref());
    registry
        .profiles
        .iter()
        .enumerate()
        .map(|(index, profile)| {
            let position = index + 1;
            let active = profile.id == registry.active_id;
            let live = active && active_live;
            let accent = profiles::accent_or_preset(&profile.accent, position);
            RailProfile {
                id: profile.id.clone(),
                name: profile.name.clone(),
                initials: profiles::initials(&profile.name),
                accent_text: profiles::accent_text_color(&accent),
                accent,
                active,
                live,
                position,
                shortcut: (direct_keys && position <= 9).then(|| format!("Ctrl+Shift+{position}")),
                state_label: if live {
                    "Active".to_string()
                } else if active {
                    "Active, window destroyed".to_string()
                } else {
                    "Switching restarts Ruse".to_string()
                },
            }
        })
        .collect()
}

/// Live chrome state. Expanded or slim is a momentary visual state;
/// the persisted choices (mode, pin, tab) live in the config.
pub struct ShellChrome {
    left_expanded: Mutex<bool>,
    right_expanded: Mutex<bool>,
    /// Last measured shell memory, shown in the inspector. `None`
    /// until the user asks for a measurement from the panel.
    memory: Mutex<Option<u64>>,
    /// The context menu is kept alive while it is on screen; dropping
    /// it early can dismiss it before a row is picked.
    menu: Mutex<Option<Menu<Wry>>>,
    /// Window creation is deferred to the main thread, and this flag
    /// keeps a burst of move events from queueing it twice.
    creating: AtomicBool,
}

impl ShellChrome {
    fn expanded(&self, side: Side) -> bool {
        let cell = match side {
            Side::Left => &self.left_expanded,
            Side::Right => &self.right_expanded,
        };
        cell.lock().map(|value| *value).unwrap_or(false)
    }

    fn set_expanded(&self, side: Side, expanded: bool) {
        let cell = match side {
            Side::Left => &self.left_expanded,
            Side::Right => &self.right_expanded,
        };
        if let Ok(mut value) = cell.lock() {
            *value = expanded;
        }
    }
}

/// Registers the chrome state. Called once during setup; no window is
/// created here, so a stock start stays a stock start.
pub fn install(app: &AppHandle) {
    let config = app.state::<AppCore>().config_snapshot();
    app.manage(ShellChrome {
        left_expanded: Mutex::new(config.compact_left_mode == CompactLeftMode::Expanded),
        right_expanded: Mutex::new(config.compact_right_pinned),
        memory: Mutex::new(None),
        menu: Mutex::new(None),
        creating: AtomicBool::new(false),
    });
    if config.experimental_compact_shell {
        log::info!("experimental compact shell is on");
    }
}

/// The JSON the chrome page renders from. Field names are camelCase
/// for the page; everything in it is shell owned state.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChromeState {
    side: &'static str,
    expanded: bool,
    left_mode: &'static str,
    right_pinned: bool,
    settings_enabled: bool,
    right_tab: &'static str,
    can_go_back: bool,
    can_go_forward: bool,
    host: String,
    profiles: Vec<RailProfile>,
    accent: String,
    zoom_percent: i64,
    memory: Option<String>,
    hover_expand_ms: u64,
    hover_collapse_ms: u64,
    long_press_ms: u64,
}

fn chrome_state(app: &AppHandle, side: Side) -> ChromeState {
    // The strips overlay the primary window only (issue #7, gate
    // 2b), so their state is the primary profile's, addressed by
    // the primary label rather than a literal.
    let core = app.state::<AppCore>();
    let host_label = core.primary_label();
    let config = core.config_snapshot();
    let chrome = app.state::<ShellChrome>();
    let (can_go_back, can_go_forward) = navigation_state_for(app, &host_label);
    ChromeState {
        side: side.name(),
        expanded: chrome.expanded(side),
        left_mode: match config.compact_left_mode {
            CompactLeftMode::Expanded => "expanded",
            CompactLeftMode::Slim => "slim",
            CompactLeftMode::Hover => "hover",
        },
        right_pinned: config.compact_right_pinned,
        settings_enabled: config.command_palette_enabled,
        right_tab: match config.compact_right_tab {
            CompactRightTab::Shell => "shell",
            CompactRightTab::Window => "window",
        },
        can_go_back,
        can_go_forward,
        host: current_host(app, &host_label),
        // The rail lives in the left strip only. The right strip
        // gets an empty list and renders none of it.
        profiles: if side == Side::Left {
            let phase = core.phase_now();
            let active_live = !matches!(phase, Phase::Destroyed | Phase::Destroying)
                && app.get_webview_window(&host_label).is_some();
            rail_profiles(&core.registry_snapshot(), &config, active_live)
        } else {
            Vec::new()
        },
        accent: {
            let registry = core.registry_snapshot();
            profiles::active_profile(&registry)
                .and_then(|profile| profiles::normalize_accent(&profile.accent))
                .unwrap_or_else(|| crate::palette::ACCENT_CSS.to_string())
        },
        zoom_percent: zoom::percent(config.zoom_factor),
        memory: chrome
            .memory
            .lock()
            .ok()
            .and_then(|value| *value)
            .map(ram::format_mib),
        hover_expand_ms: HOVER_EXPAND_MS,
        hover_collapse_ms: HOVER_COLLAPSE_MS,
        long_press_ms: LONG_PRESS_MS,
    }
}

/// The host of the last completed muse.ai page, for the compact
/// address field. Origin only: the path can carry a chat identifier
/// and the chrome does not need it.
fn current_host(app: &AppHandle, host_label: &str) -> String {
    app.state::<AppCore>()
        .last_muse_url_for(host_label)
        .and_then(|text| text.parse::<Url>().ok())
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_else(|| "muse.ai".to_string())
}

fn state_script(app: &AppHandle, side: Side) -> String {
    let json = serde_json::to_string(&chrome_state(app, side))
        .unwrap_or_else(|_| "{\"side\":\"left\",\"expanded\":false}".to_string());
    format!("window.__RUSE_CHROME__ = {json};")
}

/// Whether the compact shell overlays apply to the window
/// addressed by a label. The strips are a single pair of overlay
/// windows parented to the primary window; a secondary profile
/// window gets no strips in this gate (issue #7, gate 2b), so
/// every overlay entry point checks this instead of assuming the
/// caller meant the primary window.
pub fn overlays_apply_to_host(is_primary: bool) -> bool {
    is_primary
}

/// Brings the overlays in line with the config and the primary
/// window. The strips and palette callers mean the primary window;
/// `sync_for` is the label-routed path.
pub fn sync(app: &AppHandle) {
    let host_label = app.state::<AppCore>().primary_label();
    sync_for(app, &host_label);
}

/// Brings the overlays in line with the config of the profile that
/// owns the host window addressed by `host_label`: created and
/// shown over a visible host while compact mode is on, hidden with
/// it, and closed outright when the mode is off so the stock shell
/// is what remains. A non-primary host is a no-op: the overlays
/// remain primary-only behaviour, and syncing a secondary window
/// must never create, move or close the primary window's strips.
/// Safe to call from window events; creation itself is deferred to
/// the main thread.
pub fn sync_for(app: &AppHandle, host_label: &str) {
    let Some(chrome) = app.try_state::<ShellChrome>() else {
        return;
    };
    let core = app.state::<AppCore>();
    if !overlays_apply_to_host(core.is_primary_label(host_label)) {
        return;
    }
    let Some(config) = core.config_snapshot_for_label(host_label) else {
        return;
    };
    if !config.experimental_compact_shell {
        close_overlays(app);
        return;
    }
    let Some(host) = app.get_webview_window(host_label) else {
        hide_overlays(app);
        return;
    };
    let phase = core.phase_now_for(host_label).unwrap_or(Phase::Destroyed);
    let visible = host.is_visible().unwrap_or(false) && !host.is_minimized().unwrap_or(false);
    if phase != Phase::Visible || !visible {
        hide_overlays(app);
        return;
    }
    if app.get_webview_window(LEFT_LABEL).is_none() || app.get_webview_window(RIGHT_LABEL).is_none()
    {
        if !chrome.creating.swap(true, Ordering::SeqCst) {
            let handle = app.clone();
            let host_label = host_label.to_string();
            let queued = app.run_on_main_thread(move || {
                create_overlays_for(&handle, &host_label);
                if let Some(chrome) = handle.try_state::<ShellChrome>() {
                    chrome.creating.store(false, Ordering::SeqCst);
                }
                sync_for(&handle, &host_label);
            });
            if let Err(error) = queued {
                chrome.creating.store(false, Ordering::SeqCst);
                log::warn!("could not queue compact shell creation: {error}");
            }
        }
        return;
    }
    place_overlays(app, host_label);
}

fn create_overlays_for(app: &AppHandle, host_label: &str) {
    if !overlays_apply_to_host(app.state::<AppCore>().is_primary_label(host_label)) {
        return;
    }
    let Some(host) = app.get_webview_window(host_label) else {
        return;
    };
    for side in [Side::Left, Side::Right] {
        if app.get_webview_window(side.label()).is_some() {
            continue;
        }
        if let Err(error) = create_overlay(app, &host, side) {
            log::warn!("could not create the {} shell strip: {error}", side.name());
        }
    }
}

fn create_overlay(app: &AppHandle, host: &WebviewWindow, side: Side) -> tauri::Result<()> {
    let handle = app.clone();
    let data_directory = app
        .path()
        .app_local_data_dir()?
        .join(format!("shell-chrome-webview2-{}", side.name()));
    let builder = WebviewWindowBuilder::new(
        app,
        side.label(),
        WebviewUrl::App("shell-chrome.html".into()),
    )
    .title("Ruse shell chrome")
    .inner_size(STRIP_WIDTH, 400.0)
    .decorations(false)
    .resizable(false)
    .skip_taskbar(true)
    .focused(false)
    .visible(false)
    .shadow(false)
    .parent(host)?
    .data_directory(data_directory)
    // The chrome is a static local page. It keeps its own small
    // profile and no GPU process; the page profile and its sign-in
    // are untouched.
    .additional_browser_args(
        "--disable-gpu --renderer-process-limit=1 \
         --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,\
         SpareRendererForSitePerProcess,BackForwardCache",
    )
    .disable_drag_drop_handler()
    .initialization_script(state_script(app, side))
    .on_navigation(move |url| {
        // The one bridge out of the chrome page: a fixed action name
        // or a validated parameterized request in a cancelled
        // navigation. Anything else the chrome page tries to reach
        // is refused, so it can never become a browser.
        if let Some(request) = parse_shell_url(url) {
            handle_shell_request(&handle, request);
        } else if !is_chrome_page(url) {
            log::info!("shell chrome navigation refused");
        }
        is_chrome_page(url)
    });
    let window = builder.build()?;
    install_keys(&window, app);
    log::info!("{} shell strip created", side.name());
    Ok(())
}

/// The chrome page itself, served from the app assets. The initial
/// load and nothing else may proceed.
fn is_chrome_page(url: &Url) -> bool {
    matches!(
        (url.scheme(), url.host_str()),
        ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost"))
    ) && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/shell-chrome.html"
}

fn place_overlays(app: &AppHandle, host_label: &str) {
    if !overlays_apply_to_host(app.state::<AppCore>().is_primary_label(host_label)) {
        return;
    }
    let Some(host) = app.get_webview_window(host_label) else {
        return;
    };
    let scale = host.scale_factor().unwrap_or(1.0);
    let Ok(position) = host.inner_position() else {
        return;
    };
    let Ok(size) = host.inner_size() else {
        return;
    };
    let position = position.to_logical::<f64>(scale);
    let size = size.to_logical::<f64>(scale);
    let chrome = app.state::<ShellChrome>();
    let (left, right) = overlay_rects(
        position.x,
        position.y,
        size.width,
        size.height,
        chrome.expanded(Side::Left),
        chrome.expanded(Side::Right),
    );
    for (side, rect) in [(Side::Left, left), (Side::Right, right)] {
        let Some(window) = app.get_webview_window(side.label()) else {
            continue;
        };
        if let Err(error) =
            window.set_position(Position::Logical(LogicalPosition::new(rect.x, rect.y)))
        {
            log::warn!("could not place the {} shell strip: {error}", side.name());
        }
        if let Err(error) =
            window.set_size(Size::Logical(LogicalSize::new(rect.width, rect.height)))
        {
            log::warn!("could not size the {} shell strip: {error}", side.name());
        }
        push_state(app, side, &window);
        if let Err(error) = window.show() {
            log::warn!("could not show the {} shell strip: {error}", side.name());
        }
    }
}

fn push_state(app: &AppHandle, side: Side, window: &WebviewWindow) {
    let script = format!(
        "{} window.__ruseChromeRender && window.__ruseChromeRender();",
        state_script(app, side)
    );
    if let Err(error) = window.eval(&script) {
        log::debug!("could not refresh the {} shell strip: {error}", side.name());
    }
}

pub fn hide_overlays(app: &AppHandle) {
    for side in [Side::Left, Side::Right] {
        if let Some(window) = app.get_webview_window(side.label()) {
            let _ = window.hide();
        }
    }
}

/// Closes both strips. Turning compact mode off lands here, and what
/// is left is the stock shell: one window, no overlay, no extra keys.
pub fn close_overlays(app: &AppHandle) {
    for side in [Side::Left, Side::Right] {
        if let Some(window) = app.get_webview_window(side.label()) {
            if let Err(error) = window.close() {
                log::warn!("could not close the {} shell strip: {error}", side.name());
                let _ = window.hide();
            }
        }
    }
}

/// Opens one account from the rail, or switches to it. The active
/// account never restarts: while its window is live this returns
/// focus, and once destroyed it summons and rebuilds through the
/// existing path. An inactive account goes through the same switch
/// as the tray menu and the palette, restart confirmation included.
/// The caller has already revalidated `id` against `registry`.
fn open_or_switch_profile(app: &AppHandle, id: &str, registry: &Registry) {
    if id == registry.active_id {
        let core = app.state::<AppCore>();
        let phase = core.phase_now();
        if matches!(phase, Phase::Destroyed | Phase::Destroying)
            || app.get_webview_window(&core.primary_label()).is_none()
        {
            windowing::summon(app);
        } else {
            focus_main(app);
        }
    } else {
        tray::switch_profile(app, id);
    }
}

/// Whether the active profile's window exists right now. Only the
/// active profile can be live in the restart based model.
fn active_window_live(app: &AppHandle) -> bool {
    let core = app.state::<AppCore>();
    let phase = core.phase_now();
    !matches!(phase, Phase::Destroyed | Phase::Destroying)
        && app.get_webview_window(&core.primary_label()).is_some()
}

/// Routes one bridge request. Fixed chrome actions run as before,
/// except the palette open and close names, which work in and out
/// of compact mode and so bypass the compact gate. Palette
/// activation is revalidated against a fresh catalog inside
/// `command_palette::activate`. Rail switches and rail menus are
/// revalidated against a fresh registry snapshot and gated on
/// compact mode, because the rail lives in the left strip. Rail
/// reorder is revalidated the same way and persisted through the
/// registry. Returns whether the request was handled.
pub fn handle_shell_request(app: &AppHandle, request: ShellRequest) -> bool {
    match request {
        ShellRequest::Chrome(Action::PaletteOpen) => {
            command_palette::toggle_from_shell(app);
            true
        }
        ShellRequest::Chrome(Action::SettingsOpen) => {
            command_palette::open_settings_from_shell(app);
            true
        }
        ShellRequest::Chrome(Action::PaletteClose) => {
            command_palette::close(app);
            true
        }
        ShellRequest::Chrome(action) => {
            handle_action(app, action);
            true
        }
        ShellRequest::PaletteActivate(entry_id) => command_palette::activate(app, &entry_id),
        ShellRequest::RailSwitch(id) => {
            // The rail exists only inside compact mode. With the
            // mode off this request is refused, so the stock shell
            // gains no new behaviour from the bridge form.
            let config = app.state::<AppCore>().config_snapshot();
            if !config.experimental_compact_shell {
                log::warn!("rail switch refused while compact mode is off");
                return false;
            }
            let registry = app.state::<AppCore>().registry_snapshot();
            if !validate_request(&ShellRequest::RailSwitch(id.clone()), &registry, &config) {
                log::warn!("shell request refused: it names nothing in the registry");
                return false;
            }
            open_or_switch_profile(app, &id, &registry);
            sync(app);
            true
        }
        ShellRequest::RailMenu(id) => {
            let config = app.state::<AppCore>().config_snapshot();
            if !config.experimental_compact_shell {
                log::warn!("rail menu refused while compact mode is off");
                return false;
            }
            let registry = app.state::<AppCore>().registry_snapshot();
            if !validate_request(&ShellRequest::RailMenu(id.clone()), &registry, &config) {
                log::warn!("shell request refused: it names nothing in the registry");
                return false;
            }
            show_profile_menu(app, &id);
            true
        }
        ShellRequest::RailReorder { id, index } => {
            let config = app.state::<AppCore>().config_snapshot();
            if !config.experimental_compact_shell {
                log::warn!("rail reorder refused while compact mode is off");
                return false;
            }
            let registry = app.state::<AppCore>().registry_snapshot();
            let request = ShellRequest::RailReorder {
                id: id.clone(),
                index,
            };
            if !validate_request(&request, &registry, &config) {
                log::warn!("shell request refused: it names nothing in the registry");
                // Re-render from the registry, so a drag the shell
                // refused never leaves the rail showing an order
                // that was not persisted.
                sync(app);
                return false;
            }
            reorder_profile(app, &id, index, &registry);
            true
        }
    }
}

/// Persists one rail reorder. Registry order is the single
/// source for the rail, the tray menu, the palette and
/// Ctrl+Shift+digit, so the refresh that follows moves every
/// surface together. The index is clamped inside
/// `profiles::reorder`. A failed save rolls the in-memory order
/// back to what is on disk and says so, rather than leaving the
/// rail showing an order that did not persist.
fn reorder_profile(app: &AppHandle, id: &str, index: usize, before: &Registry) {
    let core = app.state::<AppCore>();
    let (result, saved) = core.update_registry(|registry| profiles::reorder(registry, id, index));
    match (result, saved) {
        (Ok(()), Ok(())) => {
            log::info!("profile {id} moved to position {}", index + 1);
            tray::refresh_profiles_menu(app);
            sync(app);
        }
        (Err(error), _) => {
            log::warn!("rail reorder refused: {error}");
            sync(app);
        }
        (_, Err(error)) => {
            log::warn!("could not save the profile order: {error}");
            let restored = before.profiles.clone();
            let _ = core.update_registry(|registry| registry.profiles = restored);
            dialogs::tell(
                "Ruse profiles",
                &format!("The new profile order could not be saved: {error}"),
            );
            tray::refresh_profiles_menu(app);
            sync(app);
        }
    }
}

/// Runs one chrome action. Every action ends in a sync, so the
/// overlays, their state and the persisted config cannot drift apart.
pub fn handle_action(app: &AppHandle, action: Action) {
    let config = app.state::<AppCore>().config_snapshot();
    if !config.experimental_compact_shell {
        return;
    }
    run_action(app, action);
}

/// Runs one chrome action without the compact mode gate. The
/// command palette dispatches its navigation, zoom and pin rows
/// through here, because the palette works with compact mode off;
/// the strip actions keep the gate in `handle_action` above, so
/// exact stock restore for the strips is unchanged. Only actions
/// the palette catalog offers are ever passed in.
pub(crate) fn run_action(app: &AppHandle, action: Action) {
    let Some(chrome) = app.try_state::<ShellChrome>() else {
        return;
    };
    // Strip and palette actions act on the primary window, the
    // strips' host, addressed by its label (issue #7, gate 2b).
    let host_label = app.state::<AppCore>().primary_label();
    let config = app.state::<AppCore>().config_snapshot();
    // Set by the inspector toggle when focus must land in the strip
    // after the sync below re-renders it; focusing before the sync
    // would focus a button the render then destroys.
    let mut focus_inspector_after_sync = false;
    match action {
        Action::Back => page_navigate_for(app, &host_label, PageNav::Back),
        Action::Forward => page_navigate_for(app, &host_label, PageNav::Forward),
        Action::Reload => page_navigate_for(app, &host_label, PageNav::Reload),
        Action::Home => page_go_for(app, &host_label, START_URL),
        Action::ExpandLeft => chrome.set_expanded(Side::Left, true),
        Action::CollapseLeft => {
            if config.compact_left_mode != CompactLeftMode::Expanded {
                chrome.set_expanded(Side::Left, false);
            }
            focus_host(app, &host_label);
        }
        Action::ToggleLeft => {
            let was_expanded = chrome.expanded(Side::Left);
            let mode = left_mode_after_toggle(config.compact_left_mode, was_expanded);
            if mode != config.compact_left_mode {
                set_left_mode(app, mode);
            } else {
                chrome.set_expanded(Side::Left, !was_expanded);
            }
            if was_expanded {
                focus_host(app, &host_label);
            }
        }
        Action::PinLeft => {
            set_left_mode(app, pin_left_mode(config.compact_left_mode));
        }
        Action::ModeExpanded => set_left_mode(app, CompactLeftMode::Expanded),
        Action::ModeSlim => set_left_mode(app, CompactLeftMode::Slim),
        Action::ModeHover => set_left_mode(app, CompactLeftMode::Hover),
        Action::ExpandRight => chrome.set_expanded(Side::Right, true),
        Action::CollapseRight => {
            if !config.compact_right_pinned {
                chrome.set_expanded(Side::Right, false);
            }
            focus_host(app, &host_label);
        }
        Action::ToggleRight => {
            let strip_focused = app
                .get_webview_window(RIGHT_LABEL)
                .and_then(|window| window.is_focused().ok())
                .unwrap_or(false);
            match right_toggle(
                chrome.expanded(Side::Right),
                config.compact_right_pinned,
                strip_focused,
            ) {
                RightToggle::ExpandAndFocus => {
                    chrome.set_expanded(Side::Right, true);
                    focus_inspector_after_sync = true;
                }
                RightToggle::FocusInspector => {
                    focus_inspector_after_sync = true;
                }
                RightToggle::CollapseToHost => {
                    chrome.set_expanded(Side::Right, false);
                    focus_host(app, &host_label);
                }
                RightToggle::StayPinnedFocusHost => {
                    focus_host(app, &host_label);
                }
            }
        }
        Action::PinRight => {
            let pinned = !config.compact_right_pinned;
            windowing::change_config(app, |config| config.compact_right_pinned = pinned);
            chrome.set_expanded(Side::Right, pinned);
            log::info!("inspector pinned set to {pinned}");
        }
        Action::TabShell => set_right_tab(app, CompactRightTab::Shell),
        Action::TabWindow => set_right_tab(app, CompactRightTab::Window),
        Action::Screenshot => windowing::screenshot_to_clipboard(app),
        Action::Downloads => open_downloads_for(app, &host_label),
        Action::RefreshMemory => {
            let measured = ram::read_tree_private_working_set();
            if let Ok(mut memory) = chrome.memory.lock() {
                *memory = measured;
            }
        }
        Action::ZoomIn => {
            zoom::step_for(app, &host_label, true, "shell chrome");
        }
        Action::ZoomOut => {
            zoom::step_for(app, &host_label, false, "shell chrome");
        }
        Action::ZoomReset => {
            zoom::reset_for(app, &host_label, "shell chrome");
        }
        Action::CompactOff => set_compact_enabled(app, false),
        Action::MenuLeft => show_context_menu(app, Side::Left),
        Action::MenuRight => show_context_menu(app, Side::Right),
        Action::PaletteOpen => command_palette::toggle_from_shell(app),
        Action::SettingsOpen => command_palette::open_settings_from_shell(app),
        Action::PaletteClose => command_palette::close(app),
        // The rail plus button, through the same flow as the tray
        // menu and the context menu. The refresh that follows a
        // created profile re-renders the rail.
        Action::RailAdd => tray::new_profile_flow(app.clone()),
    }
    sync_for(app, &host_label);
    if focus_inspector_after_sync {
        focus_inspector(app);
    }
}

/// Moves keyboard focus into the inspector strip and onto its
/// toggle button, so arrows and Tab navigate the panel and Esc
/// dismisses it back to the chat. Runs after the sync render, so
/// the button it focuses is the live one. If the strip window does
/// not exist yet (creation is deferred to the main thread), this
/// is a no-op and the next toggle focuses it.
fn focus_inspector(app: &AppHandle) {
    let Some(window) = app.get_webview_window(RIGHT_LABEL) else {
        return;
    };
    let _ = window.set_focus();
    let _ = window.eval("window.__ruseChromeFocusToggle && window.__ruseChromeFocusToggle();");
}

fn set_left_mode(app: &AppHandle, mode: CompactLeftMode) {
    windowing::change_config(app, |config| config.compact_left_mode = mode);
    if let Some(chrome) = app.try_state::<ShellChrome>() {
        chrome.set_expanded(Side::Left, mode == CompactLeftMode::Expanded);
    }
    log::info!("compact left mode set to {mode:?}");
}

fn set_right_tab(app: &AppHandle, tab: CompactRightTab) {
    windowing::change_config(app, |config| config.compact_right_tab = tab);
}

/// The one switch. Off closes the strips and returns the stock shell;
/// the persisted panel choices are kept, so turning it back on in the
/// config file restores the chrome as it was left.
pub fn set_compact_enabled(app: &AppHandle, enabled: bool) {
    windowing::change_config(app, |config| config.experimental_compact_shell = enabled);
    log::info!("experimental compact shell set to {enabled}");
    if enabled {
        if let Some(chrome) = app.try_state::<ShellChrome>() {
            let config = app.state::<AppCore>().config_snapshot();
            chrome.set_expanded(
                Side::Left,
                config.compact_left_mode == CompactLeftMode::Expanded,
            );
            chrome.set_expanded(Side::Right, config.compact_right_pinned);
        }
    }
    sync(app);
    // Every path that changes compact mode lands here, so the
    // tray checkmark cannot drift from the configured state.
    tray::sync_compact_shell(app, enabled);
    if !enabled {
        focus_main(app);
    }
}

/// Focuses the window addressed by `label`.
pub(crate) fn focus_host(app: &AppHandle, label: &str) {
    if let Some(window) = app.get_webview_window(label) {
        let _ = window.set_focus();
    }
}

/// Focuses the primary window. The palette's focus return and the
/// compact-off path mean the primary window; `focus_host` is the
/// label-routed path.
pub(crate) fn focus_main(app: &AppHandle) {
    let label = app.state::<AppCore>().primary_label();
    focus_host(app, &label);
}

/// Opens the downloads folder for the window addressed by `label`.
/// The folder itself is shared by every profile; the label check
/// keeps a stale or unknown address from opening anything, and the
/// routing stays explicit for the per-window callers.
fn open_downloads_for(app: &AppHandle, label: &str) {
    let core = app.state::<AppCore>();
    if !core.has_slot_for_label(label) {
        return;
    }
    let dir = core.downloads_dir.clone();
    let target = dir.to_string_lossy().to_string();
    if let Err(error) = tauri_plugin_opener::OpenerExt::opener(app).open_path(target, None::<&str>)
    {
        log::warn!("could not open downloads folder: {error}");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageNav {
    Back,
    Forward,
    Reload,
}

/// Back, forward and reload go through the WebView2 core of the
/// window addressed by `label`, the same surface the other shell
/// hooks use. No script runs in the page, and focus returns to
/// that window, never to the primary by default.
fn page_navigate_for(app: &AppHandle, label: &str, nav: PageNav) {
    let Some(window) = app.get_webview_window(label) else {
        return;
    };
    let result = window.with_webview(move |platform| {
        let controller = platform.controller();
        let core = match unsafe { controller.CoreWebView2() } {
            Ok(core) => core,
            Err(error) => {
                log::warn!("page navigation skipped, no core webview: {error}");
                return;
            }
        };
        let outcome = unsafe {
            match nav {
                PageNav::Back => core.GoBack(),
                PageNav::Forward => core.GoForward(),
                PageNav::Reload => core.Reload(),
            }
        };
        if let Err(error) = outcome {
            log::warn!("page navigation {nav:?} failed: {error}");
        }
    });
    if let Err(error) = result {
        log::warn!("could not reach the webview to navigate: {error}");
    }
    focus_host(app, label);
}

/// Whether back and forward have anywhere to go in the window
/// addressed by `label`, read from its core so the strip buttons
/// disable honestly instead of guessing.
pub(crate) fn navigation_state_for(app: &AppHandle, label: &str) -> (bool, bool) {
    let Some(window) = app.get_webview_window(label) else {
        return (false, false);
    };
    let state = std::sync::Arc::new(Mutex::new((false, false)));
    let sink = state.clone();
    let result = window.with_webview(move |platform| {
        let controller = platform.controller();
        if let Ok(core) = unsafe { controller.CoreWebView2() } {
            let mut back = windows::core::BOOL(0);
            let mut forward = windows::core::BOOL(0);
            unsafe {
                let _ = core.CanGoBack(&mut back);
                let _ = core.CanGoForward(&mut forward);
            }
            if let Ok(mut value) = sink.lock() {
                *value = (back.as_bool(), forward.as_bool());
            }
        }
    });
    if result.is_err() {
        return (false, false);
    }
    state.lock().map(|value| *value).unwrap_or((false, false))
}

/// The primary window's navigation state, for the command palette,
/// which overlays the primary window; see `navigation_state_for`.
pub(crate) fn navigation_state(app: &AppHandle) -> (bool, bool) {
    let label = app.state::<AppCore>().primary_label();
    navigation_state_for(app, &label)
}

/// Navigates the window addressed by `label` to `url` and returns
/// focus to that window.
fn page_go_for(app: &AppHandle, label: &str, url: &str) {
    let Some(window) = app.get_webview_window(label) else {
        return;
    };
    match url.parse::<Url>() {
        Ok(url) => {
            if let Err(error) = window.navigate(url) {
                log::warn!("could not navigate the page home: {error}");
            }
        }
        Err(error) => log::warn!("the start url did not parse: {error}"),
    }
    focus_host(app, label);
}

/// Right-click and long-press land here (issue 36). The menu is built
/// fresh from the config so its check marks are current, kept alive
/// in state while shown, and dispatched by id through the app menu
/// handler in main.rs.
fn show_context_menu(app: &AppHandle, side: Side) {
    let Some(window) = app.get_webview_window(side.label()) else {
        return;
    };
    let config = app.state::<AppCore>().config_snapshot();
    let registry = app.state::<AppCore>().registry_snapshot();
    let specs = context_menu(&config);
    let mut items: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::new();
    for spec in &specs {
        if spec.id == "shell-switch-account" {
            // One checked row per profile, active named in words. The
            // submenu title carries the restart warning, so no row
            // implies the switch is instant.
            let mut submenu = SubmenuBuilder::new(app, spec.label);
            let mut failed = false;
            for (index, profile) in registry.profiles.iter().enumerate() {
                // The profile name is user text, so its ampersands
                // are escaped before the label reaches the native
                // menu. The leading position digit doubles as the
                // access key for the first nine rows, the same
                // digit Ctrl+Shift+digit switches by; past nine
                // there is no single digit to offer.
                let label = escape_menu_text(&profiles::switcher_label(
                    profile,
                    &registry.active_id,
                    index + 1,
                ));
                let label = if index < 9 {
                    format!("&{label}")
                } else {
                    label
                };
                match CheckMenuItem::with_id(
                    app,
                    format!("{SWITCH_PROFILE_PREFIX}{}", profile.id),
                    &label,
                    true,
                    profile.id == registry.active_id,
                    None::<&str>,
                ) {
                    Ok(item) => submenu = submenu.item(&item),
                    Err(error) => {
                        log::warn!("could not build a switch account row: {error}");
                        failed = true;
                        break;
                    }
                }
            }
            if failed {
                return;
            }
            match submenu.build() {
                Ok(submenu) => items.push(Box::new(submenu)),
                Err(error) => {
                    log::warn!("could not build the switch account menu: {error}");
                    return;
                }
            }
            continue;
        }
        let built: tauri::Result<Box<dyn IsMenuItem<Wry>>> = match spec.checked {
            Some(checked) => {
                CheckMenuItem::with_id(app, spec.id, spec.label, true, checked, None::<&str>)
                    .map(|item| Box::new(item) as Box<dyn IsMenuItem<Wry>>)
            }
            None => MenuItem::with_id(app, spec.id, spec.label, true, None::<&str>)
                .map(|item| Box::new(item) as Box<dyn IsMenuItem<Wry>>),
        };
        match built {
            Ok(item) => items.push(item),
            Err(error) => {
                log::warn!("could not build context menu row {}: {error}", spec.id);
                return;
            }
        }
    }
    // A separator before the mode switch at the bottom, so turning
    // the whole chrome off never sits against a navigation row.
    match PredefinedMenuItem::separator(app) {
        Ok(separator) => {
            let last = items.pop();
            items.push(Box::new(separator));
            if let Some(last) = last {
                items.push(last);
            }
        }
        Err(error) => log::warn!("could not build context menu separator: {error}"),
    }
    popup_menu_items(app, &window, items, "shell context menu");
}

/// Builds one native menu from its rows, keeps it alive in state
/// while shown (dropping it early can dismiss it before a row is
/// picked) and pops it up on its strip window.
fn popup_menu_items(
    app: &AppHandle,
    window: &WebviewWindow,
    items: Vec<Box<dyn IsMenuItem<Wry>>>,
    name: &str,
) {
    let refs: Vec<&dyn IsMenuItem<Wry>> = items.iter().map(|item| item.as_ref()).collect();
    let menu = match MenuBuilder::new(app).items(&refs).build() {
        Ok(menu) => menu,
        Err(error) => {
            log::warn!("could not build the {name}: {error}");
            return;
        }
    };
    if let Some(chrome) = app.try_state::<ShellChrome>() {
        if let Ok(mut held) = chrome.menu.lock() {
            *held = Some(menu.clone());
        }
    }
    if let Err(error) = window.popup_menu(&menu) {
        log::warn!("could not show the {name}: {error}");
    }
}

/// Menu id prefixes for one account rail row. The profile id
/// follows the prefix, and dispatch revalidates it against the
/// registry, so a row can only ever act on a profile that exists.
pub const RAIL_OPEN_PREFIX: &str = "rail-open:";
pub const RAIL_OPEN_NEW_PREFIX: &str = "rail-open-new:";
pub const RAIL_RENAME_PREFIX: &str = "rail-rename:";
pub const RAIL_ACCENT_PREFIX: &str = "rail-accent:";
pub const RAIL_ACCENT_CUSTOM_PREFIX: &str = "rail-accent-custom:";
pub const RAIL_QUIET_PREFIX: &str = "rail-quiet:";
pub const RAIL_DESTROY_PREFIX: &str = "rail-destroy:";
pub const RAIL_DELETE_PREFIX: &str = "rail-delete:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileMenuRowKind {
    Item,
    Check(bool),
    /// The accent presets, checked against the profile's colour,
    /// plus a custom hex row. Built as a submenu; the row id and
    /// label here name the submenu itself.
    AccentSubmenu,
    Separator,
}

/// One row of an account's rail menu (issues 24 and 36).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileMenuRow {
    pub id: String,
    pub label: String,
    pub enabled: bool,
    pub kind: ProfileMenuRowKind,
}

/// The menu for one rail account: contextual, at most 9 rows, and
/// every row acts on that account. Rows the shell cannot honour
/// are absent rather than decorative. A non-active profile also
/// gets an open in new window row, dispatched through the tray
/// flow so the memory guard and the parallel windows switch
/// decide whether anything opens. There is no quiet or destroy
/// row for an inactive profile, because only the active profile
/// has a loaded config or a window.
/// Delete sits alone below a separator and is disabled, with the
/// reason in the label, for the active and default profiles,
/// which `profiles::delete` refuses. An unknown id gets no menu.
/// Every row carries an access key unique within its variant of
/// the menu, and the profile name is escaped, so type-ahead works
/// and a name containing `&` cannot steal a key.
pub fn profile_menu(
    registry: &Registry,
    config: &Config,
    profile_id: &str,
    active_live: bool,
) -> Vec<ProfileMenuRow> {
    let Some(profile) = registry
        .profiles
        .iter()
        .find(|profile| profile.id == profile_id)
    else {
        return Vec::new();
    };
    let active = profile.id == registry.active_id;
    let row = |id: String, label: String, enabled: bool, kind: ProfileMenuRowKind| ProfileMenuRow {
        id,
        label,
        enabled,
        kind,
    };
    let mut rows = vec![
        row(
            format!("{RAIL_OPEN_PREFIX}{}", profile.id),
            if active && active_live {
                format!("&Open {}", escape_menu_text(&profile.name))
            } else if active {
                "R&eopen window".to_string()
            } else {
                format!(
                    "&Switch to {} (restarts Ruse)",
                    escape_menu_text(&profile.name)
                )
            },
            true,
            ProfileMenuRowKind::Item,
        ),
        row(
            format!("{RAIL_RENAME_PREFIX}{}", profile.id),
            "&Rename profile\u{2026}".to_string(),
            true,
            ProfileMenuRowKind::Item,
        ),
        row(
            format!("{RAIL_ACCENT_PREFIX}{}", profile.id),
            "&Accent colour".to_string(),
            true,
            ProfileMenuRowKind::AccentSubmenu,
        ),
    ];
    if !active {
        // The same admission and experimental switch as the tray
        // row: while parallel windows are off the pick explains
        // the refusal instead of opening anything.
        rows.insert(
            1,
            row(
                format!("{RAIL_OPEN_NEW_PREFIX}{}", profile.id),
                "Open in new &window".to_string(),
                true,
                ProfileMenuRowKind::Item,
            ),
        );
    }
    if active {
        // Quiet notifications is a per-profile setting, and only
        // the active profile's config is loaded, so the row exists
        // only there and toggles through the tray handler.
        rows.push(row(
            format!("{RAIL_QUIET_PREFIX}{}", profile.id),
            "&Quiet notifications (this profile)".to_string(),
            true,
            ProfileMenuRowKind::Check(config.notifications_quiet),
        ));
        if active_live {
            // The same gate as the tray Destroy now row: greyed
            // out while destroy is disabled, with the reason said.
            // `windowing::destroy_now` checks again at dispatch.
            rows.push(row(
                format!("{RAIL_DESTROY_PREFIX}{}", profile.id),
                if config.destroy_enabled {
                    "&Destroy window now".to_string()
                } else {
                    "&Destroy window now (enable destroy first)".to_string()
                },
                config.destroy_enabled,
                ProfileMenuRowKind::Item,
            ));
        }
    }
    rows.push(row(
        String::new(),
        String::new(),
        false,
        ProfileMenuRowKind::Separator,
    ));
    let delete_refusal = if profile.id == profiles::DEFAULT_ID {
        Some("default profile")
    } else if active {
        Some("active profile")
    } else {
        None
    };
    rows.push(row(
        format!("{RAIL_DELETE_PREFIX}{}", profile.id),
        // The access key is L, not D: Destroy owns D in the
        // variant where both rows exist.
        match delete_refusal {
            Some(reason) => format!("De&lete profile ({reason})"),
            None => "De&lete profile\u{2026}".to_string(),
        },
        delete_refusal.is_none(),
        ProfileMenuRowKind::Item,
    ));
    rows
}

/// One accent preset row label, with its access key. Orchid and
/// Orange share a first letter, so Orange takes its last letter
/// and every preset keeps a unique key in the submenu.
fn accent_preset_label(name: &str, preset: &str) -> String {
    match name {
        "Orange" => format!("Orang&e {preset}"),
        _ => format!("&{name} {preset}"),
    }
}

/// Right-click, long-press and Shift+F10 on a rail button land
/// here. The menu is built fresh from the registry and config so
/// its check marks and refusals are current, kept alive in state
/// while shown, and dispatched by id through the app menu
/// handler in main.rs, like the strip context menu.
fn show_profile_menu(app: &AppHandle, profile_id: &str) {
    let Some(window) = app.get_webview_window(LEFT_LABEL) else {
        return;
    };
    let config = app.state::<AppCore>().config_snapshot();
    let registry = app.state::<AppCore>().registry_snapshot();
    let rows = profile_menu(&registry, &config, profile_id, active_window_live(app));
    if rows.is_empty() {
        return;
    }
    let current_accent = registry
        .profiles
        .iter()
        .find(|profile| profile.id == profile_id)
        .and_then(|profile| profiles::normalize_accent(&profile.accent));
    let mut items: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::new();
    for spec in &rows {
        let built: tauri::Result<Box<dyn IsMenuItem<Wry>>> = match &spec.kind {
            ProfileMenuRowKind::Item => {
                MenuItem::with_id(app, &spec.id, &spec.label, spec.enabled, None::<&str>)
                    .map(|item| Box::new(item) as Box<dyn IsMenuItem<Wry>>)
            }
            ProfileMenuRowKind::Check(checked) => CheckMenuItem::with_id(
                app,
                &spec.id,
                &spec.label,
                spec.enabled,
                *checked,
                None::<&str>,
            )
            .map(|item| Box::new(item) as Box<dyn IsMenuItem<Wry>>),
            ProfileMenuRowKind::Separator => PredefinedMenuItem::separator(app)
                .map(|item| Box::new(item) as Box<dyn IsMenuItem<Wry>>),
            ProfileMenuRowKind::AccentSubmenu => {
                let mut submenu = SubmenuBuilder::new(app, &spec.label);
                let mut accent_items: Vec<CheckMenuItem<Wry>> = Vec::new();
                let mut failed = false;
                for (index, (preset, name)) in profiles::ACCENT_PRESETS
                    .iter()
                    .zip(profiles::ACCENT_PRESET_NAMES.iter())
                    .enumerate()
                {
                    match CheckMenuItem::with_id(
                        app,
                        format!("{RAIL_ACCENT_PREFIX}{profile_id}:{index}"),
                        accent_preset_label(name, preset),
                        true,
                        current_accent.as_deref() == Some(*preset),
                        None::<&str>,
                    ) {
                        Ok(item) => {
                            submenu = submenu.item(&item);
                            accent_items.push(item);
                        }
                        Err(error) => {
                            log::warn!("could not build an accent row: {error}");
                            failed = true;
                            break;
                        }
                    }
                }
                if failed {
                    return;
                }
                let separator = match PredefinedMenuItem::separator(app) {
                    Ok(separator) => separator,
                    Err(error) => {
                        log::warn!("could not build the accent separator: {error}");
                        return;
                    }
                };
                let custom = match MenuItem::with_id(
                    app,
                    format!("{RAIL_ACCENT_CUSTOM_PREFIX}{profile_id}"),
                    "&Custom hex\u{2026}",
                    true,
                    None::<&str>,
                ) {
                    Ok(item) => item,
                    Err(error) => {
                        log::warn!("could not build the custom accent row: {error}");
                        return;
                    }
                };
                submenu
                    .item(&separator)
                    .item(&custom)
                    .build()
                    .map(|item| Box::new(item) as Box<dyn IsMenuItem<Wry>>)
            }
        };
        match built {
            Ok(item) => items.push(item),
            Err(error) => {
                log::warn!("could not build profile menu row {}: {error}", spec.id);
                return;
            }
        }
    }
    popup_menu_items(app, &window, items, "profile menu");
}

/// One parsed profile menu pick: the action name, the profile id
/// it names, and the accent preset index where one applies.
/// Anything else returns `None`; profile ids are slugs and never
/// contain a colon, so the split is unambiguous.
fn parse_profile_menu_id(id: &str) -> Option<(&'static str, &str, Option<usize>)> {
    for (prefix, action) in [
        (RAIL_OPEN_PREFIX, "open"),
        (RAIL_OPEN_NEW_PREFIX, "open-new"),
        (RAIL_RENAME_PREFIX, "rename"),
        (RAIL_ACCENT_CUSTOM_PREFIX, "accent-custom"),
        (RAIL_QUIET_PREFIX, "quiet"),
        (RAIL_DESTROY_PREFIX, "destroy"),
        (RAIL_DELETE_PREFIX, "delete"),
    ] {
        if let Some(profile_id) = id.strip_prefix(prefix) {
            return is_slug_id(profile_id).then_some((action, profile_id, None));
        }
    }
    let rest = id.strip_prefix(RAIL_ACCENT_PREFIX)?;
    let (profile_id, index) = rest.rsplit_once(':')?;
    if !is_slug_id(profile_id) {
        return None;
    }
    let index = parse_index(index)?;
    (index < profiles::ACCENT_PRESETS.len()).then_some(("accent", profile_id, Some(index)))
}

/// Dispatches one profile menu pick. The id is revalidated
/// against a fresh registry snapshot and the compact gate, and
/// each action rechecks its own protection, so a stale menu
/// cannot open, rename, recolour, quiet, destroy or delete a profile
/// the menu would no longer offer that row for. The flows
/// themselves are the tray flows, shared rather than copied.
fn on_profile_menu_event(app: &AppHandle, id: &str) {
    let Some((action, profile_id, accent_index)) = parse_profile_menu_id(id) else {
        log::warn!("profile menu id refused: {id}");
        return;
    };
    let config = app.state::<AppCore>().config_snapshot();
    if !config.experimental_compact_shell {
        log::warn!("profile menu pick refused while compact mode is off");
        return;
    }
    let registry = app.state::<AppCore>().registry_snapshot();
    if !registry
        .profiles
        .iter()
        .any(|profile| profile.id == profile_id)
    {
        log::warn!("profile menu pick refused: it names nothing in the registry");
        return;
    }
    let active = profile_id == registry.active_id;
    match action {
        "open" => {
            open_or_switch_profile(app, profile_id, &registry);
            sync(app);
        }
        "open-new" => {
            // Offered only for a non-active profile. If the pick
            // is stale and that profile became active meanwhile,
            // refuse rather than open a second window for it;
            // the tray flow revalidates the id and applies the
            // memory guard and parallel windows switch.
            if !active {
                tray::open_profile_in_new_window(app, profile_id);
                sync(app);
            }
        }
        "rename" => tray::rename_profile_flow(app.clone(), profile_id.to_string()),
        "accent" => {
            if let Some(preset) = accent_index.and_then(|index| profiles::ACCENT_PRESETS.get(index))
            {
                tray::set_profile_accent(app, profile_id, preset);
            }
        }
        "accent-custom" => tray::custom_accent_flow(app.clone(), profile_id.to_string()),
        "quiet" => {
            // Only the active profile's config is loaded. The
            // toggle itself is the tray handler, so the tray
            // check mark and the config cannot drift from here.
            if active {
                tray::on_menu(app, "notifications-quiet");
            }
        }
        "destroy" => {
            if active && active_window_live(app) {
                windowing::destroy_now(app);
                sync(app);
            }
        }
        "delete" => {
            // The same protections as the tray menu and
            // `profiles::delete`, checked again here; the flow
            // confirms in plain language before anything goes.
            if !active && profile_id != profiles::DEFAULT_ID {
                tray::delete_profile_flow(app.clone(), profile_id.to_string());
            }
        }
        _ => {}
    }
}

/// Context menu picks arrive through the app level menu handler.
/// Ids are prefixed so tray rows, which share that handler, are
/// never mistaken for chrome actions.
pub fn on_menu_event(app: &AppHandle, id: &str) {
    if id.starts_with("rail-") {
        on_profile_menu_event(app, id);
        return;
    }
    if let Some(profile_id) = id.strip_prefix(SWITCH_PROFILE_PREFIX) {
        tray::switch_profile(app, profile_id);
        return;
    }
    if id == "shell-add-account" {
        tray::new_profile_flow(app.clone());
        return;
    }
    let action = match id {
        "shell-reload" => Action::Reload,
        "shell-home" => Action::Home,
        "shell-pin-left" => Action::PinLeft,
        "shell-pin-right" => Action::PinRight,
        "shell-screenshot" => Action::Screenshot,
        "shell-compact-off" => Action::CompactOff,
        _ => return,
    };
    handle_action(app, action);
}

/// Installs the compact shell keys on the page controller, beside the
/// zoom keys. The handler checks the config first: with compact mode
/// off it marks nothing handled and the page keeps every key. The
/// strips overlay the primary window only (issue #7, gate 2b), so
/// on any other window the keys are never claimed and that page
/// keeps them; the config read is the pressed window's own.
pub fn install_keys(window: &WebviewWindow, app: &AppHandle) {
    let handle = app.clone();
    let label = window.label().to_string();
    crate::webview_windows::install_key_handler(window, "compact shell", move |press| {
        let core = handle.state::<AppCore>();
        let enabled = overlays_apply_to_host(core.is_primary_label(&label))
            && core
                .config_snapshot_for_label(&label)
                .is_some_and(|config| config.experimental_compact_shell);
        let Some(command) = key_command(
            press.virtual_key,
            press.ctrl,
            press.shift,
            press.alt,
            enabled,
        ) else {
            return false;
        };
        match command {
            KeyCommand::ToggleLeft => handle_action(&handle, Action::ToggleLeft),
            KeyCommand::ToggleRight => handle_action(&handle, Action::ToggleRight),
            KeyCommand::CompactOff => handle_action(&handle, Action::CompactOff),
        }
        true
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlays_apply_to_the_primary_host_only() {
        assert!(overlays_apply_to_host(true));
        assert!(!overlays_apply_to_host(false));
    }

    #[test]
    fn slim_strips_are_finger_sized_and_hug_the_edges() {
        let (left, right) = overlay_rects(100.0, 50.0, 1400.0, 900.0, false, false);
        assert_eq!(left.width, STRIP_WIDTH);
        assert!(left.width >= 44.0, "touch target floor");
        assert_eq!(left.x, 100.0);
        assert_eq!(right.x + right.width, 1500.0);
        assert_eq!(left.height, 900.0);
        assert_eq!(right.height, 900.0);
    }

    #[test]
    fn an_expanded_panel_never_covers_the_opposite_strip() {
        let (left, right) = overlay_rects(0.0, 0.0, 1400.0, 900.0, true, false);
        assert_eq!(left.width, EXPANDED_WIDTH);
        assert_eq!(right.width, STRIP_WIDTH);
        assert!(left.x + left.width < right.x);
    }

    #[test]
    fn both_panels_expanded_share_the_minimum_window() {
        // 200 by 120 is the floor the shell promises. Both panels
        // expanded there must still leave each strip reachable and
        // must not overlap into one unreadable slab.
        let (left, right) = overlay_rects(0.0, 0.0, 200.0, 120.0, true, true);
        assert_eq!(left.width, 100.0);
        assert_eq!(right.width, 100.0);
        assert_eq!(left.x + left.width, right.x);
        let (left, right) = overlay_rects(0.0, 0.0, 200.0, 120.0, true, false);
        assert_eq!(left.width, 156.0);
        assert_eq!(right.x, 156.0);
        assert_eq!(right.width, STRIP_WIDTH);
    }

    #[test]
    fn only_fixed_action_names_parse() {
        let url: Url = "ruse-shell://action/pin-left".parse().expect("url");
        assert_eq!(
            parse_shell_url(&url),
            Some(ShellRequest::Chrome(Action::PinLeft))
        );
        for text in [
            "ruse-shell://action/../../config",
            "ruse-shell://action/run-anything",
            "ruse-shell://other/back",
            "https://muse.ai/",
            "file:///etc/passwd",
            // A fixed name takes no parameter, and no decoration.
            "ruse-shell://action/back/extra",
            "ruse-shell://action/back?next=home",
            "ruse-shell://action/back#home",
            "ruse-shell://action/back/",
            "ruse-shell://user@action/back",
            "ruse-shell://action:80/back",
        ] {
            let url: Url = text.parse().expect("url");
            assert_eq!(parse_shell_url(&url), None, "{text}");
        }
    }

    #[test]
    fn parameterized_palette_and_rail_forms_parse() {
        let cases = [
            (
                "ruse-shell://action/palette-activate/profile:work-2",
                ShellRequest::PaletteActivate("profile:work-2".to_string()),
            ),
            (
                "ruse-shell://action/palette-activate/action:zoom-in",
                ShellRequest::PaletteActivate("action:zoom-in".to_string()),
            ),
            (
                "ruse-shell://action/palette-activate/setting:always-on-top",
                ShellRequest::PaletteActivate("setting:always-on-top".to_string()),
            ),
            (
                "ruse-shell://action/rail-switch/default",
                ShellRequest::RailSwitch("default".to_string()),
            ),
            (
                "ruse-shell://action/rail-menu/work-2",
                ShellRequest::RailMenu("work-2".to_string()),
            ),
            (
                "ruse-shell://action/rail-reorder/work/0",
                ShellRequest::RailReorder {
                    id: "work".to_string(),
                    index: 0,
                },
            ),
            (
                "ruse-shell://action/rail-reorder/work-2/12",
                ShellRequest::RailReorder {
                    id: "work-2".to_string(),
                    index: 12,
                },
            ),
        ];
        for (text, expected) in cases {
            let url: Url = text.parse().expect("url");
            assert_eq!(parse_shell_url(&url), Some(expected), "{text}");
        }
    }

    #[test]
    fn malformed_parameterized_forms_are_refused() {
        let mut cases = vec![
            // Missing, empty and extra segments.
            "ruse-shell://action/palette-activate",
            "ruse-shell://action/palette-activate/",
            "ruse-shell://action/rail-switch",
            "ruse-shell://action/rail-switch/",
            "ruse-shell://action/rail-switch/work/extra",
            "ruse-shell://action/rail-menu",
            "ruse-shell://action/rail-menu/",
            "ruse-shell://action/rail-menu/work/extra",
            "ruse-shell://action/rail-menu/%64efault",
            "ruse-shell://action/rail-menu/Work",
            "ruse-shell://action/rail-reorder/work",
            "ruse-shell://action/rail-reorder/work/1/extra",
            // Traversal and percent-encoding are refused, not decoded.
            "ruse-shell://action/rail-switch/..",
            "ruse-shell://action/rail-switch/%2e%2e",
            "ruse-shell://action/rail-switch/%64efault",
            "ruse-shell://action/palette-activate/profile%3Awork",
            "ruse-shell://action/rail-switch/work%2f..%2fconfig",
            // Ids keep the slug charset the registry allocates.
            "ruse-shell://action/rail-switch/Work",
            "ruse-shell://action/rail-switch/work_profile",
            "ruse-shell://action/rail-switch/-work",
            "ruse-shell://action/rail-switch/work-",
            "ruse-shell://action/rail-switch/work--profile",
            "ruse-shell://action/rail-switch/work.profile",
            // Entry ids keep their closed kind set.
            "ruse-shell://action/palette-activate/chat:recent",
            "ruse-shell://action/palette-activate/work",
            "ruse-shell://action/palette-activate/profile:",
            "ruse-shell://action/palette-activate/profile:Work",
            "ruse-shell://action/palette-activate/profile:work:extra",
            // Indices are plain decimal, nothing else.
            "ruse-shell://action/rail-reorder/work/-1",
            "ruse-shell://action/rail-reorder/work/+1",
            "ruse-shell://action/rail-reorder/work/01",
            "ruse-shell://action/rail-reorder/work/1.5",
            "ruse-shell://action/rail-reorder/work/first",
            "ruse-shell://action/rail-reorder/work/99999999999999999999999999",
            // No decoration on a parameterized form either.
            "ruse-shell://action/rail-switch/work?confirm=no",
            "ruse-shell://action/rail-switch/work#top",
        ];
        let long_id_case = format!("ruse-shell://action/rail-switch/{}", "a".repeat(49));
        cases.push(&long_id_case);
        for text in cases {
            let url: Url = text.parse().expect("url");
            assert_eq!(parse_shell_url(&url), None, "{text}");
        }
    }

    #[test]
    fn dispatch_revalidates_ids_against_the_registry() {
        let registry = Registry {
            version: 1,
            active_id: "default".to_string(),
            profiles: vec![
                crate::profiles::Profile {
                    id: "default".to_string(),
                    ..crate::profiles::Profile::default()
                },
                crate::profiles::Profile {
                    id: "work".to_string(),
                    name: "Work".to_string(),
                    ..crate::profiles::Profile::default()
                },
            ],
        };
        let config = Config::default();
        // Fixed actions need no registry entry.
        assert!(validate_request(
            &ShellRequest::Chrome(Action::Back),
            &registry,
            &config
        ));
        // Ids that exist right now pass; ids that do not, however
        // well shaped, are refused at dispatch.
        assert!(validate_request(
            &ShellRequest::RailSwitch("work".to_string()),
            &registry,
            &config
        ));
        assert!(!validate_request(
            &ShellRequest::RailSwitch("gone".to_string()),
            &registry,
            &config
        ));
        assert!(validate_request(
            &ShellRequest::RailMenu("work".to_string()),
            &registry,
            &config
        ));
        assert!(!validate_request(
            &ShellRequest::RailMenu("gone".to_string()),
            &registry,
            &config
        ));
        assert!(validate_request(
            &ShellRequest::RailReorder {
                id: "default".to_string(),
                index: 1,
            },
            &registry,
            &config
        ));
        assert!(!validate_request(
            &ShellRequest::RailReorder {
                id: "gone".to_string(),
                index: 0,
            },
            &registry,
            &config
        ));
        // Palette entries vouch through a freshly built catalog:
        // profile, action and setting rows the shell offers right
        // now pass, and anything else is refused.
        assert!(validate_request(
            &ShellRequest::PaletteActivate("profile:work".to_string()),
            &registry,
            &config
        ));
        assert!(!validate_request(
            &ShellRequest::PaletteActivate("profile:gone".to_string()),
            &registry,
            &config
        ));
        assert!(validate_request(
            &ShellRequest::PaletteActivate("action:zoom-in".to_string()),
            &registry,
            &config
        ));
        assert!(validate_request(
            &ShellRequest::PaletteActivate("setting:always-on-top".to_string()),
            &registry,
            &config
        ));
        // An entry the catalog is not offering is refused, even
        // though it is well shaped: pin rows need compact mode,
        // and no chat row exists to activate.
        assert!(!validate_request(
            &ShellRequest::PaletteActivate("action:pin-left".to_string()),
            &registry,
            &config
        ));
        assert!(!validate_request(
            &ShellRequest::PaletteActivate("action:new-side-chat".to_string()),
            &registry,
            &config
        ));
    }

    fn rail_registry() -> Registry {
        Registry {
            version: 1,
            active_id: "default".to_string(),
            profiles: vec![
                crate::profiles::Profile {
                    id: "default".to_string(),
                    name: "Default".to_string(),
                    accent: "not a colour".to_string(),
                    ..crate::profiles::Profile::default()
                },
                crate::profiles::Profile {
                    id: "work".to_string(),
                    name: "Work Account".to_string(),
                    accent: "#FFD93D".to_string(),
                    ..crate::profiles::Profile::default()
                },
            ],
        }
    }

    #[test]
    fn rail_payload_states_are_honest() {
        let registry = rail_registry();
        let config = Config::default();
        // Active and live: only the active profile claims it.
        let rail = rail_profiles(&registry, &config, true);
        assert_eq!(rail.len(), 2);
        assert!(rail[0].active && rail[0].live);
        assert_eq!(rail[0].state_label, "Active");
        assert!(!rail[1].active && !rail[1].live);
        assert_eq!(rail[1].state_label, "Switching restarts Ruse");
        // Active and destroyed says so; inactive never turns live.
        let rail = rail_profiles(&registry, &config, false);
        assert!(rail[0].active && !rail[0].live);
        assert_eq!(rail[0].state_label, "Active, window destroyed");
        assert!(!rail[1].live);
        // Initials, validated accent with preset fallback, and a
        // legible text colour are all computed before the page.
        assert_eq!(rail[0].initials, "D");
        assert_eq!(rail[0].accent, profiles::ACCENT_PRESETS[0]);
        assert_eq!(rail[1].initials, "WA");
        assert_eq!(rail[1].accent, "#ffd93d");
        assert_eq!(rail[1].accent_text, "#000000");
        assert_eq!(rail[0].position, 1);
        assert_eq!(rail[1].position, 2);
    }

    #[test]
    fn rail_shortcuts_only_print_while_direct_keys_are_on() {
        let registry = rail_registry();
        let rail = rail_profiles(&registry, &Config::default(), true);
        assert_eq!(rail[0].shortcut.as_deref(), Some("Ctrl+Shift+1"));
        assert_eq!(rail[1].shortcut.as_deref(), Some("Ctrl+Shift+2"));
        let off = Config {
            profile_direct_hotkeys: Some("off".to_string()),
            ..Config::default()
        };
        let rail = rail_profiles(&registry, &off, true);
        assert!(rail.iter().all(|profile| profile.shortcut.is_none()));
        // Positions past 9 have no direct key to print.
        let mut many = rail_registry();
        for index in 3..=10 {
            many.profiles.push(crate::profiles::Profile {
                id: format!("p{index}"),
                name: format!("Profile {index}"),
                ..crate::profiles::Profile::default()
            });
        }
        let rail = rail_profiles(&many, &Config::default(), true);
        assert_eq!(rail[8].shortcut.as_deref(), Some("Ctrl+Shift+9"));
        assert_eq!(rail[9].shortcut, None);
    }

    #[test]
    fn settings_open_is_a_fixed_action() {
        let url = Url::parse("ruse-shell://action/settings-open").unwrap();
        assert_eq!(
            parse_shell_url(&url),
            Some(ShellRequest::Chrome(Action::SettingsOpen))
        );
    }

    #[test]
    fn rail_add_is_a_fixed_action() {
        let url: Url = "ruse-shell://action/rail-add".parse().expect("url");
        assert_eq!(
            parse_shell_url(&url),
            Some(ShellRequest::Chrome(Action::RailAdd))
        );
    }

    #[test]
    fn keys_are_inert_while_compact_mode_is_off() {
        // Exact stock restore includes the keyboard: with the mode
        // off, Ctrl+Shift+B and friends belong to the page.
        for key in [VK_B, VK_I, VK_C] {
            assert_eq!(key_command(key, true, true, false, false), None);
            assert!(key_command(key, true, true, false, true).is_some());
        }
        assert_eq!(key_command(VK_B, true, false, false, true), None);
        assert_eq!(key_command(VK_B, false, true, false, true), None);
        // AltGr arrives as Ctrl plus Alt and is never ours.
        assert_eq!(key_command(VK_B, true, true, true, true), None);
    }

    #[test]
    fn inspector_toggle_shows_focuses_and_respects_the_pin() {
        // Closed always opens and takes focus, pinned or not, so
        // the keyboard path can navigate what it just showed.
        for pinned in [false, true] {
            for focused in [false, true] {
                assert_eq!(
                    right_toggle(false, pinned, focused),
                    RightToggle::ExpandAndFocus
                );
            }
        }
        // Open but focus still in the chat (hover summon): the
        // toggle moves focus in instead of closing the panel the
        // user is trying to reach.
        for pinned in [false, true] {
            assert_eq!(
                right_toggle(true, pinned, false),
                RightToggle::FocusInspector
            );
        }
        // Open and focused: toggle dismisses to the chat, unless
        // pinned, where it only returns focus and the panel stays
        // open, matching Esc and hover leave.
        assert_eq!(right_toggle(true, false, true), RightToggle::CollapseToHost);
        assert_eq!(
            right_toggle(true, true, true),
            RightToggle::StayPinnedFocusHost
        );
    }

    #[test]
    fn pinning_the_sidebar_is_a_toggle_not_a_mode_cycle() {
        // One press from either unpinned mode pins it expanded, so
        // the button label, pressed state and menu check agree.
        assert_eq!(
            pin_left_mode(CompactLeftMode::Hover),
            CompactLeftMode::Expanded
        );
        assert_eq!(
            pin_left_mode(CompactLeftMode::Slim),
            CompactLeftMode::Expanded
        );
        // Unpinning returns to hover summon, the default; slim is
        // only ever chosen on the mode switch itself.
        assert_eq!(
            pin_left_mode(CompactLeftMode::Expanded),
            CompactLeftMode::Hover
        );
    }

    #[test]
    fn collapsing_pinned_sidebar_restores_hover_summon() {
        assert_eq!(
            left_mode_after_toggle(CompactLeftMode::Expanded, true),
            CompactLeftMode::Hover
        );
        assert_eq!(
            left_mode_after_toggle(CompactLeftMode::Expanded, false),
            CompactLeftMode::Expanded
        );
        for mode in [CompactLeftMode::Hover, CompactLeftMode::Slim] {
            assert_eq!(left_mode_after_toggle(mode, true), mode);
            assert_eq!(left_mode_after_toggle(mode, false), mode);
        }
    }

    #[test]
    fn context_menu_is_short_and_carries_its_state() {
        let config = Config {
            experimental_compact_shell: true,
            compact_left_mode: CompactLeftMode::Expanded,
            compact_right_pinned: false,
            ..Config::default()
        };
        let menu = context_menu(&config);
        assert!(menu.len() <= 9, "issue 36 caps the menu at 9 rows");
        let checked = |id: &str| {
            menu.iter()
                .find(|spec| spec.id == id)
                .and_then(|spec| spec.checked)
        };
        assert_eq!(checked("shell-pin-left"), Some(true));
        assert_eq!(checked("shell-pin-right"), Some(false));
        assert_eq!(checked("shell-compact-off"), Some(true));
        // The account switcher is present and its label is honest
        // about the restart, and Add account sits beside it.
        let switch = menu
            .iter()
            .find(|spec| spec.id == "shell-switch-account")
            .expect("switch account row");
        assert_eq!(switch.label, "S&witch account (restarts Ruse)");
        assert!(menu.iter().any(|spec| spec.id == "shell-add-account"));
        // The mode switch sits last, apart from navigation rows.
        assert_eq!(menu.last().map(|spec| spec.id), Some("shell-compact-off"));
    }

    #[test]
    fn profile_menu_rows_match_the_account_state() {
        let registry = rail_registry();
        let config = Config {
            destroy_enabled: true,
            notifications_quiet: true,
            ..Config::default()
        };
        let labels =
            |rows: &[ProfileMenuRow]| rows.iter().map(|row| row.label.clone()).collect::<Vec<_>>();
        // Inactive: switch states the restart, open in new window
        // sits beside it, no quiet or destroy row exists for a
        // profile with no loaded config or window, and delete is
        // enabled below its separator.
        let rows = profile_menu(&registry, &config, "work", true);
        assert!(rows.len() <= 9, "issue 36 caps the menu at 9 rows");
        assert_eq!(
            labels(&rows),
            [
                "&Switch to Work Account (restarts Ruse)",
                "Open in new &window",
                "&Rename profile\u{2026}",
                "&Accent colour",
                "",
                "De&lete profile\u{2026}",
            ]
        );
        assert_eq!(rows[1].id, "rail-open-new:work");
        assert!(rows[1].enabled);
        assert_eq!(rows[4].kind, ProfileMenuRowKind::Separator);
        assert!(rows[5].enabled);
        // Active and live: open, the quiet check carries the
        // config state, destroy is offered while enabled, and
        // delete is disabled with its reason.
        let rows = profile_menu(&registry, &config, "default", true);
        assert!(rows.len() <= 9);
        assert_eq!(rows[0].label, "&Open Default");
        let quiet = rows
            .iter()
            .find(|row| row.id == "rail-quiet:default")
            .expect("quiet row for the active profile");
        assert_eq!(quiet.kind, ProfileMenuRowKind::Check(true));
        let destroy = rows
            .iter()
            .find(|row| row.id == "rail-destroy:default")
            .expect("destroy row while live and enabled");
        assert!(destroy.enabled);
        let delete = rows.last().expect("delete row");
        assert_eq!(delete.label, "De&lete profile (default profile)");
        assert!(!delete.enabled);
        // The active profile already has the window rows above,
        // so no open in new window row is offered for it.
        assert!(!rows.iter().any(|row| row.id.starts_with("rail-open-new:")));
        // Destroy disabled in config: the row stays, greyed, and
        // says why, like the tray row.
        let protected = Config {
            destroy_enabled: false,
            ..config.clone()
        };
        let rows = profile_menu(&registry, &protected, "default", true);
        let destroy = rows
            .iter()
            .find(|row| row.id == "rail-destroy:default")
            .expect("destroy row while live");
        assert!(!destroy.enabled);
        assert_eq!(destroy.label, "&Destroy window now (enable destroy first)");
        // Active and destroyed: reopen, and no destroy row for a
        // window that does not exist.
        let rows = profile_menu(&registry, &config, "default", false);
        assert_eq!(rows[0].label, "R&eopen window");
        assert!(!rows.iter().any(|row| row.id.starts_with("rail-destroy:")));
        // An unknown id gets no menu at all.
        assert!(profile_menu(&registry, &config, "gone", true).is_empty());
    }

    #[test]
    fn profile_menu_delete_refuses_the_active_profile() {
        // The default profile is deletable from neither state;
        // a non-default active profile is refused as active.
        let mut registry = rail_registry();
        registry.active_id = "work".to_string();
        let rows = profile_menu(&registry, &Config::default(), "work", true);
        let delete = rows.last().expect("delete row");
        assert_eq!(delete.label, "De&lete profile (active profile)");
        assert!(!delete.enabled);
        let rows = profile_menu(&registry, &Config::default(), "default", true);
        let delete = rows.last().expect("delete row");
        assert_eq!(delete.label, "De&lete profile (default profile)");
        assert!(!delete.enabled);
    }

    #[test]
    fn menu_access_keys_are_present_and_unique() {
        // Issue 36: type-ahead works like underlined access keys.
        // A label's access key is the character after a single
        // `&`; `&&` is a literal ampersand, not a key. Every row
        // of every menu variant carries one, and no two rows in
        // the same menu share one, or the key would cycle
        // instead of picking.
        fn access_key(label: &str) -> Option<char> {
            let mut chars = label.chars().peekable();
            while let Some(character) = chars.next() {
                if character == '&' {
                    match chars.next() {
                        Some('&') => continue,
                        Some(key) => return Some(key.to_ascii_lowercase()),
                        None => return None,
                    }
                }
            }
            None
        }
        fn assert_unique<'a>(labels: impl Iterator<Item = &'a str>, menu: &str) {
            let mut keys: Vec<char> = Vec::new();
            for label in labels {
                if label.is_empty() {
                    continue;
                }
                let key = access_key(label)
                    .unwrap_or_else(|| panic!("{menu} row has no access key: {label}"));
                assert!(
                    !keys.contains(&key),
                    "{menu} access key {key} is used twice: {label}"
                );
                keys.push(key);
            }
        }
        let config = Config {
            experimental_compact_shell: true,
            destroy_enabled: true,
            ..Config::default()
        };
        assert_unique(
            context_menu(&config).iter().map(|spec| spec.label),
            "strip menu",
        );
        let registry = rail_registry();
        for (profile_id, live) in [("work", true), ("default", true), ("default", false)] {
            let rows = profile_menu(&registry, &config, profile_id, live);
            assert_unique(rows.iter().map(|row| row.label.as_str()), "profile menu");
        }
        let accent_labels: Vec<String> = profiles::ACCENT_PRESETS
            .iter()
            .zip(profiles::ACCENT_PRESET_NAMES.iter())
            .map(|(preset, name)| accent_preset_label(name, preset))
            .chain(std::iter::once("&Custom hex\u{2026}".to_string()))
            .collect();
        // Plus the separator above the custom row, the submenu
        // stays at the 9 row cap.
        assert!(accent_labels.len() < 9, "accent submenu row cap");
        assert_unique(
            accent_labels.iter().map(|label| label.as_str()),
            "accent submenu",
        );
        // A profile name is user text: its ampersand is escaped
        // so it shows literally and cannot become an access key.
        let mut registry = rail_registry();
        registry.profiles[1].name = "Fish & Chips".to_string();
        let rows = profile_menu(&registry, &config, "work", true);
        assert_eq!(rows[0].label, "&Switch to Fish && Chips (restarts Ruse)");
        assert_eq!(escape_menu_text("a & b && c"), "a && b &&&& c");
    }

    #[test]
    fn profile_menu_ids_parse_only_as_built() {
        assert_eq!(
            parse_profile_menu_id("rail-open:work"),
            Some(("open", "work", None))
        );
        assert_eq!(
            parse_profile_menu_id("rail-open-new:work"),
            Some(("open-new", "work", None))
        );
        assert_eq!(
            parse_profile_menu_id("rail-accent:work-2:3"),
            Some(("accent", "work-2", Some(3)))
        );
        assert_eq!(
            parse_profile_menu_id("rail-accent-custom:work"),
            Some(("accent-custom", "work", None))
        );
        for index in 0..profiles::ACCENT_PRESETS.len() {
            let id = format!("rail-accent:work:{index}");
            assert_eq!(
                parse_profile_menu_id(&id),
                Some(("accent", "work", Some(index)))
            );
        }
        let past_last = format!("rail-accent:work:{}", profiles::ACCENT_PRESETS.len());
        assert_eq!(parse_profile_menu_id(&past_last), None);
        for id in [
            "rail-open:",
            "rail-open-new:",
            "rail-open-new:Work",
            "rail-open-new:work:extra",
            "rail-open:Work",
            "rail-open:work:extra",
            "rail-accent:work",
            "rail-accent:work:-1",
            "rail-accent:work:01",
            "rail-delete:../config",
            "rail-unknown:work",
            "profile-delete:work",
        ] {
            assert_eq!(parse_profile_menu_id(id), None, "{id}");
        }
    }

    #[test]
    fn hover_and_long_press_delays_match_the_chrome_page() {
        // The page mirrors these numbers; the state JSON carries them
        // so the two cannot silently drift apart.
        assert_eq!(HOVER_EXPAND_MS, 180);
        assert_eq!(HOVER_COLLAPSE_MS, 350);
        assert_eq!(LONG_PRESS_MS, 550);
    }
}

#[cfg(test)]
mod bundled_navigation_tests {
    use super::*;

    #[test]
    fn only_exact_bundled_page_is_allowed() {
        for url in [
            "tauri://localhost/shell-chrome.html",
            "http://tauri.localhost/shell-chrome.html",
        ] {
            assert!(is_chrome_page(&Url::parse(url).unwrap()));
        }
        for url in [
            "tauri://other/shell-chrome.html",
            "tauri://localhost/other/shell-chrome.html",
            "http://localhost:8080/shell-chrome.html",
            "http://tauri.localhost:8080/shell-chrome.html",
        ] {
            assert!(!is_chrome_page(&Url::parse(url).unwrap()));
        }
    }
}
