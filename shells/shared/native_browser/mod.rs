//! Physical native page owner. This module never advances a Session or executes a
//! tool policy: Kernel invokes the same exact page operations as the GUI controls.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use tauri::{Emitter, Manager};

#[cfg(target_os = "macos")]
mod accessibility_macos;
#[cfg(windows)]
mod chat_overlay_windows;
mod command;
#[cfg(any(windows, target_os = "macos"))]
mod control_indicator;
#[cfg(feature = "debug-control")]
pub mod debug;
#[cfg(feature = "debug-control")]
mod debug_metrics;
mod navigation;
mod pages;
#[cfg(any(windows, test))]
mod preview_image;
mod services;
mod snapshot;
mod surface;
pub mod tools_menu;
mod viewport;

pub use command::execute;
#[cfg(windows)]
use control_indicator::ControlState;
use pages::page_url;
#[cfg(feature = "debug-control")]
use snapshot::capture;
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

#[cfg(test)]
mod tests {
    use super::*;
    use super::{pages::new_window_url, snapshot::png_dimensions, surface::parse_chat_frame};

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
