//! A single, non-focusing companion for the workbench. The secondary webview
//! receives presentation state only. Settings and Host access stay in main.
use serde::{Deserialize, Serialize};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};
use tauri::{
    ipc::Channel,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
    AppHandle, Emitter, Manager, Monitor, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

pub(crate) const LABEL: &str = "desktop-pet";
mod geometry;
use geometry::{Bounds, Frame, ScreenAnchor};
const MENU: &str = "desktop-pet/";

#[cfg(target_os = "macos")]
mod panel;
#[cfg(any(windows, target_os = "macos"))]
pub(crate) mod quick;

#[derive(Clone, Deserialize)]
struct Choice {
    value: String,
    label: String,
}

#[derive(Clone, Deserialize)]
struct ActiveSession {
    id: String,
    label: String,
    heading: Option<String>,
    #[cfg(any(windows, target_os = "macos"))]
    #[serde(rename = "cardTitle")]
    card_title: Option<String>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Appearance {
    id: String,
    #[serde(default = "original_size")]
    size: u16,
    language: String,
    baseline: String,
    choices: Vec<Choice>,
    sessions: Vec<ActiveSession>,
}

fn original_size() -> u16 {
    100
}

impl Appearance {
    // The bell, count, titles and navigation IDs stay in the native controls.
    fn view(&self) -> Update {
        Update::Appearance {
            id: self.id.clone(),
            size: self.size,
            language: self.language.clone(),
            baseline: self.baseline.clone(),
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
        size: u16,
        language: String,
        baseline: String,
    },
    Typing(Typing),
    Sleeping(bool),
}

#[derive(Default)]
struct Pet {
    instance: String,
    appearance: Option<Appearance>,
    updates: Option<Channel<Update>>,
    placement: Option<(ScreenAnchor, [f64; 2])>,
    on_failure: Option<Channel<String>>,
}

impl Pet {
    fn take_current(&mut self, instance: &str) -> Option<Self> {
        if self.instance != instance || self.appearance.is_none() {
            return None;
        }
        Some(std::mem::take(self))
    }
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

fn create(app: &AppHandle, instance: &str, frame: Frame) -> Result<(), String> {
    let mut url = crate::bundled_app_url("pet.html")?;
    url.query_pairs_mut().append_pair("instance", instance);
    #[cfg(windows)]
    url.query_pairs_mut().append_pair("hover", "native");
    let builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::External(url.clone()))
        .title("Achbit Pet")
        .inner_size(frame.width, frame.height)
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
    // A frameless Win32 window still inherits the application menu and its height.
    #[cfg(windows)]
    {
        window.remove_menu().map_err(|e| e.to_string())?;
        quick::install(&window)?;
    }
    #[cfg(target_os = "macos")]
    panel::attach(&window)?;
    #[cfg(not(target_os = "macos"))]
    let _ = window;
    Ok(())
}

fn destroy(app: &AppHandle) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    panel::detach();
    #[cfg(windows)]
    quick::remove();
    if let Some(window) = app.get_webview_window(LABEL) {
        window.destroy().map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn report_failure(app: &AppHandle, instance: &str, mut error: String) -> String {
    let host = app.state::<PetHost>();
    let failed = host.0.lock().unwrap().take_current(instance);
    let Some(failed) = failed else { return error };
    if let Err(cleanup) = destroy(app) {
        error.push_str(&format!("; pet_window_cleanup_failed: {cleanup}"));
    }
    if let Some(channel) = failed.on_failure {
        if let Err(report) = channel.send(error.clone()) {
            error.push_str(&format!("; pet_failure_notification_failed: {report}"));
        }
    }
    error
}

fn configure(
    app: &AppHandle,
    appearance: Option<Appearance>,
    on_failure: Channel<String>,
) -> Result<(), String> {
    static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);
    let host = app.state::<PetHost>();
    let Some(appearance) = appearance else {
        *host.0.lock().unwrap() = Pet::default();
        return destroy(app);
    };
    #[cfg(any(windows, target_os = "macos"))]
    quick::update(&appearance);
    let frame = Frame::new(appearance.size)?;
    let exists = app.get_webview_window(LABEL).is_some();
    if !exists || host.0.lock().unwrap().appearance.is_none() {
        // Retry cleanup if a previous failed window could not be destroyed.
        if exists {
            destroy(app)?;
        }
        let instance = NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed).to_string();
        *host.0.lock().unwrap() = Pet {
            instance: instance.clone(),
            appearance: Some(appearance),
            updates: None,
            placement: None,
            on_failure: Some(on_failure),
        };
        create(app, &instance, frame).map_err(|error| report_failure(app, &instance, error))
    } else {
        let view = appearance.view();
        let (instance, resize) = {
            let mut pet = host.0.lock().unwrap();
            let resize = pet
                .appearance
                .as_ref()
                .filter(|old| old.size != appearance.size)
                .and_then(|_| pet.placement.clone());
            pet.appearance = Some(appearance);
            pet.on_failure = Some(on_failure);
            (pet.instance.clone(), resize)
        };
        if let Some((anchor, position)) = resize {
            let window = app.get_webview_window(LABEL).ok_or("pet_window_replaced")?;
            placement_monitor(&window, &anchor)
                .and_then(|screen| place(&window, &screen, frame, position, None))
                .map_err(|error| report_failure(app, &instance, error))?;
        }
        host.send(view)
            .map_err(|error| report_failure(app, &instance, error))
    }
}

#[tauri::command]
pub(crate) async fn achbit_desktop_pet(
    app: AppHandle,
    appearance: Option<Appearance>,
    on_failure: Channel<String>,
) -> Result<(), String> {
    let handle = app.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(configure(&handle, appearance, on_failure));
    })
    .map_err(|e| e.to_string())?;
    rx.await.map_err(|_| "pet_window_callback_closed")?
}

