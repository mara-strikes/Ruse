use tauri::WebviewWindow;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2_19, ICoreWebView2_3, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
};
use webview2_com::TrySuspendCompletedHandler;
use windows::core::Interface;

/// Hides the controller, drops the memory target and suspends the page, like a
/// sleeping browser tab. Every step fails soft: an interface that is missing at
/// runtime is logged, never fatal.
pub fn suspend(window: &WebviewWindow) {
    let result = window.with_webview(|platform| {
        let controller = platform.controller();
        unsafe {
            if let Err(error) = controller.SetIsVisible(false) {
                log::warn!("could not hide the webview controller: {error}");
            }
            let core = match controller.CoreWebView2() {
                Ok(core) => core,
                Err(error) => {
                    log::warn!("suspend skipped, no core webview: {error}");
                    return;
                }
            };
            match core.cast::<ICoreWebView2_19>() {
                Ok(core) => {
                    if let Err(error) =
                        core.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW)
                    {
                        log::warn!("could not set the memory usage target to low: {error}");
                    }
                }
                Err(_) => {
                    log::warn!("ICoreWebView2_19 is not available, memory target left alone")
                }
            }
            match core.cast::<ICoreWebView2_3>() {
                Ok(core) => {
                    let handler = TrySuspendCompletedHandler::create(Box::new(|result, ok| {
                        log::info!("suspend completed {result:?} successful={ok}");
                        Ok(())
                    }));
                    match core.TrySuspend(&handler) {
                        Ok(()) => log::info!("suspend requested"),
                        Err(error) => log::warn!("suspend request failed: {error}"),
                    }
                }
                Err(_) => log::warn!("ICoreWebView2_3 is not available, page not suspended"),
            }
        }
    });

    if let Err(error) = result {
        log::warn!("could not reach the webview to suspend it: {error}");
    }
}

/// Brings the controller back and resumes the page. The memory usage target
/// is deliberately NOT restored to normal here: the low target set by
/// suspend() is held while the window is visible, as a memory measure. If
/// long streaming responses start to jank because of it, restoring normal in
/// this function is the revert. Setting low again here also covers window
/// creation, because create_window_in always calls resume() or suspend()
/// straight after the build.
/// The page must be resumed before the controller is shown: WebView2 treats a
/// resume request on a visible controller as the wrong order.
pub fn resume(window: &WebviewWindow) {
    let result = window.with_webview(|platform| {
        let controller = platform.controller();
        unsafe {
            let core = match controller.CoreWebView2() {
                Ok(core) => core,
                Err(error) => {
                    log::warn!("resume skipped, no core webview: {error}");
                    let _ = controller.SetIsVisible(true);
                    return;
                }
            };
            if let Ok(core) = core.cast::<ICoreWebView2_19>() {
                if let Err(error) =
                    core.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW)
                {
                    log::warn!("could not set the memory usage target to low: {error}");
                }
            }
            if let Ok(core) = core.cast::<ICoreWebView2_3>() {
                if let Err(error) = core.Resume() {
                    log::warn!("could not resume the page: {error}");
                }
            }
            if let Err(error) = controller.SetIsVisible(true) {
                log::warn!("could not show the webview controller: {error}");
            }
        }
    });

    if let Err(error) = result {
        log::warn!("could not reach the webview to resume it: {error}");
    }
}

