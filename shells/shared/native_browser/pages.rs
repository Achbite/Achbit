//! Creation, navigation and disposal share a single Host-owned page catalogue.
#[cfg(any(windows, target_os = "macos"))]
use super::control_indicator::ControlIndicator;
#[cfg(feature = "debug-control")]
use super::debug;
use super::{
    command::execute_request, navigation, page_state, publish, resource_id,
    snapshot::bind_preview_target, string, surface::set_viewport, HostBinding, NativeBrowser, Page,
    SurfaceState, Viewport,
};
#[cfg(windows)]
use super::{control_indicator, ControlState};
use serde_json::{json, Value};
use std::time::Duration;
use tauri::{Emitter, Manager, WebviewUrl};

fn file_page_url(path: &std::path::Path) -> Result<tauri::Url, String> {
    let path = path
        .canonicalize()
        .map_err(|error| format!("Browser file: {error}"))?;
    if !path.is_file() {
        return Err("Browser target is not a file.".into());
    }
    tauri::Url::from_file_path(path).map_err(|_| "Invalid browser file path.".into())
}

pub(super) fn new_window_url(url: tauri::Url) -> Result<tauri::Url, String> {
    if url.scheme() != "file" {
        return web_page_url(url);
    }
    let mut target = file_page_url(&url.to_file_path().map_err(|_| "Invalid browser file URL")?)?;
    target.set_query(url.query());
    target.set_fragment(url.fragment());
    Ok(target)
}

pub(super) fn page_url(input: &Value) -> Result<tauri::Url, String> {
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
pub(super) async fn ready_page(app: tauri::AppHandle, preview_id: String) -> Result<Page, String> {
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

pub(super) struct OpenRequest<'a> {
    pub binding: HostBinding,
    pub session_id: Option<String>,
    pub preview_run_id: Option<&'a str>,
    #[cfg(any(windows, target_os = "macos"))]
    pub control_binding: &'a Value,
    pub input: &'a Value,
    pub action: &'a str,
    pub new_window_target: Option<tauri::Url>,
    pub requested_viewport: Option<Viewport>,
}

pub(super) async fn open(app: tauri::AppHandle, request: OpenRequest<'_>) -> Result<Value, String> {
    let OpenRequest {
        binding,
        session_id,
        preview_run_id,
        #[cfg(any(windows, target_os = "macos"))]
        control_binding,
        input,
        action,
        new_window_target,
        requested_viewport,
    } = request;
    let tool_request = preview_run_id.is_some();
    let state = app.state::<NativeBrowser>();
    let opening = state.opening.lock().await;
    let service_id = input["serviceId"].as_str().map(str::to_string);
    let url = if let Some(target) = new_window_target {
        target
    } else if action == "openSelf" {
        crate::bundled_app_url("index.html")?
    } else if let Some(service_id) = service_id.as_deref() {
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
        page_url(input)?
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
        bind_preview_target(&app, &page.preview_id, preview_run_id)?;
        #[cfg(any(windows, target_os = "macos"))]
        let _control = if tool_request {
            Some(ControlIndicator::begin(
                &app,
                control_binding,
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
        binding,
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

    let self_bootstrap = (action == "openSelf").then(|| state.self_bootstrap.clone());
    create_webview(&app, page, url, self_bootstrap).await?;
    let page = page_state(&app, &id)?;
    bind_preview_target(&app, &id, preview_run_id)?;
    #[cfg(windows)]
    control_indicator::publish_current(&app, &id)?;
    #[cfg(not(windows))]
    publish(&app, &page);
    drop(opening);
    if tool_request {
        #[cfg(any(windows, target_os = "macos"))]
        let _control = ControlIndicator::begin(&app, control_binding, Some(&id))?;
        return serde_json::to_value(ready_page(app.clone(), id).await?)
            .map_err(|error| error.to_string());
    }
    serde_json::to_value(page).map_err(|error| error.to_string())
}

async fn create_webview(
    app: &tauri::AppHandle,
    page: Page,
    url: tauri::Url,
    self_bootstrap: Option<String>,
) -> Result<(), String> {
    let window_label = page.binding.window_label.clone();
    let viewport = page.viewport;
    let document_review = page.document_review;
    let app_for_create = app.clone();
    let id_for_create = page.preview_id.clone();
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
                .get_window(&window_label)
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
    Ok(())
}

pub(super) async fn history(
    app: &tauri::AppHandle,
    id: &str,
    view: tauri::Webview,
    action: &str,
) -> Result<(), String> {
    let snapshot = navigation::operate(view, action).await?;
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
    navigation::changed(app, id, snapshot);
    Ok(())
}

pub(super) fn navigate(
    app: &tauri::AppHandle,
    id: &str,
    view: &tauri::Webview,
    page: &Page,
    action: &str,
    input: &Value,
) -> Result<(), String> {
    let url = if action == "navigate" {
        if page.kind == "achbit" {
            return Err("The Achbit preview remains connected to its original Host; open a separate page to navigate.".into());
        }
        Some(page_url(input)?)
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
        navigation::failed(app, id, message.clone());
        return Err(message);
    }
    Ok(())
}

pub(super) async fn close(
    app: &tauri::AppHandle,
    id: &str,
    view: tauri::Webview,
    mut page: Page,
) -> Result<Value, String> {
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
    publish(app, &page);
    Ok(json!({"previewId":id,"status":"closed"}))
}