#[tauri::command]
pub(crate) fn achbit_pet_typing(host: State<'_, PetHost>, action: Typing) -> Result<(), String> {
    host.send(Update::Typing(action))
}

impl From<&Monitor> for ScreenAnchor {
    fn from(screen: &Monitor) -> Self {
        let origin = screen.position();
        Self {
            name: screen.name().filter(|name| !name.is_empty()).cloned(),
            origin: [origin.x, origin.y],
        }
    }
}

fn main_monitor(window: &WebviewWindow) -> Result<Monitor, String> {
    let main = window.get_window("main").ok_or("main_window_unavailable")?;
    if let Some(screen) = main.current_monitor().map_err(|e| e.to_string())? {
        return Ok(screen);
    }
    main.primary_monitor()
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "pet_monitor_unavailable".into())
}

// The hidden Tauri window on macOS does not follow the visible panel. Resolve
// the last visible display again: its work area and scale may have changed.
fn placement_monitor(window: &WebviewWindow, anchor: &ScreenAnchor) -> Result<Monitor, String> {
    let screens = window.available_monitors().map_err(|e| e.to_string())?;
    let anchors: Vec<_> = screens.iter().map(ScreenAnchor::from).collect();
    match anchor.index_in(&anchors) {
        Some(index) => Ok(screens[index].clone()),
        None => main_monitor(window),
    }
}

fn axis(origin: f64, extent: f64, size: f64, saved: f64, dragged: Option<f64>) -> (f64, f64) {
    let range = (extent - size).max(0.);
    let fraction = match dragged {
        Some(px) if range > 0. => (px - origin) / range,
        _ => saved,
    }
    .clamp(0., 1.);
    ((origin + range * fraction).round(), fraction)
}

#[derive(Clone, Copy)]
struct Drag {
    top_left: [f64; 2],
    scale: f64,
    dropped: bool,
}

impl Drag {
    fn new(cursor: [f64; 2], grab: [f64; 2], scale: f64, dropped: bool) -> Self {
        Self {
            top_left: [cursor[0] - grab[0] * scale, cursor[1] - grab[1] * scale],
            scale,
            dropped,
        }
    }
}

fn work_bounds(screen: &Monitor, cursor_scale: f64) -> Bounds {
    let area = screen.work_area();
    // Cocoa uses global points but reports each work area at its own scale.
    let factor = if cfg!(target_os = "macos") {
        cursor_scale / screen.scale_factor()
    } else {
        1.
    };
    Bounds::new(
        (area.position.x as f64 * factor).round(),
        (area.position.y as f64 * factor).round(),
        (area.size.width as f64 * factor).round(),
        (area.size.height as f64 * factor).round(),
    )
}

