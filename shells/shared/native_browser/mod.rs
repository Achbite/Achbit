//! Physical native page owner. This module never advances a Session or executes a
//! tool policy: Kernel invokes the same exact page operations as the GUI controls.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{Emitter, Manager, WebviewUrl};
#[cfg(windows)]
mod chat_overlay_windows;
#[cfg(any(windows, target_os = "macos"))]
mod control_indicator;
#[cfg(feature = "debug-control")]
pub mod debug;
#[cfg(feature = "debug-control")]
mod debug_metrics;
mod navigation;
#[cfg(any(windows, test))]
mod preview_image;
mod services;
pub mod tools_menu;
mod viewport;
#[cfg(any(windows, target_os = "macos"))]
use control_indicator::ControlIndicator;
#[cfg(windows)]
use control_indicator::ControlState;
use viewport::Viewport;

/// tauri-runtime-wry 2.11 passes three +1 Objective-C references via into_raw in
/// WithWebview on macOS. PlatformWebview is a bundle of raw pointers without Drop.
/// Balance every callback, including observations of the main Debug webview.
#[cfg(target_os = "macos")]
pub(crate) fn macos_webview(
    platform: tauri::webview::PlatformWebview,
) -> objc2::rc::Retained<objc2_web_kit::WKWebView> {
    use objc2::{rc::Retained, runtime::AnyObject};
    unsafe {
        let _controller = Retained::<AnyObject>::from_raw(platform.controller().cast());
        let _window = Retained::<AnyObject>::from_raw(platform.ns_window().cast());
        Retained::from_raw(platform.inner().cast()).expect("Tauri supplies the live WKWebView")
    }
}

static PAGE_SEQUENCE: AtomicU64 = AtomicU64::new(1);

fn resource_id(binding: &HostBinding, kind: &str) -> String {
    format!(
        "{kind}-{}-{}",
        binding.host_instance_id,
        PAGE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostBinding {
    pub host_instance_id: String,
    pub window_label: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    #[serde(flatten)]
    binding: HostBinding,
    preview_id: String,
    url: String,
    status: String,
    visible: bool,
    service_owner: String,
    session_id: Option<String>,
    service_id: Option<String>,
    kind: String,
    #[serde(skip)]
    document_review: bool,
    surface: SurfaceState,
    viewport: Viewport,
    navigation: navigation::Snapshot,
    zoom: f64,
    load_error: Option<String>,
    #[serde(skip)]
    preview_run_id: Option<String>,
    #[serde(skip)]
    preview_sequence: u64,
    #[cfg(windows)]
    control: ControlState,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct SurfaceState {
    generation: u64,
    sequence: u64,
    activation_id: u64,
    activation_ack: u64,
    reason: String,
    bounds: Option<[f64; 4]>,
    #[serde(skip)]
    available_bounds: Option<[f64; 4]>,
    #[cfg(any(windows, target_os = "macos"))]
    #[serde(skip)]
    chat: Option<[f64; 5]>,
    #[serde(skip)]
    viewport_revision: u64,
}

#[cfg(any(windows, target_os = "macos", test))]
fn parse_chat_frame(value: &Value) -> Result<[f64; 5], String> {
    let frame: [f64; 5] =
        serde_json::from_value(value.clone()).map_err(|_| "Invalid browser chat bounds")?;
    let [_, _, width, height, radius] = frame;
    if !frame.iter().all(|n| n.is_finite() && *n >= 0.0)
        || width < 1.0
        || height < 1.0
        || radius > width.min(height) / 2.0
    {
        return Err("Invalid browser chat bounds".into());
    }
    Ok(frame)
}

#[cfg(any(windows, target_os = "macos"))]
fn update_chat_mask(
    view: &tauri::Webview,
    surface: &mut SurfaceState,
    chat: Option<[f64; 5]>,
    resized: bool,
) -> Result<(), String> {
    // Win32 regions use physical coordinates relative to the child window.
    // A resize changes those coordinates even when the chat hasn't moved.
    let reproject = cfg!(windows) && resized && chat.is_some();
    if chat == surface.chat && !reproject {
        return Ok(());
    }
    #[cfg(windows)]
    chat_overlay_windows::apply(view, chat)?;
    #[cfg(target_os = "macos")]
    apply_chat_mask(view, chat)?;
    surface.chat = chat;
    Ok(())
}

#[cfg(target_os = "macos")]
fn apply_chat_mask(view: &tauri::Webview, chat: Option<[f64; 5]>) -> Result<(), String> {
    unsafe extern "C" {
        fn AchbitBrowserChatFrame(
            view: *const std::ffi::c_void,
            left: f64,
            top: f64,
            width: f64,
            height: f64,
            radius: f64,
        );
    }
    view.with_webview(move |platform| {
        let page = macos_webview(platform);
        let [left, top, width, height, radius] = chat.unwrap_or_default();
        unsafe {
            AchbitBrowserChatFrame(
                objc2::rc::Retained::as_ptr(&page).cast(),
                left,
                top,
                width,
                height,
                radius,
            );
        }
    })
    .map_err(|error| error.to_string())
}

impl Page {
    fn matches_target(
        &self,
        session_id: &Option<String>,
        url: &str,
        service_id: &Option<String>,
        kind: &str,
    ) -> bool {
        self.session_id == *session_id
            && self.url == url
            && self.service_id == *service_id
            && self.kind == kind
    }
}

pub struct NativeBrowser {
    directories: achbit_host_connection::UserDirectories,
    binding: HostBinding,
    pages: Mutex<HashMap<String, Page>>,
    page_changed: Condvar,
    opening: tauri::async_runtime::Mutex<()>,
    previewing: tauri::async_runtime::Mutex<()>,
    stop: Arc<AtomicBool>,
    services: Mutex<HashMap<String, services::DevelopmentService>>,
    self_bootstrap: String,
    on_stop: Box<dyn Fn() + Send + Sync>,
    #[cfg(any(windows, target_os = "macos"))]
    controls: control_indicator::ControlRuns,
}

impl NativeBrowser {
    pub fn stop(&self) {
        if self.stop.swap(true, Ordering::AcqRel) {
            return;
        }
        #[cfg(any(windows, target_os = "macos"))]
        control_indicator::wake_on_stop(self);
        (self.on_stop)();
        if let Ok(mut services) = self.services.lock() {
            services.clear();
        }
    }
}

pub fn start(
    app: &tauri::AppHandle,
    directories: achbit_host_connection::UserDirectories,
    host_instance_id: String,
    token: String,
    self_bootstrap: String,
    #[cfg(any(windows, target_os = "macos"))] read_control_statuses: Box<
        dyn Fn(&[String]) -> Result<Value, String> + Send + Sync,
    >,
    on_stop: Box<dyn Fn() + Send + Sync>,
) -> Result<String, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
    let endpoint = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .to_string();
    listener
        .set_nonblocking(true)
        .map_err(|error| error.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    app.manage(NativeBrowser {
        #[cfg(any(windows, target_os = "macos"))]
        controls: control_indicator::ControlRuns::default(),
        directories,
        binding: HostBinding {
            host_instance_id,
            window_label: "main".into(),
        },
        pages: Mutex::new(HashMap::new()),
        page_changed: Condvar::new(),
        opening: tauri::async_runtime::Mutex::new(()),
        previewing: tauri::async_runtime::Mutex::new(()),
        stop: Arc::clone(&stop),
        services: Mutex::new(HashMap::new()),
        self_bootstrap,
        on_stop,
    });
    #[cfg(any(windows, target_os = "macos"))]
    control_indicator::start(app.clone(), read_control_statuses);
    let app = app.clone();
    std::thread::spawn(move || {
        while !stop.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let app = app.clone();
                    let token = token.clone();
                    std::thread::spawn(move || serve_connection(app, stream, &token));
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    #[cfg(all(feature = "debug-control", target_os = "macos"))]
                    {
                        // Timer coalescing during App Nap can delay even accepting
                        // a Debug query. Wake on socket readiness or recheck stop.
                        use std::os::fd::AsRawFd;
                        let mut event = libc::pollfd {
                            fd: listener.as_raw_fd(),
                            events: libc::POLLIN,
                            revents: 0,
                        };
                        // SAFETY: the listener and the single pollfd outlive poll.
                        if unsafe { libc::poll(&mut event, 1, 250) } < 0
                            && std::io::Error::last_os_error().kind()
                                != std::io::ErrorKind::Interrupted
                        {
                            break;
                        }
                    }
                    #[cfg(not(all(feature = "debug-control", target_os = "macos")))]
                    std::thread::sleep(Duration::from_millis(40))
                }
                Err(_) => break,
            }
        }
    });
    Ok(endpoint)
}

