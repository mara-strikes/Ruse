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
/// border always carries the active profile's accent colour, so the
/// account a window belongs to is visible at a glance; the caption
/// itself stays black or stock, never a bright accent behind title
/// text. Caption, border and text colours are Windows 11 build 22000
/// and later; on older Windows those calls fail soft and the
/// immersive dark mode attribute still darkens the caption on Windows
/// 10. Every failure is a log line, never fatal.
#[cfg(windows)]
pub fn paint_window_frame(window: &WebviewWindow, oled_black: bool, accent: Option<(u8, u8, u8)>) {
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
    let border = match accent {
        Some((red, green, blue)) => {
            COLORREF(u32::from(red) | (u32::from(green) << 8) | (u32::from(blue) << 16))
        }
        None => black,
    };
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
pub fn paint_window_frame(
    _window: &WebviewWindow,
    _oled_black: bool,
    _accent: Option<(u8, u8, u8)>,
) {
}