fn place(
    window: &WebviewWindow,
    monitor: &Monitor,
    frame: Frame,
    saved: [f64; 2],
    drag: Option<Drag>,
) -> Result<[f64; 2], String> {
    let area = monitor.work_area();
    let scale = drag.map_or(monitor.scale_factor(), |d| d.scale);
    let width = (frame.width * scale).ceil();
    let height = (frame.height * scale).ceil();
    let (mut x, fx) = axis(
        area.position.x.into(),
        area.size.width.into(),
        width,
        saved[0],
        drag.map(|d| d.top_left[0]),
    );
    let (mut y, fy) = axis(
        area.position.y.into(),
        area.size.height.into(),
        height,
        saved[1],
        drag.map(|d| d.top_left[1]),
    );
    // Keep the grab under the pointer across a shared edge. A drop, resize
    // or restore still belongs entirely to one display's work area.
    if let Some(held) = drag.filter(|d| !d.dropped) {
        let [left, top] = held.top_left.map(f64::round);
        if [left, top] != [x, y] {
            let pet = Bounds::new(left, top, width, height);
            let current = work_bounds(monitor, scale);
            let screens = window.available_monitors().map_err(|e| e.to_string())?;
            if screens
                .iter()
                .any(|s| pet.fits_across(current, work_bounds(s, scale)))
            {
                (x, y) = (left, top);
            }
        }
    }
    #[cfg(target_os = "macos")]
    panel::place(window, x / scale, y / scale, frame)?;
    #[cfg(not(target_os = "macos"))]
    if drag.is_none() {
        window
            .set_size(tauri::LogicalSize::new(frame.width, frame.height))
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "macos"))]
    window
        .set_position(tauri::PhysicalPosition::new(x as i32, y as i32))
        .map_err(|e| e.to_string())?;
    let position = [fx, fy];
    window.state::<PetHost>().0.lock().unwrap().placement =
        Some((ScreenAnchor::from(monitor), position));
    Ok(position)
}

#[tauri::command]
pub(crate) fn achbit_pet_ready(
    window: WebviewWindow,
    instance: String,
    updates: Channel<Update>,
    position: Option<[f64; 2]>,
) -> Result<(), String> {
    // The label is reused after a replacement. A late ready invocation from
    // the former page must not install its channel or tear down the new page.
    let host = window.state::<PetHost>();
    let appearance = {
        let pet = host.0.lock().unwrap();
        if pet.instance != instance {
            return Err("pet_window_replaced".into());
        }
        pet.appearance.clone().ok_or("pet_disabled")?
    };
    show(&window, &appearance, &updates, position)
        .map_err(|error| report_failure(window.app_handle(), &instance, error))?;
    let mut pet = host.0.lock().unwrap();
    if pet.instance != instance {
        return Err("pet_window_replaced".into());
    }
    pet.updates = Some(updates);
    Ok(())
}

fn show(
    window: &WebviewWindow,
    appearance: &Appearance,
    updates: &Channel<Update>,
    position: Option<[f64; 2]>,
) -> Result<(), String> {
    let monitor = main_monitor(window)?;
    place(
        window,
        &monitor,
        Frame::new(appearance.size)?,
        position.unwrap_or([0.94, 0.86]),
        None,
    )?;
    updates.send(appearance.view()).map_err(|e| e.to_string())?;
    #[cfg(not(target_os = "macos"))]
    window.show().map_err(|e| e.to_string())?;
    Ok(())
}

// The skin reports a boundary crossing only. The draft and the submission
// commands never cross the desktop-pet webview's IPC boundary.
#[cfg(windows)]
#[tauri::command]
pub(crate) fn achbit_pet_hover(host: State<'_, PetHost>, instance: String, inside: bool) {
    if host.0.lock().unwrap().instance == instance {
        quick::hover(inside);
    }
}

