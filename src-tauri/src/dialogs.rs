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
    MessageBoxW, SendMessageW, IDNO, IDOK, IDRETRY, IDYES, MB_DEFBUTTON2, MB_ICONINFORMATION,
    MB_ICONWARNING, MB_OK, MB_OKCANCEL, MB_RETRYCANCEL, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO,
    MB_YESNOCANCEL, MESSAGEBOX_RESULT, MESSAGEBOX_STYLE,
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
    let title = HSTRING::from("Ruse update");
    let heading = HSTRING::from(format!("Ruse {version} is ready to install"));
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
            match ask("Ruse update", &text, MB_YESNOCANCEL | MB_ICONINFORMATION) {
                answer if answer == IDYES => Choice::Install,
                answer if answer == IDNO => Choice::Later,
                _ => Choice::Notes,
            }
        }
    }
}

/// The memory warning. It offers destroy through the existing gate, never
/// destroys on its own, and never bypasses Enable destroy being off.
pub fn ask_destroy_for_memory(mib: u64, threshold_mib: u32, destroy_enabled: bool) -> bool {
    let body = format!(
        "Ruse is using {mib} MiB of private working set, above the {threshold_mib} MiB warning threshold set in the config file.\n\nDestroy the window now to free it? The page reloads on next summon and an unsent draft is lost."
    );
    if destroy_enabled {
        ask("Ruse memory", &body, MB_YESNO | MB_ICONWARNING) == IDYES
    } else {
        let body = format!(
            "Ruse is using {mib} MiB of private working set, above the {threshold_mib} MiB warning threshold set in the config file.\n\nEnable destroy is off in the tray menu so nothing was destroyed. Ticking it there is what allows Destroy now."
        );
        tell("Ruse memory", &body);
        false
    }
}

/// One line of information with an OK button.
pub fn tell(title: &str, body: &str) {
    let _ = ask(title, body, MB_OK | MB_ICONINFORMATION);
}