fn serve_connection(app: tauri::AppHandle, mut stream: TcpStream, token: &str) {
    let mut line = String::new();
    #[cfg(feature = "debug-control")]
    let mut debug_shutdown = false;
    #[cfg(all(feature = "debug-control", target_os = "macos"))]
    let mut _metrics_activity = None;
    // Darwin can inherit the listener's nonblocking flag. Framed worker reads
    // use blocking I/O with deadlines, independently of the accept loop.
    let read = stream
        .set_nonblocking(false)
        .and_then(|()| stream.set_read_timeout(Some(Duration::from_secs(5))))
        .and_then(|()| stream.set_write_timeout(Some(Duration::from_secs(5))))
        .and_then(|()| BufReader::new((&stream).take(1024 * 1024)).read_line(&mut line));
    let response = read.map_err(|error| error.to_string()).and_then(|_| {
        let request: Value = serde_json::from_str(&line).map_err(|error| error.to_string())?;
        if request.get("token").and_then(Value::as_str) != Some(token) {
            return Err("native_browser_connection_rejected".into());
        }
        #[cfg(feature = "debug-control")]
        {
            debug_shutdown = request["input"]["action"] == "debug:shutdown";
            #[cfg(target_os = "macos")]
            if request["input"]["action"] == "debug:metrics" {
                _metrics_activity = Some(debug::MetricsActivity::begin());
            }
        }
        tauri::async_runtime::block_on(execute(
            app.clone(),
            request["binding"].clone(),
            request["input"].clone(),
        ))
        .map(|data| {
            let mut envelope = json!({"ok":true});
            envelope["data"] = data;
            envelope
        })
    });
    let envelope = match response {
        Ok(envelope) => envelope,
        Err(message) => json!({"ok":false,"message":message}),
    };
    {
        let mut writer = std::io::BufWriter::with_capacity(64 * 1024, &mut stream);
        if serde_json::to_writer(&mut writer, &envelope).is_ok() {
            let _ = writer.write_all(b"\n").and_then(|()| writer.flush());
        }
    }
    #[cfg(feature = "debug-control")]
    if debug_shutdown && envelope["ok"] == true {
        let _ = stream.flush();
        // Follow the workbench's normal close path. Requesting event-loop exit
        // alone can leave the main window alive after the Host has detached.
        if let Some(main) = app.get_window("main") {
            match main.close() {
                Ok(()) => return,
                Err(error) => eprintln!("debug_main_close: {error}"),
            }
        }
        app.exit(0);
    }
}

#[tauri::command]
pub fn achbit_browser_host(
    app: tauri::AppHandle,
    webview: tauri::Webview,
) -> Result<HostBinding, String> {
    require_main(&webview)?;
    Ok(app.state::<NativeBrowser>().binding.clone())
}

#[tauri::command]
pub async fn achbit_browser_command(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    binding: Value,
    input: Value,
) -> Result<Value, String> {
    require_main(&webview)?;
    if input["action"] == "serviceStart" && binding["sessionId"].is_string() {
        return Err("Session-owned development services require a Kernel tool call.".into());
    }
    if input["action"]
        .as_str()
        .is_some_and(|action| action.starts_with("debug:"))
    {
        return Err("Debug control requires the external operator connection.".into());
    }
    if input["action"]
        .as_str()
        .is_some_and(|action| action.starts_with("computer:"))
    {
        return Err("Computer control requires a Kernel-approved tool call.".into());
    }
    execute(app, binding, input).await
}

fn require_main(webview: &tauri::Webview) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("Browser controls belong to the primary GUI view.".into());
    }
    Ok(())
}

fn checked_binding(app: &tauri::AppHandle, binding: &Value) -> Result<HostBinding, String> {
    let state = app.state::<NativeBrowser>();
    let expected = &state.binding;
    if binding["hostInstanceId"].as_str() != Some(expected.host_instance_id.as_str())
        || binding["windowLabel"].as_str() != Some(expected.window_label.as_str())
    {
        return Err("native_browser_host_binding_mismatch".into());
    }
    Ok(expected.clone())
}

fn string<'a>(input: &'a Value, field: &str) -> Result<&'a str, String> {
    input
        .get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("{field} is required"))
}

fn page_state(app: &tauri::AppHandle, preview_id: &str) -> Result<Page, String> {
    let state = app.state::<NativeBrowser>();
    let pages = state
        .pages
        .lock()
        .map_err(|_| "native_browser_state_unavailable")?;
    pages
        .get(preview_id)
        .cloned()
        .ok_or_else(|| format!("native_browser_page_closed: {preview_id}"))
}

fn publish(app: &tauri::AppHandle, page: &Page) {
    let _ = app.emit_to("main", "achbit:browser-page", page);
}

fn page_loaded(view: tauri::Webview, payload: tauri::webview::PageLoadPayload<'_>) {
    let app = view.app_handle().clone();
    let id = view.label().to_string();
    if matches!(payload.event(), tauri::webview::PageLoadEvent::Started) {
        navigation::started(&app, &id);
        return;
    }
    let completed_url = payload.url().to_string();
    // Read on the native UI queue after its completion/error handlers. Failed
    // and explicitly stopped loads keep their original result.
    tauri::async_runtime::spawn(async move {
        match navigation::operate(view, "status").await {
            Ok(snapshot) => {
                let state = app.state::<NativeBrowser>();
                if let Ok(mut pages) = state.pages.lock() {
                    if let Some(page) = pages.get_mut(&id) {
                        if snapshot.url != completed_url
                            || matches!(page.status.as_str(), "error" | "stopped")
                        {
                            return;
                        }
                        page.url = snapshot.url.clone();
                        page.navigation = snapshot;
                        page.status = "ready".into();
                        publish(&app, page);
                        state.page_changed.notify_all();
                    }
                };
            }
            Err(error) => navigation::failed(&app, &id, error),
        }
    });
}

fn browser_navigation(app: &tauri::AppHandle, id: &str, url: &tauri::Url, self_page: bool) -> bool {
    if url.scheme() == "achbit-browser-control" {
        let action = url.path().trim_start_matches('/');
        if url.host_str() == Some("shortcut")
            && matches!(
                action,
                "address" | "find" | "reload" | "close" | "zoomIn" | "zoomOut" | "resetZoom"
            )
            && page_state(app, id).is_ok_and(|page| page.visible)
        {
            // Let the GUI select its DOM destination first. Taking native focus
            // here would restore the old surface and bounce back to this page.
            let _ = app.emit_to(
                "main",
                "achbit:browser-chrome",
                json!({"previewId":id,"action":action}),
            );
        }
        return false;
    }
    !self_page || crate::trusted_app_navigation(url)
}

fn open_link(app: tauri::AppHandle, source: String, url: tauri::Url) {
    // A user-created page uses the same Host and Session catalogue as Reader's
    // open control. It does not acquire a model tool or a desktop permission.
    std::thread::spawn(move || {
        let opened = (|| -> Result<Value, String> {
            let page = page_state(&app, &source)?;
            let binding = json!({"hostInstanceId":page.binding.host_instance_id,
                "windowLabel":page.binding.window_label,"sessionId":page.session_id});
            let input = json!({"action":"open","viewport":page.viewport});
            let target = new_window_url(url)?;
            tauri::async_runtime::block_on(execute_request(
                app.clone(),
                binding,
                input,
                Some(target),
            ))
        })();
        match opened {
            Ok(page) => {
                let _ = app.emit_to("main", "achbit:browser-activate", page);
            }
            Err(error) => {
                let _ = app.emit_to(
                    "main",
                    "achbit:browser-chrome",
                    json!({"previewId":source,"error":error}),
                );
            }
        }
    });
}

/// Navigation belongs to the native page, independently of the selected Reader.
async fn ready_page(app: tauri::AppHandle, preview_id: String) -> Result<Page, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<NativeBrowser>();
        let pages = state
            .pages
            .lock()
            .map_err(|_| "native_browser_state_unavailable")?;
        let (pages, _) = state
            .page_changed
            .wait_timeout_while(pages, Duration::from_secs(15), |pages| {
                pages
                    .get(&preview_id)
                    .is_some_and(|page| page.status == "loading")
            })
            .map_err(|_| "native_browser_state_unavailable")?;
        let page = pages
            .get(&preview_id)
            .ok_or_else(|| format!("native_browser_page_closed: {preview_id}"))?;
        if page.status != "ready" {
            if let Some(error) = &page.load_error {
                return Err(format!(
                    "native_browser_navigation_failed: {preview_id}; {error}"
                ));
            }
            return Err(format!(
                "native_browser_navigation_not_ready: {preview_id}; status={}; url={}",
                page.status, page.url
            ));
        }
        Ok(page.clone())
    })
    .await
    .map_err(|error| error.to_string())?
}

