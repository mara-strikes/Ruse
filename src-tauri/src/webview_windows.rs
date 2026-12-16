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
