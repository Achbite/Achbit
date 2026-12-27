//! Native activity presentation shared by both adapters. The skin only receives the pose.
use crate::desktop_pet::{self as pet, ActiveSession};
use std::cell::RefCell;
use tauri::Manager;

mod controls;
#[cfg(any(windows, test))]
pub(super) use controls::ac_quick_layout;
#[cfg(windows)]
pub(super) use controls::{ac_quick_can_send, ac_quick_leave};

#[derive(Clone, Default, PartialEq, serde::Serialize)]
pub(super) struct Activity {
    #[serde(skip)]
    id: String,
    pub title: String,
    pub status: String,
    pub badge: String,
    pub expanded: bool,
}

impl Activity {
    fn update(&mut self, sessions: &[ActiveSession]) {
        // The catalog already puts decisions first and supplies group headings.
        let Some(first) = sessions.first() else {
            *self = Self::default();
            return;
        };
        // Do not expose a different title if the previous card goes away.
        self.expanded &= self.id == first.id;
        self.id.clone_from(&first.id);
        self.title
            .clone_from(first.card_title.as_ref().unwrap_or(&first.label));
        self.status = first.heading.clone().unwrap_or_default();
        self.badge = match sessions.len() {
            100.. => "99+".into(),
            n => n.to_string(),
        };
    }

    fn toggle(&mut self) -> bool {
        self.expanded = !self.id.is_empty() && !self.expanded;
        self.expanded
    }
}

thread_local! {
    static CURRENT: RefCell<Activity> = RefCell::default();
}

pub(super) fn update(sessions: &[ActiveSession]) {
    CURRENT.with_borrow_mut(|a| a.update(sessions));
}

pub(super) fn activity() -> Activity {
    CURRENT.with_borrow(Clone::clone)
}

#[cfg_attr(target_os = "macos", no_mangle)]
pub(super) extern "C" fn ac_quick_toggle() -> bool {
    CURRENT.with_borrow_mut(Activity::toggle)
}

#[cfg_attr(target_os = "macos", no_mangle)]
pub(super) extern "C" fn ac_quick_hide_card() {
    CURRENT.with_borrow_mut(|a| a.expanded = false);
}

#[cfg_attr(target_os = "macos", no_mangle)]
pub(super) extern "C" fn ac_quick_open_card() {
    let current = activity();
    if let Some(app) = super::APP.get().filter(|_| current.expanded) {
        pet::selected(app, &format!("{}session/{}", pet::MENU, current.id));
    }
}

#[cfg_attr(target_os = "macos", no_mangle)]
pub(super) extern "C" fn ac_quick_list() {
    let Some(app) = super::APP.get() else { return };
    let Some(window) = app.get_webview_window(pet::LABEL) else {
        return;
    };
    // The visible macOS panel resizes independently of its hidden Tauri window.
    let host = app.state::<pet::PetHost>();
    let Some(size) = host.0.lock().unwrap().appearance.as_ref().map(|a| a.size) else {
        return;
    };
    let Ok(frame) = pet::Frame::new(size) else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        if let Err(error) =
            pet::achbit_pet_menu(window, host, false, [frame.width / 2., frame.height], true).await
        {
            eprintln!("pet_activity_menu: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_is_opt_in_and_never_follows_a_different_chat() {
        let mut view = Activity::default();
        assert!(!view.toggle());
        let mut first = ActiveSession {
            id: "one".into(),
            label: "Plan".into(),
            heading: Some("Waiting".into()),
            card_title: None,
        };
        view.update(&vec![first.clone(); 100]);
        assert!(!view.expanded);
        assert_eq!(view.badge, "99+");
        assert!(view.toggle());
        first.heading = Some("Working".into());
        view.update(&[first.clone()]);
        assert!(view.expanded);
        assert_eq!(
            (&*view.title, &*view.status, &*view.badge),
            ("Plan", "Working", "1")
        );
        assert!(serde_json::to_value(&view).unwrap().get("id").is_none());
        first.id = "two".into();
        view.update(&[first]);
        assert!(!view.expanded);
        assert!(view.toggle());
        view.update(&[]);
        assert!(!view.expanded && view.title.is_empty() && view.badge.is_empty());
    }

    #[test]
    fn the_card_uses_the_first_sessions_title_or_its_legacy_menu_label() {
        let mut sessions: Vec<ActiveSession> = serde_json::from_value(serde_json::json!([
            {"id": "one", "label": "Review…", "cardTitle": "Review the layout of the first chat"},
            {"id": "two", "label": "Another chat"}
        ]))
        .unwrap();
        let mut view = Activity::default();
        view.update(&sessions);
        assert_eq!(view.title, "Review the layout of the first chat");
        assert!(view.toggle());
        sessions[0].card_title = Some("Review the layout of the second panel".into());
        view.update(&sessions);
        assert!(view.expanded);
        assert_eq!(view.title, "Review the layout of the second panel");
        view.update(&sessions[1..]);
        assert!(!view.expanded);
        assert_eq!(view.title, "Another chat");
    }

    #[test]
    fn activity_and_composer_share_width_and_leave_space_for_multiline_errors() {
        let compact = ac_quick_layout(1024., false, 0., true, false, true);
        assert_eq!((compact.width, compact.height), (120., 40.));
        let preview = ac_quick_layout(1024., false, 0., false, true, true);
        assert_eq!((preview.width, preview.height), (332., 108.));
        let composer = ac_quick_layout(1024., true, 24., false, true, false);
        assert_eq!((composer.width, composer.bar_height), (preview.width, 44.));
        let wrapped = ac_quick_layout(300., true, 104., true, true, false);
        assert_eq!(
            (wrapped.width, wrapped.card_top, wrapped.height),
            (300., 158., 214.)
        );
    }
}
