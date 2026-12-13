//! A single, non-focusing companion for the workbench. The secondary webview
//! receives presentation state only. Settings and Host access stay in main.
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::{
    ipc::Channel,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
    AppHandle, Emitter, Manager, Monitor, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

pub(crate) const LABEL: &str = "desktop-pet";
const WIDTH: f64 = 68.;
const HEIGHT: f64 = 72.;
const MENU: &str = "desktop-pet/";

#[cfg(target_os = "macos")]
mod panel;

#[derive(Clone, Deserialize)]
struct Choice {
    value: String,
    label: String,
}

#[derive(Clone, Deserialize)]
struct ActiveSession {
    id: String,
    label: String,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Appearance {
    id: String,
    language: String,
    baseline: String,
    choices: Vec<Choice>,
    sessions: Vec<ActiveSession>,
}

impl Appearance {
    // The badge gets a count. Titles and navigation IDs stay in the native menu.
    fn view(&self) -> Update {
        Update::Appearance {
            id: self.id.clone(),
            language: self.language.clone(),
            baseline: self.baseline.clone(),
            active_count: self.sessions.len(),
        }
    }

    fn active_session(&self, id: &str) -> bool {
        !id.is_empty() && self.sessions.iter().any(|session| session.id == id)
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Typing {
    Input,
    CompositionStart,
    CompositionEnd,
    FocusOut,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Update {
    Appearance {
        id: String,
        language: String,
        baseline: String,
        #[serde(rename = "activeCount")]
        active_count: usize,
    },
    Typing(Typing),
    Sleeping(bool),
}

#[derive(Default)]
struct Pet {
    appearance: Option<Appearance>,
    updates: Option<Channel<Update>>,
}

#[derive(Default)]
pub(crate) struct PetHost(Mutex<Pet>);

impl PetHost {
    fn send(&self, message: Update) -> Result<(), String> {
        let channel = self.0.lock().unwrap().updates.clone();
        if let Some(channel) = channel {
            channel.send(message).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

fn create(app: &AppHandle) -> Result<(), String> {
    let url = crate::bundled_app_url("pet.html")?;
    let builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::External(url.clone()))
        .title("Achbit Pet")
        .inner_size(WIDTH, HEIGHT)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .closable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible_on_all_workspaces(true)
        .focused(false)
        .focusable(false)
        .accept_first_mouse(true)
        .visible(false)
        .disable_drag_drop_handler()
        .on_navigation(move |next| next == &url);
    #[cfg(feature = "debug-control")]
    let builder =
        builder.initialization_script_for_all_frames(
            crate::native_browser::debug::initialization_script(),
        );
    let window = builder.build().map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    panel::attach(&window)?;
    #[cfg(not(target_os = "macos"))]
    let _ = window;
    Ok(())
}

fn configure(app: &AppHandle, appearance: Option<Appearance>) -> Result<(), String> {
    let host = app.state::<PetHost>();
    let window = app.get_webview_window(LABEL);
    let Some(appearance) = appearance else {
        *host.0.lock().unwrap() = Pet::default();
        #[cfg(target_os = "macos")]
        panel::detach();
        if let Some(window) = window {
            window.destroy().map_err(|e| e.to_string())?;
        }
        return Ok(());
    };
    if window.is_none() {
        *host.0.lock().unwrap() = Pet {
            appearance: Some(appearance),
            updates: None,
        };
        create(app)
    } else {
        let view = appearance.view();
        host.0.lock().unwrap().appearance = Some(appearance);
        host.send(view)
    }
}

#[tauri::command]
pub(crate) async fn achbit_desktop_pet(
    app: AppHandle,
    appearance: Option<Appearance>,
) -> Result<(), String> {
    let handle = app.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(configure(&handle, appearance));
    })
    .map_err(|e| e.to_string())?;
    rx.await.map_err(|_| "pet_window_callback_closed")?
}

#[tauri::command]
pub(crate) fn achbit_pet_typing(host: State<'_, PetHost>, action: Typing) -> Result<(), String> {
    host.send(Update::Typing(action))
}

// Persist only relative coordinates in the pet's own view. Work areas can have
// negative origins and distinct scales. Always keep the whole frame reachable.
fn axis(origin: f64, extent: f64, size: f64, saved: f64, dragged: Option<f64>) -> (f64, f64) {
    let range = (extent - size).max(0.);
    let fraction = match dragged {
        Some(px) if range > 0. => (px - origin) / range,
        _ => saved,
    }
    .clamp(0., 1.);
    ((origin + range * fraction).round(), fraction)
}

fn place(
    window: &WebviewWindow,
    monitor: &Monitor,
    saved: [f64; 2],
    dragged: Option<[f64; 2]>,
) -> Result<[f64; 2], String> {
    let area = monitor.work_area();
    let scale = monitor.scale_factor();
    let (x, fx) = axis(
        area.position.x.into(),
        area.size.width.into(),
        WIDTH * scale,
        saved[0],
        dragged.map(|p| p[0]),
    );
    let (y, fy) = axis(
        area.position.y.into(),
        area.size.height.into(),
        HEIGHT * scale,
        saved[1],
        dragged.map(|p| p[1]),
    );
    #[cfg(target_os = "macos")]
    panel::place(window, x / scale, y / scale)?;
    #[cfg(not(target_os = "macos"))]
    window
        .set_position(tauri::PhysicalPosition::new(x as i32, y as i32))
        .map_err(|e| e.to_string())?;
    Ok([fx, fy])
}

#[tauri::command]
pub(crate) fn achbit_pet_ready(
    window: WebviewWindow,
    host: State<'_, PetHost>,
    updates: Channel<Update>,
    position: Option<[f64; 2]>,
) -> Result<(), String> {
    let appearance = {
        let mut pet = host.0.lock().unwrap();
        let appearance = pet.appearance.clone().ok_or("pet_disabled")?;
        pet.updates = Some(updates);
        appearance
    };
    let main = window.get_window("main").ok_or("main_window_unavailable")?;
    let monitor = main
        .current_monitor()
        .map_err(|e| e.to_string())?
        .or_else(|| main.primary_monitor().ok().flatten())
        .ok_or("pet_monitor_unavailable")?;
    place(&window, &monitor, position.unwrap_or([0.94, 0.86]), None)?;
    host.send(appearance.view())?;
    #[cfg(not(target_os = "macos"))]
    window.show().map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub(crate) fn achbit_pet_drag(window: WebviewWindow, grab: [f64; 2]) -> Result<[f64; 2], String> {
    if !(0. ..=WIDTH).contains(&grab[0]) || !(0. ..=HEIGHT).contains(&grab[1]) {
        return Err("pet_grab_out_of_bounds".into());
    }
    let cursor = window.cursor_position().map_err(|e| e.to_string())?;
    // Tao's Cocoa cursor is scaled with the primary screen, but monitor lookup
    // uses global logical points. Other desktops report physical coordinates.
    #[cfg(target_os = "macos")]
    let cursor = cursor.to_logical::<f64>(
        window
            .primary_monitor()
            .map_err(|e| e.to_string())?
            .ok_or("pet_monitor_unavailable")?
            .scale_factor(),
    );
    let monitor = window
        .monitor_from_point(cursor.x, cursor.y)
        .map_err(|e| e.to_string())?
        .or_else(|| window.current_monitor().ok().flatten())
        .ok_or("pet_monitor_unavailable")?;
    let scale = monitor.scale_factor();
    #[cfg(target_os = "macos")]
    let cursor = cursor.to_physical::<f64>(scale);
    let top_left = [cursor.x - grab[0] * scale, cursor.y - grab[1] * scale];
    place(&window, &monitor, [0., 0.], Some(top_left))
}

#[tauri::command]
pub(crate) async fn achbit_pet_menu(
    window: WebviewWindow,
    host: State<'_, PetHost>,
    sleeping: bool,
    anchor: [f64; 2],
    sessions_only: bool,
) -> Result<(), String> {
    let appearance = host
        .0
        .lock()
        .unwrap()
        .appearance
        .clone()
        .ok_or("pet_disabled")?;
    if sessions_only && appearance.sessions.is_empty() {
        return Ok(());
    }
    let pack = crate::native_ui::language_pack(&appearance.language);
    let label = |key: &str| pack["messages"][key].as_str().unwrap_or_default();
    let menu = Menu::new(&window).map_err(|e| e.to_string())?;
    let build = || -> tauri::Result<()> {
        if sessions_only {
            for session in &appearance.sessions {
                menu.append(&MenuItem::with_id(
                    &window,
                    format!("{MENU}session/{}", session.id),
                    session.label.replace('&', "&&"),
                    true,
                    None::<&str>,
                )?)?;
            }
            return Ok(());
        }
        let action = if sleeping { "wake" } else { "sleep" };
        menu.append(&MenuItem::with_id(
            &window,
            format!("{MENU}{action}"),
            label(&format!("pet.menu.{action}")),
            appearance.baseline == "rest",
            None::<&str>,
        )?)?;
        menu.append(&PredefinedMenuItem::separator(&window)?)?;
        for choice in &appearance.choices {
            menu.append(&CheckMenuItem::with_id(
                &window,
                format!("{MENU}select/{}", choice.value),
                choice.label.replace('&', "&&"),
                true,
                appearance.id == choice.value,
                None::<&str>,
            )?)?;
        }
        menu.append(&PredefinedMenuItem::separator(&window)?)?;
        menu.append(&MenuItem::with_id(
            &window,
            format!("{MENU}select/off"),
            label("pet.menu.off"),
            true,
            None::<&str>,
        )?)
    };
    build().map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    return panel::popup(&window, menu, anchor);
    #[cfg(not(target_os = "macos"))]
    window
        .popup_menu_at(&menu, tauri::LogicalPosition::new(anchor[0], anchor[1]))
        .map_err(|e| e.to_string())
}

pub(crate) fn selected(app: &AppHandle, id: &str) {
    let Some(action) = id.strip_prefix(MENU) else {
        return;
    };
    let host = app.state::<PetHost>();
    let result = match action {
        "sleep" | "wake" => host.send(Update::Sleeping(action == "sleep")),
        _ if action.starts_with("session/") => {
            // A menu may outlive the run that populated it. Never navigate
            // by a list index or reuse a stale item for a different session.
            let id = &action["session/".len()..];
            if !host
                .0
                .lock()
                .unwrap()
                .appearance
                .as_ref()
                .is_some_and(|a| a.active_session(id))
            {
                return;
            }
            crate::reveal_session(app, id)
        }
        _ => {
            let Some(value) = action.strip_prefix("select/") else {
                return;
            };
            app.emit_to("main", "achbit:pet-select", value)
                .map_err(|e| e.to_string())
        }
    };
    if let Err(error) = result {
        eprintln!("pet_menu_action: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pet_projection_hides_titles_and_stale_menu_items_cannot_retarget() {
        let mut appearance = Appearance {
            id: "jiangyuan".into(),
            language: "zh-CN".into(),
            baseline: "waiting".into(),
            choices: vec![],
            sessions: vec![ActiveSession {
                id: "session:one".into(),
                label: "private".into(),
            }],
        };
        assert_eq!(
            serde_json::to_value(appearance.view()).unwrap(),
            serde_json::json!({
                "appearance":{"id":"jiangyuan","language":"zh-CN","baseline":"waiting","activeCount":1}
            })
        );
        assert!(appearance.active_session("session:one"));
        appearance.sessions[0].id = "session:two".into();
        assert!(!appearance.active_session("session:one"));
        assert!(!appearance.active_session(""));
        assert!(appearance.active_session("session:two"));
    }

    #[test]
    fn desktop_pet_stays_reachable_and_restores_a_relative_drop() {
        assert_eq!(axis(-1920., 1920., 68., 0., Some(-2000.)), (-1920., 0.));
        assert_eq!(axis(-1920., 1920., 68., 0., Some(-20.)), (-68., 1.));
        let (_, saved) = axis(48., 944., 144., 0., Some(248.));
        assert_eq!(axis(24., 472., 72., saved, None), (124., 0.25));
        assert_eq!(axis(20., 60., 72., 0., Some(400.)), (20., 0.));
    }
}
