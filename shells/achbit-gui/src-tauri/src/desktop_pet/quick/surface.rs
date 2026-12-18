//! Native presentation shared by the two quick-composer adapters. The skin
//! receives only the activity count, never the card or the navigation target.
use crate::desktop_pet::{self as pet, ActiveSession};
use std::cell::RefCell;
use tauri::Manager;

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
        self.title.clone_from(&first.label);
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
    let Ok(size) = window.inner_size() else {
        return;
    };
    let Ok(scale) = window.scale_factor() else {
        return;
    };
    let size = size.to_logical::<f64>(scale);
    tauri::async_runtime::spawn(async move {
        if let Err(error) = pet::achbit_pet_menu(
            window,
            app.state::<pet::PetHost>(),
            false,
            [size.width / 2., size.height],
            true,
        )
        .await
        {
            eprintln!("pet_activity_menu: {error}");
        }
    });
}

// The button and the submit action must agree, including while text is marked.
#[cfg_attr(target_os = "macos", no_mangle)]
pub(super) extern "C" fn ac_quick_can_send(
    writing: bool,
    editable: bool,
    composing: bool,
    has_text: bool,
) -> bool {
    writing && editable && !composing && has_text
}

// Logical dimensions. Keep the toolbar and the editor centred on the same axis.
#[repr(C)]
pub(super) struct Layout {
    pub width: f64,
    pub height: f64,
    pub bar_width: f64,
    pub bar_height: f64,
    pub card_top: f64,
    pub card_height: f64,
}

#[cfg_attr(target_os = "macos", no_mangle)]
pub(super) extern "C" fn ac_quick_layout(
    available: f64,
    open: bool,
    text: f64,
    notice: bool,
    expanded: bool,
) -> Layout {
    let full = available.clamp(1., 332.);
    let bar_width = if open { full } else { full.min(120.) };
    let bar_height = if open {
        text.clamp(24., 104.) + 20. + if notice { 22. } else { 0. }
    } else {
        40.
    };
    let card_top = bar_height + 12.;
    let card_height = if expanded { 56. } else { 0. };
    Layout {
        width: if expanded { full } else { bar_width },
        height: if expanded {
            card_top + card_height
        } else {
            bar_height
        },
        bar_width,
        bar_height,
        card_top,
        card_height,
    }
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
    fn activity_and_composer_share_width_and_leave_space_for_multiline_errors() {
        let compact = ac_quick_layout(1024., false, 0., true, false);
        assert_eq!((compact.width, compact.height), (120., 40.));
        let preview = ac_quick_layout(1024., false, 0., false, true);
        assert_eq!((preview.width, preview.height), (332., 108.));
        let composer = ac_quick_layout(1024., true, 24., false, true);
        assert_eq!((composer.width, composer.bar_height), (preview.width, 44.));
        let wrapped = ac_quick_layout(300., true, 104., true, true);
        assert_eq!(
            (wrapped.width, wrapped.card_top, wrapped.height),
            (300., 158., 214.)
        );
    }
}
