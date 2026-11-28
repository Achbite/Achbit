use serde::Deserialize;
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

/// GUI presentation only: the caller observes the canonical completed run.
#[tauri::command]
pub async fn achbit_notify_completed(
    app: tauri::AppHandle,
    reminder: Reminder,
) -> Result<(), String> {
    let (sender, mut receiver) = tauri::async_runtime::channel(1);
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
        let _ = sender.try_send(result);
    })
    .map_err(|error| error.to_string())?;
    let (play_sound, popup) = receiver
        .recv()
        .await
        .ok_or("completion_callback_closed")??;
    // Popup failures do not suppress an independently requested sound.
    let audio = if play_sound {
        tauri::async_runtime::spawn_blocking(crate::completion_sound::play)
            .await
            .map_err(|error| error.to_string())?
    } else {
        Ok(())
    };
    match (audio, popup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(audio), Err(popup)) => Err(format!("{audio}; {popup}")),
    }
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
