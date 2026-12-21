//! GUI surface ownership, activation acknowledgements, viewport and chat overlay.
#[cfg(windows)]
use super::chat_overlay_windows;
#[cfg(any(windows, target_os = "macos"))]
use super::SurfaceState;
#[cfg(target_os = "macos")]
use super::{accessibility_macos, macos_webview};
use super::{pages::ready_page, publish, string, NativeBrowser, Page, Viewport, PAGE_SEQUENCE};
use serde_json::{json, Value};
use std::{sync::atomic::Ordering, time::Duration};
use tauri::{Emitter, Manager};

#[cfg(any(windows, target_os = "macos", test))]
pub(super) fn parse_chat_frame(value: &Value) -> Result<[f64; 5], String> {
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

pub(super) fn set_viewport(
    app: &tauri::AppHandle,
    id: &str,
    viewport: Viewport,
) -> Result<Page, String> {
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

pub(super) async fn activate(app: tauri::AppHandle, page: Page) -> Result<Value, String> {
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
                "native_browser_page_not_visible: {}; reason={}; session={}; activationId={activation_id}",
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

pub(super) fn set_zoom(
    app: &tauri::AppHandle,
    id: &str,
    view: &tauri::Webview,
    page: &Page,
    input: &Value,
) -> Result<(), String> {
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
    Ok(())
}

pub(super) fn bind(app: &tauri::AppHandle, id: &str, tool_request: bool) -> Result<Value, String> {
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
    binding["surface"]["supportsChatOverlay"] = json!(cfg!(any(windows, target_os = "macos")));
    Ok(binding)
}

pub(super) fn activation_result(
    app: &tauri::AppHandle,
    id: &str,
    tool_request: bool,
    input: &Value,
) -> Result<Value, String> {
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
        let reason = string(input, "reason")?;
        if reason != "sessionNotSelected" {
            return Err("Invalid activation result.".into());
        }
        current.surface.activation_ack = current.surface.activation_id;
        current.surface.reason = reason.into();
        state.page_changed.notify_all();
    }
    serde_json::to_value(current).map_err(|error| error.to_string())
}

/// Stale layout messages return the current page immediately. Applied layouts
/// re-read page state after releasing the lock so navigation can complete.
pub(super) fn layout(
    app: &tauri::AppHandle,
    id: &str,
    view: &tauri::Webview,
    tool_request: bool,
    input: &Value,
) -> Result<Option<Value>, String> {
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
        return serde_json::to_value(current)
            .map(Some)
            .map_err(|error| error.to_string());
    }
    let visible = input["visible"].as_bool().ok_or("visible is required")?;
    let reason = if visible {
        "visible"
    } else {
        let reason = string(input, "reason")?;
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
        let resized = !current.visible || current.surface.available_bounds != Some(available);
        if resized {
            current.surface.bounds = Some(apply_viewport(
                view,
                current.viewport,
                current.zoom,
                available,
            )?);
            current.surface.available_bounds = Some(available);
        }
        #[cfg(any(windows, target_os = "macos"))]
        update_chat_mask(view, &mut current.surface, chat, resized)?;
        if !current.visible {
            view.show().map_err(|error| error.to_string())?;
        }
    } else {
        #[cfg(any(windows, target_os = "macos"))]
        update_chat_mask(view, &mut current.surface, None, false)?;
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
    Ok(None)
}
