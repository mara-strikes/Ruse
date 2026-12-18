//! Toasts for the shell's own messages.
//!
//! Not through the notification plugin: on Windows its backend runs the real
//! WinRT call on a background task and throws the result away, so every
//! failure looked like a success. That is how 1.1.0 logged "notification
//! shown" on SAM_11 for a toast that never appeared. notify-rust is the same
//! call the plugin made, minus the discarded result, so the log now carries
//! the real outcome: accepted by Windows, or failed with the error and its
//! HRESULT.

use tauri::{AppHandle, Manager};

use crate::state::AppCore;

/// One Windows toast, off the caller's thread. Windows accepting the toast is
/// not proof it is on screen, so the line says accepted, never shown.
pub fn toast(app: &AppHandle, title: &str, body: &str) {
    // Per profile quiet. Before the core exists (early setup notices)
    // there is no profile choice to honour yet, so those still show.
    if let Some(core) = app.try_state::<AppCore>() {
        if core.config_snapshot().notifications_quiet {
            log::info!("notification suppressed by quiet profile: {title}");
            return;
        }
    }
    let app_id = app.config().identifier.clone();
    let title = title.to_string();
    let body = body.to_string();
    std::thread::spawn(move || {
        let mut notification = notify_rust::Notification::new();
        notification.app_id(&app_id);
        notification.summary(&title);
        notification.body(&body);
        match notification.show() {
            Ok(_) => log::info!(
                "notification attempt: accepted by Windows, app id {app_id}, title {title}"
            ),
            Err(error) => {
                log::warn!("notification attempt failed: app id {app_id}, title {title}: {error}")
            }
        }
    });
}