fn apply_viewport(
    view: &tauri::Webview,
    viewport: Viewport,
    zoom: f64,
    available: [f64; 4],
) -> Result<[f64; 4], String> {
    let (bounds @ [x, y, width, height], scale) = viewport.fit(available);
    view.set_bounds(tauri::Rect {
        position: tauri::LogicalPosition::new(x, y).into(),
        size: tauri::LogicalSize::new(width, height).into(),
    })
    .map_err(|error| error.to_string())?;
    // Fixed viewports retain their CSS geometry; reading zoom belongs to the
    // adaptive browser layout, independently of the fixed preview's fit scale.
    view.set_zoom(if matches!(viewport, Viewport::Adaptive {}) {
        zoom
    } else {
        scale
    })
    .map_err(|error| error.to_string())?;
    Ok(bounds)
}

fn set_viewport(app: &tauri::AppHandle, id: &str, viewport: Viewport) -> Result<Page, String> {
    let state = app.state::<NativeBrowser>();
    let mut pages = state
        .pages
        .lock()
        .map_err(|_| "native_browser_state_unavailable")?;
    let current = pages.get_mut(id).ok_or("native_browser_page_closed")?;
    let view = app.get_webview(id).ok_or("native_browser_page_closed")?;
    let available = current.surface.available_bounds.unwrap_or_else(|| {
        let (width, height) = viewport.initial_size();
        [0.0, 0.0, width, height]
    });
    let bounds = apply_viewport(&view, viewport, current.zoom, available)?;
    #[cfg(windows)]
    if current.surface.chat.is_some() {
        chat_overlay_windows::apply(&view, current.surface.chat)?;
    }
    current.viewport = viewport;
    current.surface.bounds = Some(bounds);
    // Invalidate an in-flight capture without consuming the GUI's sequence.
    current.surface.viewport_revision += 1;
    let page = current.clone();
    publish(app, &page);
    Ok(page)
}

async fn activate(app: tauri::AppHandle, page: Page) -> Result<Value, String> {
    let mut page = ready_page(app.clone(), page.preview_id).await?;
    let activation_id = PAGE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    {
        let state = app.state::<NativeBrowser>();
        let mut pages = state
            .pages
            .lock()
            .map_err(|_| "native_browser_state_unavailable")?;
        let current = pages
            .get_mut(&page.preview_id)
            .ok_or("native_browser_page_closed")?;
        current.surface.activation_id = activation_id;
        current.surface.reason = "mounting".into();
        page = current.clone();
    }
    app.emit_to("main", "achbit:browser-activate", &page)
        .map_err(|error| error.to_string())?;
    let app_for_wait = app.clone();
    let page = tauri::async_runtime::spawn_blocking(move || {
        let state = app_for_wait.state::<NativeBrowser>();
        let pages = state
            .pages
            .lock()
            .map_err(|_| "native_browser_state_unavailable")?;
        let (pages, _) = state
            .page_changed
            .wait_timeout_while(pages, Duration::from_secs(5), |pages| {
                pages
                    .get(&page.preview_id)
                    .is_some_and(|page| page.surface.activation_ack < activation_id)
            })
            .map_err(|_| "native_browser_state_unavailable")?;
        let page = pages
            .get(&page.preview_id)
            .ok_or_else(|| format!("native_browser_page_closed: {}", page.preview_id))?;
        if page.surface.activation_ack < activation_id
            || !page.visible
            || page.surface.reason != "visible"
        {
            return Err(format!(
                "native_browser_page_not_visible: {}; reason={}; session={}",
                page.preview_id,
                if page.surface.activation_ack < activation_id {
                    "surfaceNotMounted"
                } else {
                    &page.surface.reason
                },
                page.session_id.as_deref().unwrap_or("")
            ));
        }
        Ok::<_, String>(page.clone())
    })
    .await
    .map_err(|error| error.to_string())??;
    let result = serde_json::to_value(&page).map_err(|error| error.to_string())?;
    #[cfg(target_os = "macos")]
    {
        let view = app
            .get_webview(&page.preview_id)
            .ok_or("native_browser_page_closed")?;
        let readiness = accessibility_macos::prepare(view, &page.url).await?;
        let mut result = result;
        result["readiness"] = readiness;
        return Ok(result);
    }
    #[cfg(not(target_os = "macos"))]
    Ok(result)
}

#[cfg(target_os = "macos")]
mod accessibility_macos;

fn file_page_url(path: &std::path::Path) -> Result<tauri::Url, String> {
    let path = path
        .canonicalize()
        .map_err(|error| format!("Browser file: {error}"))?;
    if !path.is_file() {
        return Err("Browser target is not a file.".into());
    }
    tauri::Url::from_file_path(path).map_err(|_| "Invalid browser file path.".into())
}

fn new_window_url(url: tauri::Url) -> Result<tauri::Url, String> {
    if url.scheme() != "file" {
        return web_page_url(url);
    }
    let mut target = file_page_url(&url.to_file_path().map_err(|_| "Invalid browser file URL")?)?;
    target.set_query(url.query());
    target.set_fragment(url.fragment());
    Ok(target)
}

fn page_url(input: &Value) -> Result<tauri::Url, String> {
    if let Some(path) = input.get("filePath").and_then(Value::as_str) {
        return file_page_url(std::path::Path::new(path));
    }
    web_page_url(tauri::Url::parse(string(input, "url")?).map_err(|error| error.to_string())?)
}

fn web_page_url(url: tauri::Url) -> Result<tauri::Url, String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(
            "Browser URLs require HTTP or HTTPS; use filePath for a local HTML file.".into(),
        );
    }
    Ok(url)
}

/// Every operation names an exact Host/window; existing page operations also
/// require an exact preview id. No lookup by the most recently focused window.
pub async fn execute(app: tauri::AppHandle, binding: Value, input: Value) -> Result<Value, String> {
    execute_request(app, binding, input, None).await
}

