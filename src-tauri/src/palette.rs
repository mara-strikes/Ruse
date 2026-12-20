//! The one shell palette, anchored on OLED true black.
//!
//! Every surface the shell itself draws takes its colours from here, so
//! a future accent change is one edit. The shell HTML pages under `ui/`
//! cannot import Rust constants, so they repeat these hex values and
//! point back at this file in a comment; keep them in step by hand.
//!
//! Surface audit (which shell surfaces can take #000, which cannot):
//!
//! | Surface | Takes the palette? | Why |
//! | --- | --- | --- |
//! | Window caption, border, caption text | Yes, Windows 11 | DWM caption, border and text colour attributes, see webview_windows.rs. Windows 10 gets immersive dark mode only. |
//! | WebView background before first paint | Yes | The window builder background colour, set when `oled_black` is on. |
//! | Offline page and placeholder page | Yes | Plain HTML under `ui/`, hex values copied from here. |
//! | OLED page recolour script | Yes | The black it paints comes from `BLACK_HEX`. |
//! | Task dialogs and message boxes | No, OS locked | Windows themes them. There is no per dialog background colour API short of drawing a custom dialog. |
//! | Toasts, including download toasts | No, OS locked | Windows renders WinRT toasts in the system theme. notify-rust exposes no colour. |
//! | Tray menu and tooltip | No, OS locked | Native menu and tooltip, themed by Windows. |
//! | Tray and window icon | Artwork, not code | The icon image is an asset, tracked with the icon family work. |
//! | The muse.ai page itself | Only via `oled_black` | The fork switch rewrites dark page backgrounds to `BLACK_HEX`. Nothing else on the page is recoloured. |

/// True black, the anchor. An OLED panel switches these pixels off.
pub const BLACK: (u8, u8, u8) = (0, 0, 0);
/// True black as the short hex the page script and CSS use.
pub const BLACK_HEX: &str = "#000";
/// True black as a full CSS hex value.
pub const BLACK_CSS: &str = "#000000";
/// Warm ivory primary text on black.
pub const TEXT_CSS: &str = "#f4eee9";
/// Secondary text on black.
pub const MUTED_CSS: &str = "#b7aeb8";
/// Faint text on black, for footnotes.
pub const FAINT_CSS: &str = "#948b96";
/// Dusty orchid accent: buttons and focus, used sparingly.
pub const ACCENT_CSS: &str = "#c6a4ca";
/// Accent under the pointer.
pub const ACCENT_HOVER_CSS: &str = "#d8b9dc";
/// Link text on black.
pub const LINK_CSS: &str = "#e0c9e0";
