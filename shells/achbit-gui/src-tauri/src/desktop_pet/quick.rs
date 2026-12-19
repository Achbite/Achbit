// Only the main workbench can claim a submission or route its receipt.
use super::{PetHost, Typing, Update};
#[cfg(target_os = "macos")]
use std::ffi::{c_char, c_void};
use std::sync::OnceLock;
use tauri::{AppHandle, Emitter, Manager};

#[cfg(windows)]
mod submission;
mod surface;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::{claim, hold, reply, resume};
#[cfg(windows)]
pub(super) use windows::{hover, install, remove};

static APP: OnceLock<AppHandle> = OnceLock::new();

#[cfg(target_os = "macos")]
extern "C" {
    fn ac_quick_attach(owner: *const c_void);
    fn ac_quick_locale(bytes: *const u8, length: usize);
    fn ac_quick_detach();
    #[link_name = "ac_quick_claim"]
    fn claim(request: u32) -> bool;
    #[link_name = "ac_quick_hold_for_update"]
    fn hold(manual: bool) -> bool;
    #[link_name = "ac_quick_resume"]
    fn resume();
    #[link_name = "ac_quick_reply"]
    fn reply(request: u32, accepted: bool) -> bool;
}

#[cfg(target_os = "macos")]
pub(super) fn install(app: &AppHandle, panel: *const c_void) {
    let _ = APP.set(app.clone());
    unsafe {
        ac_quick_attach(panel);
    }
}

pub(super) fn update(appearance: &super::Appearance) {
    let zh = appearance.language.starts_with("zh");
    surface::update(&appearance.sessions);
    #[cfg(windows)]
    windows::refresh(zh);
    #[cfg(target_os = "macos")]
    locale(zh);
}

#[cfg(target_os = "macos")]
fn locale(zh: bool) {
    let pack = crate::native_ui::language_pack(if zh { "zh-CN" } else { "en-US" });
    let labels = pack["messages"]
        .as_object()
        .expect("native labels")
        .iter()
        .filter(|(key, _)| key.starts_with("native.pet.quick."))
        .collect::<std::collections::BTreeMap<_, _>>();
    let bytes = serde_json::to_vec(&serde_json::json!({
        "labels": labels, "activity": surface::activity(),
    }))
    .expect("quick composer labels");
    // Cocoa copies the bytes and resolves labels on the main thread.
    unsafe { ac_quick_locale(bytes.as_ptr(), bytes.len()) }
}

#[cfg(target_os = "macos")]
pub(super) fn remove() {
    ACCEPTED.take();
    unsafe {
        ac_quick_detach();
    }
}

#[cfg_attr(target_os = "macos", no_mangle)]
extern "C" fn ac_quick_stroke() {
    if let Some(app) = APP.get() {
        let _ = app.state::<PetHost>().send(Update::Typing(Typing::Input));
    }
}

// The NSString backing text is alive for the duration of this synchronous call.
#[cfg(target_os = "macos")]
#[no_mangle]
unsafe extern "C" fn ac_quick_submit(request: u32, text: *const c_char, len: usize) -> bool {
    if text.is_null() {
        return false;
    }
    let Ok(message) = std::str::from_utf8(std::slice::from_raw_parts(text.cast(), len)) else {
        return false;
    };
    submit(request, message)
}

fn submit(request: u32, message: &str) -> bool {
    if message.trim().is_empty() {
        return false;
    }
    let Some(app) = APP.get() else {
        eprintln!("Pet quick chat {request} not dispatched: app unavailable");
        return false;
    };
    if app.get_webview_window("main").is_none() {
        eprintln!("Pet quick chat {request} not dispatched: main window unavailable");
        return false;
    }
    app.emit_to(
        "main",
        "achbit:pet-quick-message",
        serde_json::json!({ "request": request, "text": message }),
    )
    .inspect_err(|error| eprintln!("Pet quick chat {request} dispatch failed: {error}"))
    .is_ok()
}

thread_local! {
    static ACCEPTED: std::cell::RefCell<Option<(u32, String)>> = const { std::cell::RefCell::new(None) };
}

#[cfg_attr(target_os = "macos", no_mangle)]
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
        if let Err(error) = crate::reveal_session(app, &session) {
            eprintln!("Pet quick chat {request} reveal failed: {error}");
        }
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
    on_main(&app, move || unsafe { claim(request) }).await
}

pub(crate) struct UpdateHold(AppHandle);

impl Drop for UpdateHold {
    fn drop(&mut self) {
        let _ = self.0.run_on_main_thread(|| unsafe { resume() });
    }
}

pub(crate) async fn hold_for_update(
    app: &AppHandle,
    manual: bool,
) -> Result<(UpdateHold, bool), String> {
    let guard = UpdateHold(app.clone());
    let draft = on_main(app, move || unsafe { hold(manual) }).await?;
    Ok((guard, draft))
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
        if unsafe { reply(request, accepted) } {
            ACCEPTED.replace(session.map(|id| (request, id)));
        } else {
            eprintln!("Pet quick chat {request} receipt ignored: no matching pending request (accepted={accepted})");
        }
    })
    .map_err(|e| e.to_string())
}