async fn execute_request(
    app: tauri::AppHandle,
    binding: Value,
    input: Value,
    new_window_target: Option<tauri::Url>,
) -> Result<Value, String> {
    let session_id = binding["sessionId"].as_str().map(str::to_string);
    let preview_run_id = binding["runId"].as_str().map(str::to_string);
    let tool_request = binding["runId"].is_string();
    #[cfg(any(windows, target_os = "macos"))]
    let control_binding = binding.clone();
    let binding = checked_binding(&app, &binding)?;
    let action = string(&input, "action")?;
    if tool_request
        && matches!(
            action,
            "back" | "forward" | "stop" | "setZoom" | "find" | "endFind" | "focusChrome"
        )
    {
        return Err("Browser chrome commands belong to the GUI Host.".into());
    }
    #[cfg(feature = "debug-control")]
    if action.starts_with("debug:") {
        if tool_request || session_id.is_some() {
            return Err("Debug control is not a Provider tool.".into());
        }
        return debug::execute(app, input).await;
    }
    if action == "controlPreview" {
        if tool_request {
            return Err("Preview frames belong to the GUI Host.".into());
        }
        return control_preview(app, session_id, input).await;
    }
    if action.starts_with("computer:") {
        return Err("Computer control requires the Kernel native transport.".into());
    }
    if action.starts_with("service") {
        let state = app.state::<NativeBrowser>();
        let store = match session_id.as_deref() {
            Some(id) => achbit_host_connection::development_service::session_directory(
                &state.directories.data_dir,
                id,
            ),
            None => state.directories.log_dir.join("development-services"),
        };
        let directory = store.join(&binding.host_instance_id);
        let mut services = state
            .services
            .lock()
            .map_err(|_| "native_browser_state_unavailable")?;
        return services::execute(&mut services, directory, session_id.as_deref(), &input);
    }
    if action == "hostStatus" {
        return Ok(json!({
            "binding": binding,
            "ready": true,
            "captureAvailable": cfg!(any(target_os = "macos", windows)),
        }));
    }
    if action == "refreshInterface" {
        let view = app
            .get_webview(&binding.window_label)
            .ok_or("native_browser_window_closed")?;
        return eval(view, "(()=>{if(!window.__ACHBIT_INTERFACE__)throw Error('Interface refresh is unavailable in this document');return window.__ACHBIT_INTERFACE__.refresh()})()".into()).await;
    }
    if action == "list" {
        let pages = app
            .state::<NativeBrowser>()
            .pages
            .lock()
            .map_err(|_| "native_browser_state_unavailable")?
            .values()
            .filter(|page| session_id.is_none() || page.session_id == session_id)
            .cloned()
            .collect::<Vec<_>>();
        return Ok(json!({"pages":pages}));
    }
    let requested_viewport = input.get("viewport").map(Viewport::parse).transpose()?;
    if requested_viewport.is_some() && !matches!(action, "open" | "openSelf" | "setViewport") {
        return Err("viewport is only supported by open, openSelf and setViewport".into());
    }
    if matches!(action, "open" | "openSelf") {
        let state = app.state::<NativeBrowser>();
        let opening = state.opening.lock().await;
        let service_id = input["serviceId"].as_str().map(str::to_string);
        let url = if let Some(target) = new_window_target {
            target
        } else if action == "openSelf" {
            crate::bundled_app_url("index.html")?
        } else if let Some(service_id) = service_id.as_deref() {
            let state = app.state::<NativeBrowser>();
            let services = state
                .services
                .lock()
                .map_err(|_| "native_browser_state_unavailable")?;
            let service = services
                .get(service_id)
                .ok_or("Development service is not owned by this Host.")?;
            if session_id.is_some()
                && service.description["sessionId"].as_str() != session_id.as_deref()
            {
                return Err("native_browser_service_session_mismatch".into());
            }
            page_url(&service.description)?
        } else {
            page_url(&input)?
        };
        let kind = if action == "openSelf" {
            "achbit"
        } else {
            "page"
        };
        let document_review = input["documentReview"] == true;
        if document_review
            && (action != "open"
                || input["filePath"].as_str().is_none()
                || url.scheme() != "file"
                || service_id.is_some())
        {
            return Err("Document review requires a local file".into());
        }
        let existing = state
            .pages
            .lock()
            .map_err(|_| "native_browser_state_unavailable")?
            .values()
            .find(|page| {
                page.document_review == document_review
                    && page.matches_target(&session_id, url.as_str(), &service_id, kind)
            })
            .cloned();
        if let Some(mut page) = existing {
            if let Some(viewport) = requested_viewport {
                page = set_viewport(&app, &page.preview_id, viewport)?;
            }
            drop(opening);
            bind_preview_target(&app, &page.preview_id, preview_run_id.as_deref())?;
            #[cfg(any(windows, target_os = "macos"))]
            let _control = if tool_request {
                Some(ControlIndicator::begin(
                    &app,
                    &control_binding,
                    Some(&page.preview_id),
                )?)
            } else {
                None
            };
            let page = if tool_request {
                ready_page(app.clone(), page.preview_id).await?
            } else {
                page
            };
            return serde_json::to_value(page).map_err(|error| error.to_string());
        }
        let viewport = requested_viewport.unwrap_or_default();
        let id = resource_id(&binding, "preview");
        let page = Page {
            binding: binding.clone(),
            preview_id: id.clone(),
            url: url.to_string(),
            status: "loading".into(),
            visible: false,
            service_owner: if service_id.is_some() {
                "host"
            } else if action == "openSelf" {
                "sharedHost"
            } else if url.scheme() == "file" {
                "file"
            } else {
                "external"
            }
            .into(),
            session_id,
            service_id,
            kind: kind.into(),
            document_review,
            surface: SurfaceState::default(),
            viewport,
            navigation: navigation::Snapshot::default(),
            zoom: 1.0,
            load_error: None,
            preview_run_id: None,
            preview_sequence: 0,
            #[cfg(windows)]
            control: ControlState::default(),
        };
        let app_for_create = app.clone();
        let id_for_create = id.clone();
        let self_bootstrap =
            (action == "openSelf").then(|| app.state::<NativeBrowser>().self_bootstrap.clone());
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            if tx.is_closed() {
                return;
            }
            let state = app_for_create.state::<NativeBrowser>();
            let outcome = (|| {
                state
                    .pages
                    .lock()
                    .map_err(|_| "native_browser_state_unavailable")?
                    .insert(id_for_create.clone(), page);
                let window = app_for_create
                    .get_window(&binding.window_label)
                    .ok_or("native_browser_window_closed")?;
                let mut builder =
                    tauri::webview::WebviewBuilder::new(&id_for_create, WebviewUrl::External(url))
                        .focused(false)
                        .initialization_script("window.__ACHBIT_BROWSER_PREVIEW__ = true;")
                        .initialization_script_for_all_frames(include_str!("shortcuts.js"))
                        .data_directory(
                            app_for_create
                                .state::<NativeBrowser>()
                                .directories
                                .cache_dir
                                .join("webview"),
                        )
                        .on_page_load(page_loaded)
                        .on_document_title_changed(|webview, title| {
                            let app = webview.app_handle();
                            if let Ok(mut pages) = app.state::<NativeBrowser>().pages.lock() {
                                if let Some(page) = pages.get_mut(webview.label()) {
                                    page.navigation.title = title;
                                    publish(app, page);
                                }
                            };
                        });
                let navigation_app = app_for_create.clone();
                let navigation_id = id_for_create.clone();
                // File Reader displays inert HTML. Keep that rendering when its annotation
                // action opens the native surface; only the browser-owned inspector executes.
                if document_review {
                    builder = builder.disable_javascript();
                }
                let self_page = self_bootstrap.is_some();
                builder = builder.on_navigation(move |url| {
                    browser_navigation(&navigation_app, &navigation_id, url, self_page)
                });
                let new_page_app = app_for_create.clone();
                let new_page_id = id_for_create.clone();
                builder = builder.on_new_window(move |url, _| {
                    open_link(new_page_app.clone(), new_page_id.clone(), url);
                    tauri::webview::NewWindowResponse::Deny
                });
                if let Some(script) = self_bootstrap {
                    builder = builder.initialization_script(script);
                }
                #[cfg(feature = "debug-control")]
                let builder =
                    builder.initialization_script_for_all_frames(debug::initialization_script());
                let view = window
                    .add_child(
                        builder,
                        tauri::LogicalPosition::new(0.0, 0.0),
                        tauri::LogicalSize::<f64>::from(viewport.initial_size()),
                    )
                    .map_err(|error| error.to_string())?;
                let initialized = view
                    .hide()
                    .map_err(|error| error.to_string())
                    .and_then(|()| navigation::configure(&view, "install"));
                if let Err(error) = initialized {
                    let closed = view.close().map_err(|reason| reason.to_string());
                    return Err(match closed {
                        Ok(()) => error,
                        Err(close) => format!("{error}; page cleanup: {close}"),
                    });
                }
                Ok::<_, String>(view)
            })();
            // Only an acknowledged open owns a page. A caller can time out
            // while the native thread is creating its view.
            let failure = match outcome {
                Ok(view) => {
                    if tx.send(Ok(())).is_ok() {
                        return;
                    }
                    let _ = navigation::configure(&view, "dispose");
                    if let Err(error) = view.close() {
                        navigation::failed(&app_for_create, &id_for_create, error.to_string());
                        return;
                    }
                    None
                }
                Err(error) => Some((tx, error)),
            };
            if let Ok(mut pages) = state.pages.lock() {
                pages.remove(&id_for_create);
            }
            state.page_changed.notify_all();
            if let Some((reply, error)) = failure {
                let _ = reply.send(Err(error));
            }
        })
        .map_err(|error| error.to_string())?;
        tokio::time::timeout(Duration::from_secs(15), rx)
            .await
            .map_err(|_| "native_browser_creation_timeout".to_string())?
            .map_err(|error| error.to_string())??;
        let page = page_state(&app, &id)?;
        bind_preview_target(&app, &id, preview_run_id.as_deref())?;
        #[cfg(windows)]
        control_indicator::publish_current(&app, &id)?;
        #[cfg(not(windows))]
        publish(&app, &page);
        drop(opening);
        if tool_request {
            #[cfg(any(windows, target_os = "macos"))]
            let _control = ControlIndicator::begin(&app, &control_binding, Some(&id))?;
            return serde_json::to_value(ready_page(app.clone(), id).await?)
                .map_err(|error| error.to_string());
        }
        return serde_json::to_value(page).map_err(|error| error.to_string());
    }
    let id = string(&input, "previewId")?;
    let mut page = page_state(&app, id)?;
    if session_id.is_some() && page.session_id != session_id {
        return Err("native_browser_page_session_mismatch".into());
    }
    let view = app.get_webview(id).ok_or("native_browser_page_closed")?;
    if tool_request
        && matches!(
            action,
            "act" | "capture" | "activate" | "navigate" | "reload"
        )
    {
        bind_preview_target(&app, id, preview_run_id.as_deref())?;
    }
    #[cfg(any(windows, target_os = "macos"))]
    let _control = if tool_request
        && matches!(
            action,
            "act" | "capture" | "activate" | "navigate" | "reload"
        ) {
        Some(ControlIndicator::begin(&app, &control_binding, Some(id))?)
    } else {
        None
    };
    if matches!(action, "act" | "capture" | "reviewStart") {
        page = ready_page(app.clone(), id.to_string()).await?;
    }
    match action {
        "back" | "forward" | "stop" => {
            let snapshot = navigation::operate(view.clone(), action).await?;
            if action == "stop" {
                let state = app.state::<NativeBrowser>();
                let mut pages = state
                    .pages
                    .lock()
                    .map_err(|_| "native_browser_state_unavailable")?;
                let current = pages.get_mut(id).ok_or("native_browser_page_closed")?;
                current.status = "stopped".into();
                state.page_changed.notify_all();
            }
            navigation::changed(&app, id, snapshot);
        }
        "setZoom" => {
            let zoom = input["zoom"]
                .as_f64()
                .filter(|value| value.is_finite() && (0.25..=3.0).contains(value))
                .ok_or("Browser zoom must be from 0.25 to 3.0.")?;
            if !matches!(page.viewport, Viewport::Adaptive {}) {
                return Err("Reading zoom requires an adaptive viewport.".into());
            }
            view.set_zoom(zoom).map_err(|error| error.to_string())?;
            let state = app.state::<NativeBrowser>();
            let mut pages = state
                .pages
                .lock()
                .map_err(|_| "native_browser_state_unavailable")?;
            let current = pages.get_mut(id).ok_or("native_browser_page_closed")?;
            current.zoom = zoom;
            current.surface.viewport_revision += 1;
        }
        "find" | "endFind" => {
            return eval(view, format!("({})({input})", include_str!("find.js"))).await;
        }
        "setViewport" => {
            return serde_json::to_value(set_viewport(
                &app,
                id,
                requested_viewport.ok_or("setViewport requires viewport")?,
            )?)
            .map_err(|error| error.to_string());
        }
        "activateControlPreview" => {
            if tool_request
                || session_id.is_none()
                || page.session_id != session_id
                || input["runId"].as_str().is_none()
                || page.preview_run_id.as_deref() != input["runId"].as_str()
            {
                return Err("native_browser_preview_target_changed".into());
            }
            let result = activate(app.clone(), page).await?;
            view.window()
                .set_focus()
                .map_err(|error| error.to_string())?;
            view.set_focus().map_err(|error| error.to_string())?;
            return Ok(result);
        }
        "activate" => return activate(app.clone(), page).await,
        "reviewStart" => {
            if !page.visible {
                return Err("Open the page before annotating it.".into());
            }
            let options = json!({"labels": input["labels"], "annotation": input["annotation"], "reviewId": input["reviewId"]});
            return eval(view, format!("{}({options})", include_str!("review.js"))).await;
        }
        "reviewRead" | "reviewAcknowledge" | "reviewEnd" => {
            let annotation_id = if action == "reviewAcknowledge" {
                Some(string(&input, "id")?)
            } else {
                None
            };
            let options = json!({"action":action,"reviewId":input["reviewId"],"id":annotation_id});
            return eval(
                view,
                format!("{}({options})", include_str!("review_command.js")),
            )
            .await;
        }
        "bindSurface" => {
            if tool_request {
                return Err("Browser surfaces are owned by the GUI Host.".into());
            }
            let state = app.state::<NativeBrowser>();
            let mut pages = state
                .pages
                .lock()
                .map_err(|_| "native_browser_state_unavailable")?;
            let current = pages.get_mut(id).ok_or("native_browser_page_closed")?;
            current.surface.generation += 1;
            current.surface.sequence = 0;
            current.surface.reason = "mounting".into();
            let mut binding = serde_json::to_value(current).map_err(|error| error.to_string())?;
            binding["surface"]["supportsChatOverlay"] =
                json!(cfg!(any(windows, target_os = "macos")));
            return Ok(binding);
        }
        "activationResult" => {
            if tool_request {
                return Err("Browser activation replies are owned by the GUI Host.".into());
            }
            let state = app.state::<NativeBrowser>();
            let mut pages = state
                .pages
                .lock()
                .map_err(|_| "native_browser_state_unavailable")?;
            let current = pages.get_mut(id).ok_or("native_browser_page_closed")?;
            if input["activationId"].as_u64() == Some(current.surface.activation_id) {
                let reason = string(&input, "reason")?;
                if reason != "sessionNotSelected" {
                    return Err("Invalid activation result.".into());
                }
                current.surface.activation_ack = current.surface.activation_id;
                current.surface.reason = reason.into();
                state.page_changed.notify_all();
            }
            return serde_json::to_value(current).map_err(|error| error.to_string());
        }
        "status" => {
            return serde_json::to_value(page).map_err(|error| error.to_string());
        }
        "focus" => {
            view.set_focus().map_err(|error| error.to_string())?;
        }
        "focusChrome" => {
            app.get_webview(&binding.window_label)
                .ok_or("native_browser_window_closed")?
                .set_focus()
                .map_err(|error| error.to_string())?;
        }
        "navigate" | "reload" => {
            let url = if action == "navigate" {
                if page.kind == "achbit" {
                    return Err("The Achbit preview remains connected to its original Host; open a separate page to navigate.".into());
                }
                Some(page_url(&input)?)
            } else {
                None
            };
            {
                let state = app.state::<NativeBrowser>();
                let mut pages = state
                    .pages
                    .lock()
                    .map_err(|_| "native_browser_state_unavailable")?;
                let current = pages.get_mut(id).ok_or("native_browser_page_closed")?;
                if let Some(url) = &url {
                    current.url = url.to_string();
                }
                current.status = "loading".into();
                current.load_error = None;
            }
            let result = match url {
                Some(url) => view.navigate(url),
                None => view.reload(),
            };
            if let Err(error) = result {
                let message = error.to_string();
                navigation::failed(&app, id, message.clone());
                return Err(message);
            }
        }
        "layout" => {
            if tool_request {
                return Err("Browser layout is owned by the GUI Host.".into());
            }
            let state = app.state::<NativeBrowser>();
            let mut pages = state
                .pages
                .lock()
                .map_err(|_| "native_browser_state_unavailable")?;
            let current = pages.get_mut(id).ok_or("native_browser_page_closed")?;
            let generation = input["surfaceGeneration"]
                .as_u64()
                .ok_or("surfaceGeneration is required")?;
            let sequence = input["sequence"].as_u64().ok_or("sequence is required")?;
            if generation != current.surface.generation || sequence <= current.surface.sequence {
                return serde_json::to_value(current).map_err(|error| error.to_string());
            }
            let visible = input["visible"].as_bool().ok_or("visible is required")?;
            let reason = if visible {
                "visible"
            } else {
                let reason = string(&input, "reason")?;
                if !matches!(reason, "inactive" | "covered" | "emptyBounds" | "unmounted") {
                    return Err("Invalid visibility reason.".into());
                }
                reason
            };
            if visible {
                let coordinate = |field: &str| {
                    input[field]
                        .as_f64()
                        .filter(|n| n.is_finite() && *n >= 0.0)
                        .ok_or_else(|| format!("Invalid browser {field}"))
                };
                let (x, y, width, height) = (
                    coordinate("x")?,
                    coordinate("y")?,
                    coordinate("width")?,
                    coordinate("height")?,
                );
                if width < 1.0 || height < 1.0 {
                    return Err("Browser bounds are empty.".into());
                }
                let available = [x, y, width, height];
                #[cfg(any(windows, target_os = "macos"))]
                let chat = input.get("chat").map(parse_chat_frame).transpose()?;
                // Moving chat changes only compositing. Setting the frame or zoom
                // again would also invalidate the live document's layout.
                let resized =
                    !current.visible || current.surface.available_bounds != Some(available);
                if resized {
                    current.surface.bounds = Some(apply_viewport(
                        &view,
                        current.viewport,
                        current.zoom,
                        available,
                    )?);
                    current.surface.available_bounds = Some(available);
                }
                #[cfg(any(windows, target_os = "macos"))]
                update_chat_mask(&view, &mut current.surface, chat, resized)?;
                if !current.visible {
                    view.show().map_err(|error| error.to_string())?;
                }
            } else {
                #[cfg(any(windows, target_os = "macos"))]
                update_chat_mask(&view, &mut current.surface, None, false)?;
                view.hide().map_err(|error| error.to_string())?;
            }
            current.visible = visible;
            current.surface.sequence = sequence;
            current.surface.reason = reason.into();
            // Inactive/unmount messages can arrive while the selected Reader is mounting.
            // Only the active surface or an explicit session rejection settles activation.
            if matches!(reason, "visible" | "covered" | "emptyBounds")
                && input["activationId"].as_u64() == Some(current.surface.activation_id)
            {
                current.surface.activation_ack = current.surface.activation_id;
            }
            state.page_changed.notify_all();
        }
        "act" => {
            let operation = string(&input, "operation")?;
            let code = match operation {
                "click" | "type" | "scroll" => {
                    format!("return ({})({input});", include_str!("act.js"))
                }
                "inspect" => include_str!("observe.js").into(),
                _ => return Err("Unsupported browser operation.".into()),
            };
            let result = eval(view, format!("(()=>{{{code}}})()")).await?;
            return Ok(json!({"page":page,"result":result}));
        }
        "capture" => {
            let state = app.state::<NativeBrowser>();
            let _capture_owner = state.previewing.lock().await;
            page = page_state(&app, id)?;
            page.url = view.url().map_err(|error| error.to_string())?.to_string();
            // A capture belongs to one acknowledged surface geometry.
            let geometry = (
                page.surface.generation,
                page.surface.sequence,
                page.surface.viewport_revision,
            );
            #[cfg(windows)]
            let offscreen = show_offscreen_for_capture(&app, id, &view)?;
            let captured = capture(view.clone()).await;
            #[cfg(windows)]
            if let Some(previous) = offscreen {
                hide_after_offscreen_capture(&app, id, &view, previous, geometry);
            }
            let capture = captured?;
            let current = page_state(&app, id)?;
            if geometry
                != (
                    current.surface.generation,
                    current.surface.sequence,
                    current.surface.viewport_revision,
                )
            {
                return Err(format!("native_browser_layout_changed: {id}"));
            }
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|error| error.to_string())?
                .as_millis();
            let directory = match input.get("captureDirectory").and_then(Value::as_str) {
                Some(path) => PathBuf::from(path),
                None => app
                    .state::<NativeBrowser>()
                    .directories
                    .cache_dir
                    .join("browser-captures")
                    .join(&binding.host_instance_id),
            };
            std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
            let path = directory.join(format!(
                "{id}-{stamp}-{}.png",
                PAGE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            let mut file = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path)
                .map_err(|error| error.to_string())?;
            file.write_all(&capture.bytes)
                .map_err(|error| error.to_string())?;
            file.sync_all().map_err(|error| error.to_string())?;
            return Ok(
                json!({"contentRef":path,"contentType":"image/png","width":capture.width,"height":capture.height,"sourcePage":{"hostInstanceId":binding.host_instance_id,"windowLabel":binding.window_label,"previewId":id,"url":page.url,"capturedAt":stamp.to_string(),"range":"viewport"},"viewport":page.viewport}),
            );
        }
        "close" => {
            navigation::operate(view.clone(), "dispose").await?;
            view.close().map_err(|error| error.to_string())?;
            app.state::<NativeBrowser>()
                .pages
                .lock()
                .map_err(|_| "native_browser_state_unavailable")?
                .remove(id);
            app.state::<NativeBrowser>().page_changed.notify_all();
            page.status = "closed".into();
            page.visible = false;
            publish(&app, &page);
            return Ok(json!({"previewId":id,"status":"closed"}));
        }
        _ => return Err(format!("Unsupported browser action: {action}")),
    }
    // Page-load callbacks own navigation state. A layout/focus request must not
    // restore an older cloned URL or status after one of those callbacks.
    let page = if tool_request && matches!(action, "reload" | "navigate") {
        ready_page(app.clone(), id.to_string()).await?
    } else {
        page_state(&app, id)?
    };
    if action != "layout" {
        #[cfg(windows)]
        control_indicator::publish_current(&app, id)?;
        #[cfg(not(windows))]
        publish(&app, &page);
    }
    serde_json::to_value(page).map_err(|error| error.to_string())
}

