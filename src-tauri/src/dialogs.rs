//! Native Windows dialogs for the prompts the shell owns: update availability
//! and the support log. No HTML, no webview, so a prompt still works when the
//! page is suspended or the window is destroyed.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use windows::core::{HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::{
    TaskDialogIndirect, TASKDIALOGCONFIG, TASKDIALOG_BUTTON, TASKDIALOG_NOTIFICATIONS,
    TDF_ALLOW_DIALOG_CANCELLATION, TDF_CALLBACK_TIMER, TDF_POSITION_RELATIVE_TO_WINDOW,
    TDF_SHOW_MARQUEE_PROGRESS_BAR, TDM_CLICK_BUTTON, TDM_SET_PROGRESS_BAR_MARQUEE, TDN_CREATED,
    TDN_TIMER,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, SendMessageW, IDNO, IDOK, IDRETRY, IDYES, MB_ICONINFORMATION, MB_ICONWARNING,
    MB_OK, MB_OKCANCEL, MB_RETRYCANCEL, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNOCANCEL,
    MESSAGEBOX_RESULT, MESSAGEBOX_STYLE,
};

/// The answer to the update prompt. Closing the dialog counts as Later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Install,
    Later,
    Notes,
}

const UPDATE_NOW: i32 = 1000;
const LATER: i32 = 1001;
const VIEW_NOTES: i32 = 1002;

fn ask(title: &str, body: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let title = HSTRING::from(title);
    let body = HSTRING::from(body);
    unsafe { MessageBoxW(None, &body, &title, style | MB_TOPMOST | MB_SETFOREGROUND) }
}

/// Update now, Later, or read the release notes. The three answers are real
/// buttons on a task dialog; a machine where that call fails falls back to the
/// message box so the update can still be offered.
pub fn ask_install_update(version: &str, notes: &str) -> Choice {
    let title = HSTRING::from("Muse update");
    let heading = HSTRING::from(format!("Muse {version} is ready to install"));
    let body = HSTRING::from(notes.trim().to_string());
    let labels = [
        HSTRING::from("Update now"),
        HSTRING::from("Later"),
        HSTRING::from("View release notes"),
    ];
    let buttons = [
        TASKDIALOG_BUTTON {
            nButtonID: UPDATE_NOW,
            pszButtonText: PCWSTR(labels[0].as_ptr()),
        },
        TASKDIALOG_BUTTON {
            nButtonID: LATER,
            pszButtonText: PCWSTR(labels[1].as_ptr()),
        },
        TASKDIALOG_BUTTON {
            nButtonID: VIEW_NOTES,
            pszButtonText: PCWSTR(labels[2].as_ptr()),
        },
    ];

    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW,
        pszWindowTitle: PCWSTR(title.as_ptr()),
        pszMainInstruction: PCWSTR(heading.as_ptr()),
        pszContent: PCWSTR(body.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: UPDATE_NOW,
        ..Default::default()
    };

    let mut pressed = 0i32;
    let shown = unsafe { TaskDialogIndirect(&config, Some(&mut pressed as *mut i32), None, None) };
    match shown {
        Ok(()) => match pressed {
            UPDATE_NOW => Choice::Install,
            VIEW_NOTES => Choice::Notes,
            _ => Choice::Later,
        },
        Err(error) => {
            log::warn!("the update dialog could not be shown: {error}");
            let text = format!("{heading}\n\n{}", body);
            match ask("Muse update", &text, MB_YESNOCANCEL | MB_ICONINFORMATION) {
                answer if answer == IDYES => Choice::Install,
                answer if answer == IDNO => Choice::Later,
                _ => Choice::Notes,
            }
        }
    }
}

/// One line of information with an OK button.
pub fn tell(title: &str, body: &str) {
    let _ = ask(title, body, MB_OK | MB_ICONINFORMATION);
}

/// Offered when the webview process dies under the window.
pub fn ask_reload() -> bool {
    ask(
        "Muse",
        "The page stopped responding. Reload it now?",
        MB_OKCANCEL | MB_ICONWARNING,
    ) == IDOK
}

