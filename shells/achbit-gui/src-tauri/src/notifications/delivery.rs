use super::{
    notice_id, reminder_url,
    stack::{Layout, Stack},
    Reminder,
};
use std::{sync::Mutex, time::Duration};
use tauri::{
    Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

#[derive(Default)]
pub(crate) struct CompletionQueue(Mutex<Stack>);
fn with_stack<R>(app: &tauri::AppHandle, f: impl FnOnce(&mut Stack) -> R) -> R {
    let state = app.state::<CompletionQueue>();
    let mut stack = state
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f(&mut stack)
}
fn label(id: u64) -> String {
    format!("completion-reminder-{id}")
}
fn layout(app: &tauri::AppHandle) -> Result<Layout, String> {
    let main = app.get_window("main").ok_or("main_window_unavailable")?;
    let mon = main
        .current_monitor()
        .map_err(|e| e.to_string())?
        .or_else(|| main.primary_monitor().ok().flatten())
        .ok_or("completion_monitor_unavailable")?;
    let area = mon.work_area();
    Layout::for_area(
        area.position.x,
        area.position.y,
        area.size.width,
        area.size.height,
        mon.scale_factor(),
    )
    .ok_or_else(|| "completion_work_area_unavailable".into())
}
fn place(window: &WebviewWindow, l: Layout, i: usize) -> Result<(), String> {
    let size = PhysicalSize::new(l.w, l.h);
    let (x, y) = l.position(i);
    let pos = PhysicalPosition::new(x, y);
    if window.inner_size().map_err(|e| e.to_string())? != size {
        window.set_size(size).map_err(|e| e.to_string())?;
    }
    if window.outer_position().map_err(|e| e.to_string())? != pos {
        window.set_position(pos).map_err(|e| e.to_string())?;
    }
    Ok(())
}
fn create(
    app: &tauri::AppHandle,
    id: u64,
    r: &Reminder,
    l: Layout,
    i: usize,
) -> Result<(), String> {
    let builder = WebviewWindowBuilder::new(app, label(id), WebviewUrl::External(reminder_url(r)?))
        .title("Achbit")
        .inner_size(360., 116.)
        .decorations(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible_on_all_workspaces(true)
        .focused(false)
        .visible(false)
        .on_navigation(crate::trusted_app_navigation);
    #[cfg(target_os = "macos")]
    let builder = builder
        .accept_first_mouse(true)
        .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled);
    #[cfg(feature = "debug-control")]
    let builder =
        builder.initialization_script_for_all_frames(
            crate::native_browser::debug::initialization_script(),
        );
    let w = builder.build().map_err(|e| e.to_string())?;
    if let Err(e) = place(&w, l, i).and_then(|_| w.show().map_err(|e| e.to_string())) {
        let _ = w.destroy();
        return Err(e);
    }
    // The waiting queue owns neither a WebView nor a clock. Close/quit aborts this slot's timer.
    let handle = app.clone();
    let timer = tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(8)).await;
        let h = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            if let Err(e) = finish(&h, id) {
                eprintln!("completion_expiry: {e}")
            }
        });
    });
    with_stack(app, |q| {
        if let Some(slot) = q.visible.iter_mut().find(|s| s.id == id) {
            slot.timer = Some(timer)
        } else {
            timer.abort()
        }
    });
    Ok(())
}

// Called on the GUI event loop. Never hold the queue lock across a window API (Destroyed can re-enter).
fn arrange(app: &tauri::AppHandle, l: Layout) -> Result<(), String> {
    let (retired, visible) = with_stack(app, |q| {
        (q.fit(l), q.visible.iter().map(|s| s.id).collect::<Vec<_>>())
    });
    for id in retired {
        if let Some(w) = app.get_webview_window(&label(id)) {
            w.destroy().map_err(|e| e.to_string())?;
        }
    }
    for (i, id) in visible.into_iter().enumerate() {
        if let Some(w) = app.get_webview_window(&label(id)) {
            place(&w, l, i)?;
        }
    }
    let mut first_error = None;
    while let Some((i, id, r)) = with_stack(app, |q| q.promote(l.capacity)) {
        if let Err(e) = create(app, id, &r, l, i) {
            with_stack(app, |q| q.remove(id));
            eprintln!("completion_notice_show: {e}");
            first_error.get_or_insert(e);
        }
    }
    first_error.map_or(Ok(()), Err)
}
pub(super) fn show_reminder(app: &tauri::AppHandle, r: Reminder) -> Result<(), String> {
    let l = layout(app)?;
    with_stack(app, |q| q.enqueue(r));
    arrange(app, l)
}
pub(crate) fn work_area_changed(app: &tauri::AppHandle) {
    if app.try_state::<CompletionQueue>().is_none() || with_stack(app, |q| q.inactive()) {
        return;
    }
    if let Ok(l) = layout(app) {
        if with_stack(app, |q| q.layout != Some(l)) {
            if let Err(e) = arrange(app, l) {
                eprintln!("completion_work_area: {e}")
            }
        }
    }
}
pub(crate) fn window_gone(app: &tauri::AppHandle, id: u64) {
    if with_stack(app, |q| q.remove(id) && !q.inactive()) {
        if let Err(e) = layout(app).and_then(|l| arrange(app, l)) {
            eprintln!("completion_reflow: {e}");
        }
    }
}
pub(crate) fn stop(app: &tauri::AppHandle) {
    if app.try_state::<CompletionQueue>().is_some() {
        with_stack(app, Stack::stop);
    }
}
fn finish(app: &tauri::AppHandle, id: u64) -> Result<(), String> {
    if with_stack(app, |q| q.session(id).is_none()) {
        return Ok(());
    }
    if let Some(w) = app.get_webview_window(&label(id)) {
        w.destroy().map_err(|e| e.to_string())?;
    }
    window_gone(app, id);
    Ok(())
}

pub(super) async fn act(window: WebviewWindow, expected: Option<String>) -> Result<(), String> {
    let id = notice_id(window.label()).ok_or("completion_window_required")?;
    let app = window.app_handle().clone();
    let handle = app.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let result = (|| {
            let session = with_stack(&handle, |q| q.session(id).map(str::to_owned))
                .ok_or("completion_notice_expired")?;
            if let Some(requested) = expected {
                if session != requested || session.is_empty() {
                    return Err("completion_session_changed".into());
                }
                let main = handle.get_window("main").ok_or("main_window_unavailable")?;
                handle
                    .emit_to("main", "achbit:completion-open", session)
                    .map_err(|e| e.to_string())?;
                main.unminimize().map_err(|e| e.to_string())?;
                main.show().map_err(|e| e.to_string())?;
                main.set_focus().map_err(|e| e.to_string())?;
            }
            finish(&handle, id)
        })();
        let _ = tx.send(result);
    })
    .map_err(|e| e.to_string())?;
    rx.await
        .map_err(|_| "completion_callback_closed".to_string())?
}