async fn eval(view: tauri::Webview, script: String) -> Result<Value, String> {
    let preview_id = view.label().to_string();
    let script = format!("(()=>{{try{{return {{ok:true,data:({script})}}}}catch(error){{return {{ok:false,message:String(error)}}}}}})()");
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    view.eval_with_callback(script, move |value| {
        let _ = tx.send(value);
    })
    .map_err(|error| error.to_string())?;
    let value =
        tauri::async_runtime::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(10)))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| format!("native_browser_evaluation_failed: {preview_id}; {error}"))?;
    let mut result: Value =
        serde_json::from_str(&value).map_err(|error| format!("Browser evaluation: {error}"))?;
    if result["ok"] != true {
        return Err(format!(
            "native_browser_evaluation_failed: {preview_id}; {}",
            result["message"]
                .as_str()
                .unwrap_or("Invalid browser evaluation response")
        ));
    }
    Ok(result["data"].take())
}

struct Capture {
    bytes: Vec<u8>,
    width: i64,
    height: i64,
}

fn bind_preview_target(app: &tauri::AppHandle, id: &str, run: Option<&str>) -> Result<(), String> {
    let Some(run) = run else { return Ok(()) };
    let state = app.state::<NativeBrowser>();
    let mut pages = state
        .pages
        .lock()
        .map_err(|_| "native_browser_state_unavailable")?;
    let session = pages
        .get(id)
        .ok_or("native_browser_page_closed")?
        .session_id
        .clone();
    // Keep already-admitted pages available to the read-only roster. Legacy reads still have just one current page.
    for page in pages.values_mut() {
        if page.preview_id != id
            && page.session_id == session
            && page.preview_run_id.as_deref() == Some(run)
        {
            page.preview_sequence = 0;
        }
    }
    let page = pages.get_mut(id).ok_or("native_browser_page_closed")?;
    page.preview_run_id = Some(run.to_string());
    page.preview_sequence = PAGE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

async fn control_preview(
    app: tauri::AppHandle,
    session: Option<String>,
    input: Value,
) -> Result<Value, String> {
    let run = string(&input, "runId")?;
    if session.is_none() {
        return Err("native_browser_preview_session_required".into());
    }
    let state = app.state::<NativeBrowser>();
    let Ok(_capture_owner) = state.previewing.try_lock() else {
        return Ok(json!({"pending":true}));
    };
    let roster = || -> Result<Vec<Page>, String> {
        let mut pages: Vec<_> = state
            .pages
            .lock()
            .map_err(|_| "native_browser_state_unavailable")?
            .values()
            .filter(|p| p.session_id == session && p.preview_run_id.as_deref() == Some(run))
            .cloned()
            .collect();
        pages.sort_by(|a, b| a.preview_id.cmp(&b.preview_id));
        Ok(pages)
    };
    let pages = roster()?;
    if input["allWindows"] == true {
        // One existing WebView snapshot per turn. A busy/erroring page never takes its sibling's identity.
        let after = input["afterPreviewId"].as_str().unwrap_or_default();
        let sample = pages
            .iter()
            .find(|p| p.preview_id.as_str() > after)
            .or(pages.first());
        let captured = if let Some(page) = sample {
            Some(capture_control_page(&app, page).await)
        } else {
            None
        };
        let mut windows = Vec::new();
        for p in roster()? {
            let target = preview_target(&p);
            if let Some(old) = sample.filter(|s| {
                s.preview_id == p.preview_id
                    && s.url == p.url
                    && s.preview_sequence == p.preview_sequence
                    && s.status == p.status
                    && s.surface.generation == p.surface.generation
                    && s.surface.sequence == p.surface.sequence
                    && s.surface.viewport_revision == p.surface.viewport_revision
            }) {
                match captured.as_ref().expect("sampled page") {
                    Ok(view) => windows.push(view.clone()),
                    Err(error) => windows.push(
                        json!({"state":"failed","target":preview_target(old),"frameError":error}),
                    ),
                }
            } else if p.status != "ready" {
                windows.push(json!({"state":"updating","target":target,"reason":p.status}));
            } else {
                windows.push(json!({"state":"starting","target":target,"pending":true}));
            }
        }
        return Ok(json!({"windows":windows,"sampledPreviewId":sample.map(|p|&p.preview_id)}));
    }
    let page = pages
        .iter()
        .filter(|p| p.preview_sequence != 0)
        .max_by_key(|p| p.preview_sequence);
    let Some(page) = page else {
        return Ok(if input["expectedPreviewId"].is_string() {
            json!({"state":"closed","reason":"native_browser_page_closed"})
        } else {
            json!({"state":"inactive"})
        });
    };
    capture_control_page(&app, page).await
}

fn preview_target(page: &Page) -> Value {
    json!({"previewId":page.preview_id,"title":page.navigation.title,"url":page.url,"hostInstanceId":page.binding.host_instance_id,
        "windowLabel":page.binding.window_label,"sessionId":page.session_id})
}

async fn capture_control_page(app: &tauri::AppHandle, page: &Page) -> Result<Value, String> {
    let target = preview_target(page);
    if page.status != "ready" {
        return Ok(json!({"state":"updating","target":target,"reason":page.status}));
    }
    let view = app
        .get_webview(&page.preview_id)
        .ok_or("native_browser_page_closed")?;
    let geometry = (
        page.surface.generation,
        page.surface.sequence,
        page.surface.viewport_revision,
    );
    #[cfg(windows)]
    let frame = match show_offscreen_for_capture(&app, &page.preview_id, &view) {
        Ok(previous) => {
            let frame = capture_preview(view.clone()).await;
            if let Some(previous) = previous {
                hide_after_offscreen_capture(&app, &page.preview_id, &view, previous, geometry);
            }
            frame
        }
        Err(error) => Err(error),
    };
    #[cfg(not(windows))]
    let frame = capture_preview(view).await;
    let current = page_state(&app, &page.preview_id)?;
    if current.preview_run_id != page.preview_run_id
        || current.preview_sequence != page.preview_sequence
        || current.url != page.url
        || current.status != "ready"
        || (
            current.surface.generation,
            current.surface.sequence,
            current.surface.viewport_revision,
        ) != geometry
    {
        return Ok(
            json!({"state":"updating","target":target,"reason":"native_browser_target_changed"}),
        );
    }
    match frame {
        Ok(frame) => Ok(json!({"state":"active","target":target,"frame":frame})),
        Err(error) => Ok(json!({"state":"failed","target":target,"frameError":error})),
    }
}

#[cfg(any(target_os = "macos", windows))]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewRegion {
    content_kind: String,
    rect: Option<[f64; 4]>,
}