/// Paints the native window frame. With OLED black on, the caption is
/// true black so the stock titlebar reads as part of the window (tier
/// 1: native buttons, snap layouts and drag behaviour stay). The
/// border follows the per-profile native border setting. The caption
/// itself stays black or stock, never a bright accent behind title
/// text. Caption, border and text colours are Windows 11 build 22000
/// and later; on older Windows those calls fail soft and the
/// immersive dark mode attribute still darkens the caption on Windows
/// 10. Every failure is a log line, never fatal.
#[cfg(windows)]
pub fn paint_window_frame(window: &WebviewWindow, oled_black: bool, border_color: u32) {
    use std::ffi::c_void;

    use windows::core::BOOL;
    use windows::Win32::Foundation::{COLORREF, HWND};
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
    };

    let hwnd = match window.hwnd() {
        Ok(hwnd) => HWND(hwnd.0),
        Err(error) => {
            log::warn!("could not reach the window handle to paint the caption: {error}");
            return;
        }
    };
    // COLORREF is 0x00BBGGRR. True black is zero in every channel, and
    // the caption text goes white so the title stays readable on it.
    let black = COLORREF(0x0000_0000);
    let white = COLORREF(0x00ff_ffff);
    let border = COLORREF(border_color);
    let dark = BOOL(1);
    let mut attributes = vec![(
        DWMWA_BORDER_COLOR,
        &border as *const COLORREF as *const c_void,
        std::mem::size_of::<COLORREF>() as u32,
    )];
    if oled_black {
        attributes.push((
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const BOOL as *const c_void,
            std::mem::size_of::<BOOL>() as u32,
        ));
        attributes.push((
            DWMWA_CAPTION_COLOR,
            &black as *const COLORREF as *const c_void,
            std::mem::size_of::<COLORREF>() as u32,
        ));
        attributes.push((
            DWMWA_TEXT_COLOR,
            &white as *const COLORREF as *const c_void,
            std::mem::size_of::<COLORREF>() as u32,
        ));
    }
    for (attribute, value, size) in attributes {
        if let Err(error) = unsafe { DwmSetWindowAttribute(hwnd, attribute, value, size) } {
            log::info!(
                "caption attribute {} not applied, older Windows: {error}",
                attribute.0
            );
        }
    }
}

#[cfg(not(windows))]
pub fn paint_window_frame(_window: &WebviewWindow, _oled_black: bool, _border_color: u32) {}

/// Request rounded native corners for the detached command palette only.
#[cfg(windows)]
pub fn round_palette_window(window: &WebviewWindow) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    };

    if let Ok(hwnd) = window.hwnd() {
        let preference = DWMWCP_ROUND;
        if let Err(error) = unsafe {
            DwmSetWindowAttribute(
                HWND(hwnd.0),
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &preference as *const _ as *const std::ffi::c_void,
                std::mem::size_of_val(&preference) as u32,
            )
        } {
            log::info!("palette corner preference unavailable: {error}");
        }
    }
}

#[cfg(not(windows))]
pub fn round_palette_window(_window: &WebviewWindow) {}

/// One in-window key press, as the shell key handlers see it. The
/// accelerator callback reports the key but not the modifier state,
/// so the modifiers are read from Windows here, once, for every
/// handler instead of once per handler.
pub struct KeyPress {
    pub virtual_key: u32,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub repeat: bool,
}

/// Installs an accelerator key handler on the page controller. The
/// callback returns whether it consumed the key; only then is the
/// key marked handled, so keys no handler claims belong to the page.
/// No script runs in the page. Like the other WebView2 hooks this
/// fails soft: a missing callback leaves the menus working.
pub fn install_key_handler(
    window: &WebviewWindow,
    label: &'static str,
    on_key: impl Fn(KeyPress) -> bool + Send + 'static,
) {
    use webview2_com::AcceleratorKeyPressedEventHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_MENU, VK_SHIFT,
    };

    let result = window.with_webview(move |platform| {
        let controller = platform.controller();
        let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_sender, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_KEY_EVENT_KIND(0);
            if unsafe { args.KeyEventKind(&mut kind) }.is_err()
                || kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
            {
                return Ok(());
            }
            let mut key = 0u32;
            if unsafe { args.VirtualKey(&mut key) }.is_err() {
                return Ok(());
            }
            let mut lparam = 0i32;
            // In WM_KEYDOWN, bit 30 is set when the key was already
            // down before this message (keyboard auto-repeat).
            let repeat =
                unsafe { args.KeyEventLParam(&mut lparam) }.is_ok() && lparam & (1 << 30) != 0;
            let down = |vk: VIRTUAL_KEY| unsafe { GetKeyState(vk.0 as i32) < 0 };
            let press = KeyPress {
                virtual_key: key,
                ctrl: down(VK_CONTROL),
                shift: down(VK_SHIFT),
                alt: down(VK_MENU),
                repeat,
            };
            if on_key(press) {
                if let Err(error) = unsafe { args.SetHandled(true) } {
                    log::warn!("could not mark the {label} key handled: {error}");
                }
            }
            Ok(())
        }));
        let mut token = 0i64;
        match unsafe { controller.add_AcceleratorKeyPressed(&handler, &mut token) } {
            Ok(()) => log::info!("{label} keys installed"),
            Err(error) => log::warn!("{label} keys could not be installed: {error}"),
        }
    });
    if let Err(error) = result {
        log::warn!("could not reach the webview to install the {label} keys: {error}");
    }
}