/// Offered when the webview process dies under the window.
pub fn ask_reload() -> bool {
    ask(
        "Ruse",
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

/// What the person chose on the download dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadAnswer {
    OpenFolder,
    Close,
}

const OPEN_FOLDER: i32 = 1007;
const DOWNLOAD_CLOSE: i32 = 1008;

/// The answer for a pressed button. Anything but Open folder, a cancelled
/// dialog included, counts as Close.
fn download_answer(pressed: i32) -> DownloadAnswer {
    match pressed {
        OPEN_FOLDER => DownloadAnswer::OpenFolder,
        _ => DownloadAnswer::Close,
    }
}

/// Says a download finished, naming the file, with Open folder and Close.
/// The toast depends on an app identity that an upgraded install may be
/// missing, so this dialog is the report that always arrives, even with Ruse
/// in the tray. None means one dialog is already open and nothing was shown.
pub fn download_complete(file_name: &str, folder: &str) -> Option<DownloadAnswer> {
    static OPEN: AtomicBool = AtomicBool::new(false);
    if OPEN.swap(true, Ordering::SeqCst) {
        return None;
    }
    let answer = download_complete_inner(file_name, folder);
    OPEN.store(false, Ordering::SeqCst);
    log::info!("download dialog: {file_name}: {answer:?}");
    Some(answer)
}

fn download_complete_inner(file_name: &str, folder: &str) -> DownloadAnswer {
    let caption = HSTRING::from("Ruse");
    let heading = HSTRING::from("Download complete");
    let body = HSTRING::from(format!("{file_name} has finished downloading to {folder}."));
    let labels = [HSTRING::from("Open folder"), HSTRING::from("Close")];
    let buttons = [
        TASKDIALOG_BUTTON {
            nButtonID: OPEN_FOLDER,
            pszButtonText: PCWSTR(labels[0].as_ptr()),
        },
        TASKDIALOG_BUTTON {
            nButtonID: DOWNLOAD_CLOSE,
            pszButtonText: PCWSTR(labels[1].as_ptr()),
        },
    ];
    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW,
        pszWindowTitle: PCWSTR(caption.as_ptr()),
        pszMainInstruction: PCWSTR(heading.as_ptr()),
        pszContent: PCWSTR(body.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: OPEN_FOLDER,
        ..Default::default()
    };
    let mut pressed = 0i32;
    let shown = unsafe { TaskDialogIndirect(&config, Some(&mut pressed as *mut i32), None, None) };
    match shown {
        Ok(()) => download_answer(pressed),
        Err(error) => {
            log::warn!("the download dialog could not be shown: {error}");
            let question = format!("{file_name} has finished downloading.\n\nOpen the folder?");
            if ask("Ruse", &question, MB_YESNO | MB_ICONINFORMATION) == IDYES {
                DownloadAnswer::OpenFolder
            } else {
                DownloadAnswer::Close
            }
        }
    }
}

/// A confirmation with OK and Cancel where Cancel is the default button, so
/// pressing Enter cannot confirm a destructive action by accident.
pub fn confirm(title: &str, body: &str) -> bool {
    ask(title, body, MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2) == IDOK
}

/// The delete confirmation. It names the profile and says plainly that the
/// deletion is permanent; Cancel is the default button.
pub fn confirm_delete_profile(name: &str) -> bool {
    confirm(
        "Ruse profiles",
        &format!(
            "Delete the profile \"{name}\"? Its sign-in, settings, and browsing data in Ruse will be permanently deleted. This cannot be undone."
        ),
    )
}

struct AskTextState {
    edit: HWND,
    result: Option<String>,
}

/// A small native text-entry dialog: a prompt, one edit control, and OK and
/// Cancel buttons. Task dialogs have no text field, so this is a plain
/// window with its own message loop on the calling thread. Returns the
/// entered text (possibly empty; the caller decides what empty means), or
/// `None` when the dialog was cancelled or closed.
pub fn ask_text(title: &str, prompt: &str, initial: &str) -> Option<String> {
    use windows::core::w;
    use windows::Win32::Foundation::{HINSTANCE, LRESULT};
    use windows::Win32::Graphics::Gdi::{GetStockObject, DEFAULT_GUI_FONT};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        GetSystemMetrics, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, LoadCursorW,
        PostQuitMessage, RegisterClassW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow,
        TranslateMessage, BS_DEFPUSHBUTTON, CREATESTRUCTW, ES_AUTOHSCROLL, GWLP_USERDATA,
        IDC_ARROW, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, WM_CLOSE, WM_COMMAND, WM_CREATE,
        WM_DESTROY, WM_SETFONT, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_TOPMOST,
        WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
    };

    const CLASS_NAME: PCWSTR = w!("RuseAskText");
    static REGISTER: std::sync::Once = std::sync::Once::new();

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe {
            match message {
                WM_CREATE => {
                    let create = &*(lparam.0 as *const CREATESTRUCTW);
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
                    LRESULT(0)
                }
                WM_COMMAND => {
                    let id = (wparam.0 & 0xffff) as i32;
                    let state = &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AskTextState);
                    if id == IDOK.0 {
                        let len = GetWindowTextLengthW(state.edit);
                        let mut buffer = vec![0u16; (len.max(0) + 1) as usize];
                        let copied = GetWindowTextW(state.edit, &mut buffer);
                        buffer.truncate(copied.max(0) as usize);
                        state.result = Some(String::from_utf16_lossy(&buffer));
                        let _ = DestroyWindow(hwnd);
                    } else if id == IDCANCEL_ID {
                        let _ = DestroyWindow(hwnd);
                    }
                    LRESULT(0)
                }
                WM_CLOSE => {
                    let _ = DestroyWindow(hwnd);
                    LRESULT(0)
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, message, wparam, lparam),
            }
        }
    }

    const IDCANCEL_ID: i32 = 2;

    let instance: HINSTANCE = match unsafe { GetModuleHandleW(None) } {
        Ok(module) => module.into(),
        Err(error) => {
            log::warn!("could not get the module handle for the text dialog: {error}");
            return None;
        }
    };

    REGISTER.call_once(|| {
        let class = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: instance,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        unsafe { RegisterClassW(&class) };
    });

    let mut state = Box::new(AskTextState {
        edit: HWND::default(),
        result: None,
    });

    let width = 420;
    let height = 170;
    let x = (unsafe { GetSystemMetrics(SM_CXSCREEN) } - width) / 2;
    let y = (unsafe { GetSystemMetrics(SM_CYSCREEN) } - height) / 2;
    let title_wide = HSTRING::from(title);
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            CLASS_NAME,
            &title_wide,
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            width,
            height,
            None,
            None,
            Some(instance),
            Some(state.as_mut() as *mut AskTextState as *const std::ffi::c_void),
        )
    };
    let window = match window {
        Ok(window) => window,
        Err(error) => {
            log::warn!("could not create the text dialog: {error}");
            return None;
        }
    };

    let font = unsafe { GetStockObject(DEFAULT_GUI_FONT) };
    let make_child = |class: PCWSTR,
                      text: &str,
                      style: windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE,
                      cx: i32,
                      cy: i32,
                      cw: i32,
                      ch: i32,
                      id: i32|
     -> Option<HWND> {
        let text_wide = HSTRING::from(text);
        let child = unsafe {
            CreateWindowExW(
                windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE::default(),
                class,
                &text_wide,
                WS_CHILD | WS_VISIBLE | style,
                cx,
                cy,
                cw,
                ch,
                Some(window),
                Some(windows::Win32::UI::WindowsAndMessaging::HMENU(
                    id as *mut std::ffi::c_void,
                )),
                Some(instance),
                None,
            )
        };
        match child {
            Ok(child) => {
                unsafe {
                    let _ = SendMessageW(
                        child,
                        WM_SETFONT,
                        Some(WPARAM(font.0 as usize)),
                        Some(LPARAM(1)),
                    );
                }
                Some(child)
            }
            Err(error) => {
                log::warn!("could not create a text dialog control: {error}");
                None
            }
        }
    };

    let _ = make_child(
        w!("STATIC"),
        prompt,
        Default::default(),
        16,
        14,
        372,
        20,
        100,
    );
    let edit = make_child(
        w!("EDIT"),
        initial,
        WS_BORDER
            | WS_TABSTOP
            | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
        16,
        40,
        372,
        24,
        101,
    );
    let _ = make_child(
        w!("BUTTON"),
        "OK",
        WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
        216,
        84,
        84,
        28,
        IDOK.0,
    );
    let _ = make_child(
        w!("BUTTON"),
        "Cancel",
        WS_TABSTOP,
        308,
        84,
        84,
        28,
        IDCANCEL_ID,
    );

    match edit {
        Some(edit) => state.edit = edit,
        None => {
            unsafe {
                let _ = DestroyWindow(window);
            }
            return None;
        }
    }

    unsafe {
        let _ = ShowWindow(window, SW_SHOW);
        let _ = SetForegroundWindow(window);
        let _ = SetFocus(Some(state.edit));
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }

    state.result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The id Windows reports when the dialog is closed with the X or Esc.
    const IDCANCEL_ID: i32 = 2;

    #[test]
    fn the_download_dialog_maps_its_buttons() {
        assert_eq!(download_answer(OPEN_FOLDER), DownloadAnswer::OpenFolder);
        assert_eq!(download_answer(DOWNLOAD_CLOSE), DownloadAnswer::Close);
    }

    #[test]
    fn an_unknown_or_cancelled_download_dialog_counts_as_close() {
        assert_eq!(download_answer(IDCANCEL_ID), DownloadAnswer::Close);
        assert_eq!(download_answer(0), DownloadAnswer::Close);
    }
}