#[tauri::command]
pub(crate) fn achbit_pet_drag(
    window: WebviewWindow,
    grab: Option<[f64; 2]>,
    dropped: bool,
) -> Result<[f64; 2], String> {
    let host = window.state::<PetHost>();
    let pet = host.0.lock().unwrap();
    let frame = Frame::new(pet.appearance.as_ref().ok_or("pet_disabled")?.size)?;
    let Some(grab) = grab else {
        // Capture was lost. Use the last clamped placement even if the cursor
        // has already moved to another display.
        let (anchor, position) = pet.placement.clone().ok_or("pet_monitor_unavailable")?;
        drop(pet);
        let screen = placement_monitor(&window, &anchor)?;
        return place(&window, &screen, frame, position, None);
    };
    drop(pet);
    if !frame.contains(grab) {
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
    let move_at = |factor| {
        let drag = Drag::new([cursor.x, cursor.y], grab, factor, dropped);
        place(&window, &monitor, frame, [0., 0.], Some(drag))
    };
    // Drops are parked on the pointer's display. Cocoa moves the panel in
    // global points, so its conversion uses that display's scale throughout.
    if dropped || cfg!(target_os = "macos") {
        return move_at(scale);
    }
    // An off-center grab can cross the seam before or after the window does.
    // Re-anchor the same sample if moving it changed the window's actual DPI.
    let before = window.scale_factor().map_err(|e| e.to_string())?;
    let position = move_at(before)?;
    let after = window.scale_factor().map_err(|e| e.to_string())?;
    if after != before {
        return move_at(after);
    }
    Ok(position)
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
        // Shells without a native toolbar still need a way to reach the same
        // opt-in chat list. Keep titles out of the skin and the top-level menu.
        let fallback = !cfg!(any(windows, target_os = "macos")) && !appearance.sessions.is_empty();
        if sessions_only || fallback {
            let submenu = if sessions_only {
                None
            } else {
                Some(tauri::menu::Submenu::new(
                    &window,
                    label("native.pet.quick.activities"),
                    true,
                )?)
            };
            let append = |item: &MenuItem<tauri::Wry>| match &submenu {
                Some(chats) => chats.append(item),
                None => menu.append(item),
            };
            for session in &appearance.sessions {
                if let Some(heading) = &session.heading {
                    append(&MenuItem::new(
                        &window,
                        heading.replace('&', "&&"),
                        false,
                        None::<&str>,
                    )?)?;
                }
                append(&MenuItem::with_id(
                    &window,
                    format!("{MENU}session/{}", session.id),
                    session.label.replace('&', "&&"),
                    true,
                    None::<&str>,
                )?)?;
            }
            if let Some(chats) = submenu {
                menu.append(&chats)?;
                menu.append(&PredefinedMenuItem::separator(&window)?)?;
            } else {
                return Ok(());
            }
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
            size: 175,
            language: "zh-CN".into(),
            baseline: "waiting".into(),
            choices: vec![],
            sessions: vec![ActiveSession {
                id: "session:one".into(),
                label: "private".into(),
                heading: Some("Waiting for approval".into()),
                #[cfg(any(windows, target_os = "macos"))]
                card_title: Some("private card title".into()),
            }],
        };
        assert_eq!(
            serde_json::to_value(appearance.view()).unwrap(),
            serde_json::json!({
                "appearance":{"id":"jiangyuan","size":175,"language":"zh-CN","baseline":"waiting"}
            })
        );
        assert!(appearance.active_session("session:one"));
        appearance.sessions[0].id = "session:two".into();
        assert!(!appearance.active_session("session:one"));
        assert!(!appearance.active_session(""));
        assert!(appearance.active_session("session:two"));
    }

    #[test]
    fn failure_only_retires_the_window_that_reported_it() {
        let mut pet = Pet {
            instance: "new".into(),
            appearance: Some(Appearance {
                id: "ahuang".into(),
                size: 100,
                language: "en-US".into(),
                baseline: "rest".into(),
                choices: vec![],
                sessions: vec![],
            }),
            ..Pet::default()
        };
        assert!(pet.take_current("old").is_none());
        let failed = pet.take_current("new").unwrap();
        assert_eq!(failed.appearance.unwrap().id, "ahuang");
        assert!(pet.appearance.is_none());
        assert!(pet.take_current("new").is_none());
    }

    #[test]
    fn off_center_grab_tracks_the_window_scale_until_the_pet_is_parked() {
        // The pointer is on the 100% screen while the pet is still at 150%.
        let cursor = [3850., 1050.];
        let grab = [60., 52.];
        let held = Drag::new(cursor, grab, 1.5, false);
        assert_eq!(held.top_left, [3760., 972.]);

        let resized = Drag::new(cursor, grab, 1., false);
        assert_eq!(resized.top_left, [3790., 998.]);
        assert_eq!(
            axis(3840., 3840., 85., 0., Some(resized.top_left[0])),
            (3840., 0.)
        );

        let returning = Drag::new([3830., 1080.], [26., 53.], 1., false);
        assert_eq!(returning.top_left, [3804., 1027.]);
    }

    #[test]
    fn desktop_pet_stays_reachable_and_restores_a_relative_drop() {
        let large = Frame::new(200).unwrap();
        assert_eq!(axis(-1920., 1920., large.width * 2., 1., None), (-272., 1.));
        assert_eq!(
            axis(24., 800., large.height * 2., 1., Some(1000.)),
            (580., 1.)
        );
        assert_eq!(axis(-1920., 1920., 68., 0., Some(-2000.)), (-1920., 0.));
        assert_eq!(axis(-1920., 1920., 68., 0., Some(-20.)), (-68., 1.));
        let (_, saved) = axis(48., 944., 144., 0., Some(248.));
        assert_eq!(axis(24., 472., 72., saved, None), (124., 0.25));
        assert_eq!(axis(20., 60., 72., 0., Some(400.)), (20., 0.));
    }
}
