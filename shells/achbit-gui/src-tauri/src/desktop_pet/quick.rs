// Private extension of the existing AppKit pet. All data access stays in main.
use super::{PetHost, Typing, Update};
use std::{
    ffi::{c_char, c_void},
    sync::OnceLock,
};
use tauri::{AppHandle, Emitter, Manager};

static APP: OnceLock<AppHandle> = OnceLock::new();
extern "C" {
    fn ac_quick_attach(owner: *const c_void);
    fn ac_quick_locale(zh: bool);
    fn ac_quick_detach();
    fn ac_quick_claim(request: u32) -> bool;
    fn ac_quick_hold_for_update(manual: bool) -> bool;
    fn ac_quick_resume();
    fn ac_quick_reply(request: u32, accepted: bool) -> bool;
}
pub(super) fn install(app: &AppHandle, panel: *const c_void) {
    let _ = APP.set(app.clone());
    unsafe {
        ac_quick_attach(panel);
    }
}
pub(super) fn locale(zh: bool) {
    unsafe {
        ac_quick_locale(zh);
    }
}
pub(super) fn remove() {
    ACCEPTED.take();
    unsafe {
        ac_quick_detach();
    }
}

#[no_mangle]
extern "C" fn ac_quick_stroke() {
    if let Some(app) = APP.get() {
        let _ = app.state::<PetHost>().send(Update::Typing(Typing::Input));
    }
}

// The NSString backing text is alive for the duration of this synchronous call.
#[no_mangle]
unsafe extern "C" fn ac_quick_submit(request: u32, text: *const c_char, len: usize) -> bool {
    let Some(app) = APP.get() else {
        return false;
    };
    if text.is_null() || app.get_webview_window("main").is_none() {
        return false;
    }
    let Ok(message) = std::str::from_utf8(std::slice::from_raw_parts(text.cast(), len)) else {
        return false;
    };
    if message.trim().is_empty() {
        return false;
    }
    app.emit_to(
        "main",
        "achbit:pet-quick-message",
        serde_json::json!({
            "request":request, "text":message
        }),
    )
    .is_ok()
}

thread_local! {
    static ACCEPTED: std::cell::RefCell<Option<(u32,String)>> = const { std::cell::RefCell::new(None) };
}
#[no_mangle]
extern "C" fn ac_quick_open(request: u32) {
    let Some(app) = APP.get() else {
        return;
    };
    let session = ACCEPTED.with_borrow(|s| {
        s.as_ref()
            .filter(|(id, _)| *id == request)
            .map(|(_, s)| s.clone())
    });
    if let Some(session) = session {
        let _ = crate::reveal_session(app, &session);
    }
}

async fn on_main(
    app: &AppHandle,
    action: impl FnOnce() -> bool + Send + 'static,
) -> Result<bool, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(action());
    })
    .map_err(|e| e.to_string())?;
    rx.await.map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn achbit_pet_quick_claim(app: AppHandle, request: u32) -> Result<bool, String> {
    on_main(&app, move || unsafe { ac_quick_claim(request) }).await
}

pub(crate) struct UpdateHold(AppHandle);

impl Drop for UpdateHold {
    fn drop(&mut self) {
        let _ = self.0.run_on_main_thread(|| unsafe { ac_quick_resume() });
    }
}

pub(crate) async fn hold_for_update(
    app: &AppHandle,
    manual: bool,
) -> Result<(UpdateHold, bool), String> {
    let hold = UpdateHold(app.clone());
    let draft = on_main(app, move || unsafe { ac_quick_hold_for_update(manual) }).await?;
    Ok((hold, draft))
}

#[tauri::command]
pub(crate) fn achbit_pet_quick_reply(
    app: AppHandle,
    request: u32,
    session: Option<String>,
) -> Result<(), String> {
    app.run_on_main_thread(move || {
        let accepted = session.as_ref().is_some_and(|s| !s.is_empty());
        // A claimed request can still complete after the waiting notice appeared.
        if unsafe { ac_quick_reply(request, accepted) } {
            ACCEPTED.replace(session.map(|id| (request, id)));
        }
    })
    .map_err(|e| e.to_string())
}