const RETRY: i32 = 1004;
const CLOSE: i32 = 1005;
const HIDE: i32 = 1006;

/// Retry or Close for a manual check that could not reach the release server.
/// Closing the dialog counts as Close.
pub fn ask_retry(title: &str, body: &str) -> bool {
    let caption = HSTRING::from(title);
    let text = HSTRING::from(body);
    let labels = [HSTRING::from("Retry"), HSTRING::from("Close")];
    let buttons = [
        TASKDIALOG_BUTTON {
            nButtonID: RETRY,
            pszButtonText: PCWSTR(labels[0].as_ptr()),
        },
        TASKDIALOG_BUTTON {
            nButtonID: CLOSE,
            pszButtonText: PCWSTR(labels[1].as_ptr()),
        },
    ];
    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW,
        pszWindowTitle: PCWSTR(caption.as_ptr()),
        pszContent: PCWSTR(text.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: CLOSE,
        ..Default::default()
    };
    let mut pressed = 0;
    match unsafe { TaskDialogIndirect(&config, Some(&mut pressed), None, None) } {
        Ok(()) => pressed == RETRY,
        Err(error) => {
            log::warn!("the retry dialog could not be shown: {error}");
            ask(title, body, MB_RETRYCANCEL | MB_ICONWARNING) == IDRETRY
        }
    }
}

/// A marquee progress dialog for a manual check that is taking a while. It
/// closes itself as soon as `done` is set, so the outcome dialog can follow
/// without the two stacking. Closing it by hand leaves the check running.
pub fn checking(title: &str, heading: &str, body: &str, done: &Arc<AtomicBool>) {
    let caption = HSTRING::from(title);
    let heading = HSTRING::from(heading);
    let text = HSTRING::from(body);
    let labels = [HSTRING::from("Hide")];
    let buttons = [TASKDIALOG_BUTTON {
        nButtonID: HIDE,
        pszButtonText: PCWSTR(labels[0].as_ptr()),
    }];
    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION
            | TDF_POSITION_RELATIVE_TO_WINDOW
            | TDF_CALLBACK_TIMER
            | TDF_SHOW_MARQUEE_PROGRESS_BAR,
        pszWindowTitle: PCWSTR(caption.as_ptr()),
        pszMainInstruction: PCWSTR(heading.as_ptr()),
        pszContent: PCWSTR(text.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: HIDE,
        pfCallback: Some(checking_callback),
        lpCallbackData: Arc::as_ptr(done) as isize,
        ..Default::default()
    };
    let mut pressed = 0;
    match unsafe { TaskDialogIndirect(&config, Some(&mut pressed), None, None) } {
        Ok(()) => {}
        Err(error) => log::warn!("the checking dialog could not be shown: {error}"),
    }
    if pressed == HIDE {
        log::info!("the checking dialog was hidden by hand, the check runs on");
    }
}

unsafe extern "system" fn checking_callback(
    hwnd: HWND,
    msg: TASKDIALOG_NOTIFICATIONS,
    _wparam: WPARAM,
    _lparam: LPARAM,
    data: isize,
) -> HRESULT {
    if msg == TDN_CREATED {
        unsafe {
            let _ = SendMessageW(
                hwnd,
                TDM_SET_PROGRESS_BAR_MARQUEE.0 as u32,
                Some(WPARAM(1)),
                Some(LPARAM(0)),
            );
        }
    } else if msg == TDN_TIMER && data_is_done(data) {
        unsafe {
            let _ = SendMessageW(
                hwnd,
                TDM_CLICK_BUTTON.0 as u32,
                Some(WPARAM(HIDE as usize)),
                Some(LPARAM(0)),
            );
        }
    }
    HRESULT(0)
}

fn data_is_done(data: isize) -> bool {
    if data == 0 {
        return false;
    }
    let done = unsafe { &*(data as *const AtomicBool) };
    done.load(Ordering::SeqCst)
}
