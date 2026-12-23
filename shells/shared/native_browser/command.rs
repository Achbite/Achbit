//! Dispatch GUI and Kernel commands only after checking the Host, session and target page.
#[cfg(windows)]
use super::control_indicator;
#[cfg(any(windows, target_os = "macos"))]
use super::control_indicator::ControlIndicator;
#[cfg(feature = "debug-control")]
use super::debug;
#[cfg(not(windows))]
use super::publish;
use super::{
    checked_binding, eval, page_state, pages, services, snapshot, string, surface, NativeBrowser,
    Viewport,
};
use serde_json::{json, Value};
use tauri::Manager;

/// Every operation names an exact Host/window; existing page operations also
/// require an exact preview id. No lookup by the most recently focused window.
pub async fn execute(app: tauri::AppHandle, binding: Value, input: Value) -> Result<Value, String> {
    execute_request(app, binding, input, None).await
}

pub(super) async fn execute_request(
    app: tauri::AppHandle,
    binding: Value,
    input: Value,
    new_window_target: Option<tauri::Url>,
) -> Result<Value, String> {
    let session_id = binding["sessionId"].as_str().map(str::to_string);
    let preview_run_id = binding["runId"].as_str();
    let tool_request = preview_run_id.is_some();
    #[cfg(any(windows, target_os = "macos"))]
    let control_binding = &binding;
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
        return snapshot::control_preview(app, session_id, input).await;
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
        return pages::open(
            app,
            pages::OpenRequest {
                binding,
                session_id,
                preview_run_id,
                #[cfg(any(windows, target_os = "macos"))]
                control_binding,
                input: &input,
                action,
                new_window_target,
                requested_viewport,
            },
        )
        .await;
    }
    let id = string(&input, "previewId")?;
    let mut page = page_state(&app, id)?;
    if session_id.is_some() && page.session_id != session_id {
        return Err("native_browser_page_session_mismatch".into());
    }
    let view = app.get_webview(id).ok_or("native_browser_page_closed")?;
    let controls_page = tool_request
        && matches!(
            action,
            "act" | "capture" | "activate" | "navigate" | "reload"
        );
    if controls_page {
        snapshot::bind_preview_target(&app, id, preview_run_id)?;
    }
    #[cfg(any(windows, target_os = "macos"))]
    let _control = if controls_page {
        Some(ControlIndicator::begin(&app, control_binding, Some(id))?)
    } else {
        None
    };
    if matches!(action, "act" | "capture" | "reviewStart") {
        page = pages::ready_page(app.clone(), id.to_string()).await?;
    }
    match action {
        "back" | "forward" | "stop" => pages::history(&app, id, view, action).await?,
        "setZoom" => surface::set_zoom(&app, id, &view, &page, &input)?,
        "find" | "endFind" => {
            return eval(view, format!("({})({input})", include_str!("find.js"))).await;
        }
        "setViewport" => {
            return serde_json::to_value(surface::set_viewport(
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
            let result = surface::activate(app, page).await?;
            view.window()
                .set_focus()
                .map_err(|error| error.to_string())?;
            view.set_focus().map_err(|error| error.to_string())?;
            return Ok(result);
        }
        "activate" => return surface::activate(app, page).await,
        "reviewStart" => {
            if !page.visible {
                return Err("Open the page before annotating it.".into());
            }
            let options = json!({
                "labels": input["labels"],
                "annotation": input["annotation"],
                "reviewId": input["reviewId"],
                "palette": input["palette"],
            });
            return eval(view, format!("{}({options})", include_str!("review.js"))).await;
        }
        "reviewRead" | "reviewAcknowledge" | "reviewEnd" => {
            let annotation_id = if action == "reviewAcknowledge" {
                Some(string(&input, "id")?)
            } else {
                None
            };
            let options = json!({
                "action": action,
                "reviewId": input["reviewId"],
                "id": annotation_id,
                "palette": input["palette"],
            });
            return eval(
                view,
                format!("{}({options})", include_str!("review_command.js")),
            )
            .await;
        }
        "bindSurface" => return surface::bind(&app, id, tool_request),
        "activationResult" => return surface::activation_result(&app, id, tool_request, &input),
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
        "navigate" | "reload" => pages::navigate(&app, id, &view, &page, action, &input)?,
        "layout" => {
            if let Some(unchanged) = surface::layout(&app, id, &view, tool_request, &input)? {
                return Ok(unchanged);
            }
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
        "capture" => return snapshot::save(&app, id, view, &binding, &input).await,
        "close" => return pages::close(&app, id, view, page).await,
        _ => return Err(format!("Unsupported browser action: {action}")),
    }
    // Page-load callbacks own navigation state. A layout/focus request must not
    // restore an older cloned URL or status after one of those callbacks.
    let page = if tool_request && matches!(action, "reload" | "navigate") {
        pages::ready_page(app.clone(), id.to_string()).await?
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
