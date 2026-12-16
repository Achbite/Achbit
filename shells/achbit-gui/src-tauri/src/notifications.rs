use serde::{Deserialize, Serialize};
use tauri::Manager;
mod delivery;
mod stack;
use delivery::show_reminder;
pub(crate) use delivery::{stop, window_gone, work_area_changed, CompletionQueue};

pub(crate) fn notice_id(label: &str) -> Option<u64> {
    let suffix = label.strip_prefix("completion-reminder-")?;
    let id = suffix.parse::<u64>().ok()?;
    (id != 0 && suffix == id.to_string()).then_some(id)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reminder {
    session_id: String,
    title: String,
    body: String,
    open_label: String,
    dismiss_label: String,
    #[serde(default)]
    foreground_sound: bool,
    #[serde(default)]
    appearance: Option<String>,
}

#[cfg(windows)]
fn is_foreground(app: &tauri::AppHandle) -> Result<bool, String> {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic, IsWindowVisible};

    // WebView2 can own keyboard focus in a child HWND. Check the foreground
    // top-level window, not Tao's cached focus or a pet/reminder window.
    let main = app.get_window("main").ok_or("main_window_unavailable")?;
    let hwnd = main.hwnd().map_err(|error| error.to_string())?;
    Ok(unsafe {
        GetForegroundWindow() == hwnd
            && IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
    })
}

#[cfg(not(windows))]
fn is_foreground(app: &tauri::AppHandle) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    let main = app.get_window("main").ok_or("main_window_unavailable")?;
    #[cfg(target_os = "macos")]
    if objc2_app_kit::NSApplication::sharedApplication(
        objc2::MainThreadMarker::new().ok_or("completion_requires_main_thread")?,
    )
    .isActive()
        && main.is_visible().map_err(|error| error.to_string())?
        && !main.is_minimized().map_err(|error| error.to_string())?
    {
        return Ok(true);
    }
    #[cfg(not(target_os = "macos"))]
    for (label, window) in app.windows() {
        if notice_id(&label).is_none() && window.is_focused().map_err(|error| error.to_string())? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn completion_delivery(foreground: bool, foreground_sound: bool) -> (bool, bool) {
    (!foreground || foreground_sound, !foreground)
}

fn reminder_url(reminder: &Reminder) -> Result<tauri::Url, String> {
    let mut url = crate::bundled_app_url("completion.html")?;
    url.query_pairs_mut().extend_pairs([
        ("session", &reminder.session_id),
        ("title", &reminder.title),
        ("body", &reminder.body),
        ("open", &reminder.open_label),
        ("dismiss", &reminder.dismiss_label),
    ]);
    if let Some(appearance) = &reminder.appearance {
        url.query_pairs_mut().append_pair("appearance", appearance);
    }
    Ok(url)
}

// Keep bridge errors as strings. Report independent delivery failures together
// so the workbench can identify the failed channel without parsing OS messages.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum NotificationError {
    Bridge(String),
    Delivery {
        sound: Option<String>,
        popup: Option<String>,
    },
}

fn delivery_result(
    sound: Result<(), String>,
    popup: Result<(), String>,
) -> Result<(), NotificationError> {
    if sound.is_ok() && popup.is_ok() {
        return Ok(());
    }
    Err(NotificationError::Delivery {
        sound: sound.err(),
        popup: popup.err(),
    })
}

/// GUI presentation only: the caller observes the canonical completed run.
#[tauri::command]
pub async fn achbit_notify_completed(
    app: tauri::AppHandle,
    reminder: Reminder,
) -> Result<(), NotificationError> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let result = is_foreground(&handle).map(|foreground| {
            let (play_sound, show_popup) =
                completion_delivery(foreground, reminder.foreground_sound);
            let popup = if show_popup {
                show_reminder(&handle, reminder)
            } else {
                Ok(())
            };
            (play_sound, popup)
        });
        let _ = sender.send(result);
    })
    .map_err(|error| NotificationError::Bridge(error.to_string()))?;
    let (play_sound, popup) = receiver
        .await
        .map_err(|_| NotificationError::Bridge("completion_callback_closed".into()))?
        .map_err(NotificationError::Bridge)?;
    // Popup failures do not suppress an independently requested sound.
    let audio = if play_sound {
        tauri::async_runtime::spawn_blocking(crate::completion_sound::play)
            .await
            .unwrap_or_else(|error| Err(error.to_string()))
    } else {
        Ok(())
    };
    delivery_result(audio, popup)
}

#[tauri::command]
pub async fn achbit_dismiss_completion(window: tauri::WebviewWindow) -> Result<(), String> {
    delivery::act(window, None).await
}

#[tauri::command]
pub async fn achbit_open_completion(
    window: tauri::WebviewWindow,
    session_id: String,
) -> Result<(), String> {
    delivery::act(window, Some(session_id)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reminder_navigation_preserves_identity_and_uses_a_browser_loadable_origin() {
        let reminder = Reminder {
            session_id: "session:long-identity-1234567890".into(),
            title: "任务已完成".into(),
            body: "标题 & details? #1".into(),
            open_label: "查看会话".into(),
            dismiss_label: "关闭提醒".into(),
            foreground_sound: false,
            appearance: Some("{\"dark\":true}".into()),
        };
        let url = reminder_url(&reminder).unwrap();
        #[cfg(windows)]
        {
            assert_eq!(url.scheme(), "http");
            assert_eq!(url.host_str(), Some("achbit-gui.localhost"));
        }
        #[cfg(not(windows))]
        {
            assert_eq!(url.scheme(), crate::APP_ASSET_SCHEME);
            assert_eq!(url.host_str(), Some("localhost"));
        }
        assert!(crate::trusted_app_navigation(&url));
        assert_eq!(url.path(), "/completion.html");
        let query: std::collections::BTreeMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(query["session"], reminder.session_id);
        assert_eq!(query["title"], reminder.title);
        assert_eq!(query["body"], reminder.body);
        assert_eq!(query["open"], reminder.open_label);
        assert_eq!(query["dismiss"], reminder.dismiss_label);
        assert_eq!(query["appearance"], reminder.appearance.unwrap());
        assert!(url.fragment().is_none());
    }

    #[test]
    fn workbench_receives_only_the_failed_notification_channels() {
        use serde_json::json;
        assert!(delivery_result(Ok(()), Ok(())).is_ok());
        for (sound, popup) in [(true, false), (false, true), (true, true)] {
            let result = delivery_result(
                if sound { Err("device".into()) } else { Ok(()) },
                if popup { Err("monitor".into()) } else { Ok(()) },
            );
            assert_eq!(
                serde_json::to_value(result.unwrap_err()).unwrap(),
                json!({ "sound": sound.then_some("device"), "popup": popup.then_some("monitor") })
            );
        }
    }

    #[test]
    fn foreground_sound_is_optional_and_background_reminders_remain_enabled() {
        assert_eq!(completion_delivery(true, false), (false, false));
        assert_eq!(completion_delivery(true, true), (true, false));
        assert_eq!(completion_delivery(false, false), (true, true));
        assert_eq!(completion_delivery(false, true), (true, true));
        let reminder: Reminder = serde_json::from_value(serde_json::json!({
            "sessionId": "test", "title": "done", "body": "task", "openLabel": "open", "dismissLabel": "close"
        })).unwrap();
        assert!(!reminder.foreground_sound);
    }
}