#[cfg(any(target_os = "macos", windows))]
async fn preview_region(view: tauri::Webview) -> Result<PreviewRegion, String> {
    let value = eval(view, include_str!("preview_region.js").into()).await?;
    let region: PreviewRegion = serde_json::from_value(value).map_err(|error| error.to_string())?;
    if let Some([x, y, width, height]) = region.rect {
        if region.content_kind != "image"
            || ![x, y, width, height].iter().all(|value| value.is_finite())
            || x < 0.0
            || y < 0.0
            || width <= 0.0
            || height <= 0.0
            || x + width > 1.000001
            || y + height > 1.000001
        {
            return Err("native_browser_preview_region_invalid".into());
        }
    } else if region.content_kind != "viewport" {
        return Err("native_browser_preview_region_invalid".into());
    }
    Ok(region)
}

#[cfg(target_os = "macos")]
async fn capture_preview(view: tauri::Webview) -> Result<Value, String> {
    use objc2_foundation::{NSData, NSDataBase64EncodingOptions};
    let scale = view
        .window()
        .scale_factor()
        .map_err(|error| error.to_string())?;
    let size = view.size().map_err(|error| error.to_string())?;
    if size.width == 0 || size.height == 0 {
        return Err("native_browser_preview_empty_bounds".into());
    }
    let region = preview_region(view.clone()).await?;
    let [x, y, w, h] = region.rect.unwrap_or([0.0, 0.0, 1.0, 1.0]);
    let rect = [
        x * f64::from(size.width) / scale,
        y * f64::from(size.height) / scale,
        w * f64::from(size.width) / scale,
        h * f64::from(size.height) / scale,
    ];
    let width = 720.0 * rect[2] / rect[2].max(rect[3]) / scale;
    let capture = capture_macos(view, Some(width), region.rect.map(|_| rect)).await?;
    if capture.width > 722 || capture.height > 722 || capture.bytes.len() > 1_048_576 {
        return Err("native_browser_preview_frame_too_large".into());
    }
    let encoded = NSData::with_bytes(&capture.bytes)
        .base64EncodedStringWithOptions(NSDataBase64EncodingOptions::empty());
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_millis();
    Ok(
        json!({"sequence":PAGE_SEQUENCE.fetch_add(1, Ordering::Relaxed),"capturedAt":stamp.to_string(),
        "width":capture.width,"height":capture.height,"contentKind":region.content_kind,"dataUrl":format!("data:image/jpeg;base64,{encoded}")}),
    )
}

