//! Capture and project one exact window. Only validated frames keep their image files.
use super::{
    accessibility, on_main_thread, rect_json, window_catalog::activate_pixel_target,
    window_snapshot, AXIsProcessTrusted, CGPreflightScreenCaptureAccess, Observation, Rect,
    VisualObservation,
};
use crate::mac_observation::{self, Kind};
use serde_json::{json, Value};
use std::{
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(super) unsafe fn observe(
    app: &crate::runtime::MainThread,
    input: &Value,
    bundle: &str,
    pid: i32,
    binding: &Value,
    activate_requested: bool,
) -> Result<(Observation, Value), String> {
    let window_id = input["windowId"].as_u64().map(|id| id as u32);
    let foreground = crate::protocol::foreground_requested(input);
    let kind = Kind::parse(input)?;
    let pixels = kind == Kind::Pixels;
    if kind == Kind::Ax && activate_requested {
        // Reads the run's existing ownership only. In the usual AX-only case
        // this does not enumerate SCK content or start/stop any stream.
        crate::sharing::request(json!({"operation":"enterAX"}), binding)?;
    }
    let owner = binding.clone();
    let (mut items, accessibility, window_info, window_id, bounds) = if pixels {
        let id =
            window_id.ok_or("Pixel observation requires an exact windowId from listWindows")?;
        let (window_pid, bounds) = window_snapshot(id)?;
        if window_pid != pid {
            return Err("Window does not belong to the requested app".into());
        }
        if foreground && activate_requested {
            activate_pixel_target(app, pid, id, bounds)?;
        }
        on_main_thread(app, move || {
            crate::indicator::observe_target(&owner, id, pid, bounds, true);
            accessibility::release_window();
            Ok(())
        })?;
        (
            Vec::new(),
            json!({"available":false,"reason":"notRequested"}),
            json!({"windowId":id,"pid":pid,"bounds":rect_json(bounds)}),
            id,
            bounds,
        )
    } else {
        accessibility::with_accessibility(app, pid, move |root| {
            accessibility::observe_window(
                root,
                window_id,
                pid,
                &owner,
                kind,
                foreground && activate_requested,
            )
        })?
    };
    let id = app.resource_id();
    let mut image_fields = json!({});
    let mut observed_at = Instant::now();
    // Only a fully validated observation owns an image artifact.
    let mut uncommitted_image = PendingImage(None);
    let visual = if kind == Kind::Ax {
        None
    } else {
        let request = if let Some(generation) = input.get("expectedGeneration") {
            json!({"operation":"validate","windowId":window_id,"generation":generation})
        } else {
            json!({"operation":"ensure","windowId":window_id,"pid":pid})
        };
        let sharing = crate::sharing::request(request, binding)?;
        let generation = sharing["generation"]
            .as_u64()
            .ok_or("Missing sharing generation")?;
        let (path, frame) = write_window_image(input, binding, window_id, &id, generation, bounds)?;
        uncommitted_image.0 = Some(path.clone());
        observed_at = observed_at
            .checked_sub(Duration::from_millis(
                frame["ageMillis"].as_u64().ok_or("Missing frame age")?,
            ))
            .ok_or("Invalid frame age")?;
        crate::protocol::check_observation_age(observed_at.elapsed())?;
        let width = frame["width"]
            .as_f64()
            .filter(|v| *v > 0.0)
            .ok_or("Invalid frame width")?;
        let height = frame["height"]
            .as_f64()
            .filter(|v| *v > 0.0)
            .ok_or("Invalid frame height")?;
        crate::sharing::validate(binding, window_id, generation)?;
        image_fields = json!({"contentRef":path,"contentType":"image/png","width":width,"height":height,
            "sharing":sharing,"frame":frame,"imagePixelsPerWindowPoint":{"x":width/bounds.size.width,"y":height/bounds.size.height}});
        Some(VisualObservation {
            width,
            height,
            generation,
            selected_by_user: sharing["selectedByUser"] == true,
        })
    };
    if !pixels {
        accessibility::with_observed_window(app, pid, move |_, window| window.validate_geometry())?;
    }
    if window_snapshot(window_id)? != (pid, bounds) {
        return Err("Target window changed during observation; observe again".into());
    }
    mac_observation::project_elements(
        &mut items,
        bounds.logical(),
        visual.map(|v| (v.width, v.height)),
    )?;
    let captured_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis()
        .to_string();
    let mode = if foreground {
        "foreground"
    } else {
        "background"
    };
    let mut output = json!({"observationId":id,"app":bundle,"window":window_info,"mode":mode,"elements":items,"accessibility":accessibility,
        "capturedAt":captured_at,"hasScreenshot":visual.is_some(),
        "coordinateSpace":if visual.is_some() {"window screenshot pixels"} else {"windowPoints"},
        "observationType":if pixels {"pixels"} else {"accessibility"},
        "inputFocus":if pixels {"foregroundApplication"} else {"accessibilityWindow"},
        "supportedActions":if foreground && AXIsProcessTrusted() {
            if pixels {json!(["click","type","key","scroll","drag"])} else {json!(["press","setValue","click","type","key","scroll","drag"])}
        } else if pixels {json!([])} else {json!(["press","setValue"])} });
    if let Some(stamp) = image_fields["frame"].get("capturedAt") {
        output["capturedAt"] = stamp.clone();
    }
    if let Value::Object(extra) = image_fields {
        output.as_object_mut().unwrap().extend(extra);
    }
    if let Some(v) = visual {
        crate::sharing::validate(binding, window_id, v.generation)?;
    }
    uncommitted_image.0.take();
    Ok((
        Observation {
            id,
            app: bundle.into(),
            pid,
            at: observed_at,
            bounds,
            window_id,
            foreground,
            pixels,
            binding: binding.clone(),
            visual,
        },
        output,
    ))
}

struct PendingImage(Option<std::path::PathBuf>);
impl Drop for PendingImage {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            if let Err(e) = std::fs::remove_file(path) {
                eprintln!("computer_uncommitted_image_cleanup: {e}");
            }
        }
    }
}
// Tool frames and one-shot screenshots are separate from thumbnail reads.
fn write_window_image(
    input: &Value,
    binding: &Value,
    window: u32,
    id: &str,
    generation: u64,
    bounds: Rect,
) -> Result<(std::path::PathBuf, Value), String> {
    let directory = Path::new(
        input["captureDirectory"]
            .as_str()
            .ok_or("Missing archive directory")?,
    );
    std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let path = directory.join(format!("{id}.png"));
    let frame = crate::sharing::request(
        json!({"operation":"frame","windowId":window,"generation":generation,"path":path,"windowWidth":bounds.size.width,"windowHeight":bounds.size.height,"afterDisplayTime":input["afterDisplayTime"]}),
        binding,
    )?;
    Ok((path, frame))
}

pub(super) unsafe fn capture_pixels(
    app: &crate::runtime::MainThread,
    input: &Value,
    binding: &Value,
) -> Result<(String, std::path::PathBuf, f64, f64), String> {
    if !CGPreflightScreenCaptureAccess() {
        return Err("macOS screen recording access is not granted to the executing Computer Use App; inspect computer.control status for its identity".into());
    }
    let directory = Path::new(
        input["captureDirectory"]
            .as_str()
            .ok_or("Missing archive directory")?,
    );
    std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    let id = app.resource_id();
    let path = directory.join(format!("{id}.png"));
    let captured = crate::sharing::request(
        json!({"operation":"capture","windowId":input["windowId"],
        "display":input["display"],"path":path}),
        binding,
    )?;
    let width = captured["width"]
        .as_f64()
        .ok_or("Missing screenshot width")?;
    let height = captured["height"]
        .as_f64()
        .ok_or("Missing screenshot height")?;
    Ok((id, path, width, height))
}
