//! Native viewport capture and read-only control previews share a capture lock.
#[cfg(any(windows, target_os = "macos"))]
use super::eval;
#[cfg(target_os = "macos")]
use super::macos_webview;
#[cfg(windows)]
use super::preview_image;
use super::{page_state, string, HostBinding, NativeBrowser, Page, PAGE_SEQUENCE};
#[cfg(any(windows, target_os = "macos"))]
use serde::Deserialize;
use serde_json::{json, Value};
#[cfg(any(windows, target_os = "macos"))]
use std::time::Duration;
use std::{
    io::Write,
    path::PathBuf,
    sync::atomic::Ordering,
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::Manager;

pub(super) struct Capture {
    pub(super) bytes: Vec<u8>,
    pub(super) width: i64,
    pub(super) height: i64,
}

pub(super) async fn save(
    app: &tauri::AppHandle,
    id: &str,
    view: tauri::Webview,
    binding: &HostBinding,
    input: &Value,
) -> Result<Value, String> {
    let state = app.state::<NativeBrowser>();
    let _capture_owner = state.previewing.lock().await;
    let mut page = page_state(app, id)?;
    page.url = view.url().map_err(|error| error.to_string())?.to_string();
    // A capture belongs to one acknowledged surface geometry.
    let geometry = (
        page.surface.generation,
        page.surface.sequence,
        page.surface.viewport_revision,
    );
    #[cfg(windows)]
    let offscreen = show_offscreen_for_capture(app, id, &view)?;
    let captured = capture(view.clone()).await;
    #[cfg(windows)]
    if let Some(previous) = offscreen {
        hide_after_offscreen_capture(app, id, &view, previous, geometry);
    }
    let capture = captured?;
    let current = page_state(app, id)?;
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
    Ok(
        json!({"contentRef":path,"contentType":"image/png","width":capture.width,"height":capture.height,"sourcePage":{"hostInstanceId":binding.host_instance_id,"windowLabel":binding.window_label,"previewId":id,"url":page.url,"capturedAt":stamp.to_string(),"range":"viewport"},"viewport":page.viewport}),
    )
}

pub(super) fn bind_preview_target(
    app: &tauri::AppHandle,
    id: &str,
    run: Option<&str>,
) -> Result<(), String> {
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

pub(super) async fn control_preview(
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
    // The existing run-scoped roster can retire a timeout after a late layout.
    // A visible frame alone is not an acknowledgement of this activation.
    let surface = &page.surface;
    let visible_activation = (page.visible
        && surface.reason == "visible"
        && surface.activation_id != 0
        && surface.activation_id == surface.activation_ack)
        .then_some(surface.activation_ack);
    json!({"previewId":page.preview_id,"title":page.navigation.title,"url":page.url,"hostInstanceId":page.binding.host_instance_id,
        "windowLabel":page.binding.window_label,"sessionId":page.session_id,"visibleActivationId":visible_activation})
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
pub(super) async fn capture(view: tauri::Webview) -> Result<Capture, String> {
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
pub(super) async fn capture(view: tauri::Webview) -> Result<Capture, String> {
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
pub(super) fn png_dimensions(bytes: &[u8]) -> Result<(i64, i64), String> {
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
pub(super) async fn capture(_view: tauri::Webview) -> Result<Capture, String> {
    Err("Native viewport capture is not implemented for this platform.".into())
}