#[cfg(windows)]
async fn capture_preview(view: tauri::Webview) -> Result<Value, String> {
    use base64::Engine;
    let region = preview_region(view.clone()).await?;
    let capture = capture(view).await?;
    let rect = region.rect;
    let (bytes, width, height) = tauri::async_runtime::spawn_blocking(move || {
        preview_image::jpeg_region(&capture.bytes, rect)
    })
    .await
    .map_err(|error| error.to_string())??;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_millis();
    Ok(
        json!({"sequence":PAGE_SEQUENCE.fetch_add(1, Ordering::Relaxed),"capturedAt":stamp.to_string(),
        "width":width,"height":height,"contentKind":region.content_kind,"dataUrl":format!("data:image/jpeg;base64,{encoded}")}),
    )
}

#[cfg(not(any(target_os = "macos", windows)))]
async fn capture_preview(_view: tauri::Webview) -> Result<Value, String> {
    Err("native_browser_preview_requires_macos_or_windows".into())
}

#[cfg(target_os = "macos")]
async fn capture(view: tauri::Webview) -> Result<Capture, String> {
    capture_macos(view, None, None).await
}

#[cfg(target_os = "macos")]
async fn capture_macos(
    view: tauri::Webview,
    snapshot_width: Option<f64>,
    rect: Option<[f64; 4]>,
) -> Result<Capture, String> {
    use objc2::{AnyThread, MainThreadOnly};
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
    use objc2_foundation::{NSDictionary, NSError, NSNumber, NSPoint, NSRect, NSSize};
    use objc2_web_kit::WKSnapshotConfiguration;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    view.with_webview(move |platform| unsafe {
        let webview = macos_webview(platform);
        let completion = block2::RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
            let outcome = (|| {
                if let Some(error) = error.as_ref() {
                    return Err(error.localizedDescription().to_string());
                }
                let image = image
                    .as_ref()
                    .ok_or("WKWebView returned no snapshot image")?;
                // A TIFF round trip can leave one full-size raster resident per WebKit snapshot.
                let pixels = image
                    .CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None)
                    .ok_or("Snapshot image has no pixel representation")?;
                let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &pixels);
                // Preserve the point size as well as the pixels on Retina displays.
                bitmap.setSize(image.size());
                let data = bitmap
                    .representationUsingType_properties(
                        if snapshot_width.is_some() {
                            NSBitmapImageFileType::JPEG
                        } else {
                            NSBitmapImageFileType::PNG
                        },
                        &NSDictionary::new(),
                    )
                    .ok_or("Snapshot image encoding failed")?;
                Ok(Capture {
                    bytes: data.to_vec(),
                    width: bitmap.pixelsWide() as i64,
                    height: bitmap.pixelsHigh() as i64,
                })
            })();
            let _ = tx.send(outcome);
        });
        let configuration = WKSnapshotConfiguration::new(webview.mtm());
        if let Some([x, y, width, height]) = rect {
            configuration.setRect(NSRect::new(NSPoint::new(x, y), NSSize::new(width, height)));
        }
        if let Some(width) = snapshot_width {
            configuration.setSnapshotWidth(Some(&NSNumber::new_f64(width)));
            configuration.setAfterScreenUpdates(false);
        }
        webview.takeSnapshotWithConfiguration_completionHandler(Some(&configuration), &completion);
    })
    .map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        rx.recv_timeout(Duration::from_secs(15))
            .map_err(|error| error.to_string())?
    })
    .await
    .map_err(|error| error.to_string())?
}

/// A hidden WebView2 produces no frames, so CapturePreview would never complete.
/// Render the page outside the host window's client area for this capture: it
/// is drawn by WebView2 but never shown, and the GUI's layout state is unchanged.
/// Returns the bounds to restore, or None for a page the GUI already shows.
#[cfg(windows)]
fn show_offscreen_for_capture(
    app: &tauri::AppHandle,
    id: &str,
    view: &tauri::Webview,
) -> Result<Option<tauri::Rect>, String> {
    let state = app.state::<NativeBrowser>();
    // Layout changes take this lock while they show, hide or move the page.
    let pages = state
        .pages
        .lock()
        .map_err(|_| "native_browser_state_unavailable")?;
    let current = pages.get(id).ok_or("native_browser_page_closed")?;
    if current.visible {
        return Ok(None);
    }
    let previous = view.bounds().map_err(|error| error.to_string())?;
    let size = current
        .surface
        .bounds
        .map(|[_, _, width, height]| tauri::LogicalSize::new(width, height).into())
        .unwrap_or(previous.size);
    view.set_bounds(tauri::Rect {
        position: tauri::PhysicalPosition::new(-16000, -16000).into(),
        size,
    })
    .map_err(|error| error.to_string())?;
    view.show().map_err(|error| error.to_string())?;
    Ok(Some(previous))
}

/// Hide again only if the GUI did not change this page's layout meanwhile; a
/// newer layout already owns its visibility and the capture reports the change.
#[cfg(windows)]
fn hide_after_offscreen_capture(
    app: &tauri::AppHandle,
    id: &str,
    view: &tauri::Webview,
    previous: tauri::Rect,
    geometry: (u64, u64, u64),
) {
    let state = app.state::<NativeBrowser>();
    let Ok(pages) = state.pages.lock() else {
        return;
    };
    if pages.get(id).is_some_and(|current| {
        !current.visible
            && (
                current.surface.generation,
                current.surface.sequence,
                current.surface.viewport_revision,
            ) == geometry
    }) {
        let _ = view.hide();
        let _ = view.set_bounds(previous);
    }
}

/// WebView2 renders its own viewport into a PNG stream, independent of window
/// stacking. The completion handler runs on the GUI thread that owns the WebView.
#[cfg(windows)]
async fn capture(view: tauri::Webview) -> Result<Capture, String> {
    use webview2_com::{
        CapturePreviewCompletedHandler,
        Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
    };
    use windows::Win32::System::Com::{
        IStream, StructuredStorage::CreateStreamOnHGlobal, STATFLAG_NONAME, STATSTG,
        STREAM_SEEK_SET,
    };
    fn read_stream(stream: &IStream) -> windows::core::Result<Vec<u8>> {
        unsafe {
            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME)?;
            if stat.cbSize > 64 * 1024 * 1024 {
                return Err(windows::core::Error::new(
                    windows::Win32::Foundation::E_OUTOFMEMORY,
                    "WebView2 capture exceeds 64 MiB",
                ));
            }
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            let mut bytes = vec![0u8; stat.cbSize as usize];
            let mut read = 0u32;
            stream
                .Read(
                    bytes.as_mut_ptr().cast(),
                    bytes.len() as u32,
                    Some(&mut read),
                )
                .ok()?;
            bytes.truncate(read as usize);
            Ok(bytes)
        }
    }
    let (tx, rx) = std::sync::mpsc::sync_channel::<Result<Vec<u8>, String>>(1);
    view.with_webview(move |platform| {
        let failed = tx.clone();
        let started = (|| -> windows::core::Result<()> {
            unsafe {
                let webview = platform.controller().CoreWebView2()?;
                let stream = CreateStreamOnHGlobal(Default::default(), true)?;
                let target = stream.clone();
                let handler = CapturePreviewCompletedHandler::create(Box::new(move |result| {
                    let outcome = result
                        .and_then(|()| read_stream(&target))
                        .map_err(|error| format!("WebView2 capture failed: {error}"));
                    let _ = tx.send(outcome);
                    Ok(())
                }));
                webview.CapturePreview(
                    COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                    &stream,
                    &handler,
                )
            }
        })();
        if let Err(error) = started {
            let _ = failed.send(Err(format!("WebView2 capture failed: {error}")));
        }
    })
    .map_err(|error| error.to_string())?;
    let bytes = tauri::async_runtime::spawn_blocking(move || {
        rx.recv_timeout(Duration::from_secs(15))
            .map_err(|error| error.to_string())?
    })
    .await
    .map_err(|error| error.to_string())??;
    let (width, height) = png_dimensions(&bytes)?;
    Ok(Capture {
        bytes,
        width,
        height,
    })
}

/// Width and height from the PNG IHDR chunk.
#[cfg(any(windows, test))]
fn png_dimensions(bytes: &[u8]) -> Result<(i64, i64), String> {
    if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" || &bytes[12..16] != b"IHDR" {
        return Err("WebView2 capture is not a PNG image".into());
    }
    let read = |offset: usize| {
        u32::from_be_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]) as i64
    };
    let (width, height) = (read(16), read(20));
    if width == 0 || height == 0 {
        return Err("WebView2 capture is empty; the preview may not be rendered".into());
    }
    Ok((width, height))
}

#[cfg(not(any(target_os = "macos", windows)))]
async fn capture(_view: tauri::Webview) -> Result<Capture, String> {
    Err("Native viewport capture is not implemented for this platform.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_frame_requires_a_nonempty_rounded_rect() {
        assert_eq!(
            parse_chat_frame(&json!([342, 410, 40, 40, 20])).unwrap(),
            [342.0, 410.0, 40.0, 40.0, 20.0]
        );
        for bad in [
            json!([]),
            json!([0, 0, 0, 40, 0]),
            json!([-1, 0, 40, 40, 0]),
            json!([0, 0, 40, 36, 20]),
        ] {
            assert!(parse_chat_frame(&bad).is_err());
        }
    }

    #[test]
    fn png_dimensions_come_from_the_header_and_reject_empty_frames() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&1280u32.to_be_bytes());
        png.extend_from_slice(&720u32.to_be_bytes());
        assert_eq!(png_dimensions(&png).unwrap(), (1280, 720));
        let mut empty = png.clone();
        empty[16..20].copy_from_slice(&0u32.to_be_bytes());
        assert!(png_dimensions(&empty).is_err());
        assert!(png_dimensions(b"GIF89a").is_err());
    }

    #[test]
    fn local_new_window_targets_preserve_the_clicked_query_and_fragment() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("with space #.html");
        std::fs::write(&path, "<h1 id='section'>Section</h1>").unwrap();
        let base = page_url(&json!({"filePath":path})).unwrap();
        let link = base.join("?view=side%20bar#section").unwrap();
        assert_eq!(new_window_url(link.clone()).unwrap(), link);
        assert_ne!(base, link);
        assert!(page_url(&json!({"url":link})).is_err());
        assert!(new_window_url(tauri::Url::parse("about:blank").unwrap()).is_err());
    }

    #[test]
    fn page_reuse_preserves_resource_and_session_identity() {
        let page = Page {
            binding: HostBinding {
                host_instance_id: "host".into(),
                window_label: "main".into(),
            },
            preview_id: "preview-1".into(),
            url: "file:///input/interactive-test.html".into(),
            session_id: Some("session:one".into()),
            service_id: None,
            kind: "page".into(),
            document_review: false,
            service_owner: "file".into(),
            status: "ready".into(),
            visible: false,
            surface: SurfaceState::default(),
            viewport: Viewport::default(),
            navigation: navigation::Snapshot::default(),
            zoom: 1.0,
            load_error: None,
            preview_run_id: None,
            preview_sequence: 0,
            #[cfg(windows)]
            control: ControlState::default(),
        };
        assert!(
            page.matches_target(&page.session_id, &page.url, &None, "page"),
            "a hidden user page can be reused by a tool"
        );
        assert!(!page.matches_target(&Some("session:two".into()), &page.url, &None, "page"));
        assert!(!page.matches_target(
            &page.session_id,
            "file:///project/interactive-test.html",
            &None,
            "page"
        ));
        assert!(!page.matches_target(
            &page.session_id,
            &page.url,
            &Some("service:one".into()),
            "page"
        ));
        assert!(!page.matches_target(&page.session_id, &page.url, &None, "achbit"));
    }
}
