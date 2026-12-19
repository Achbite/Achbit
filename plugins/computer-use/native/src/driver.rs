//! Physical macOS I/O in the independently signed helper. Kernel admits every call.
use crate::mac_observation::{self, Kind};
use objc2::{class, msg_send, runtime::AnyObject};
use objc2_foundation::NSString;
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    ffi::{c_char, c_void},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

mod accessibility;
mod input;
mod observation;
mod window_catalog;

pub(crate) use input::point_on_display;
use observation::{capture_pixels, observe};
pub(crate) use window_catalog::window_snapshot;

type Ref = *const c_void;
#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Point {
    pub x: f64,
    pub y: f64,
}
#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Size {
    pub width: f64,
    pub height: f64,
}
#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Rect {
    pub origin: Point,
    pub size: Size,
}
#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> Ref;
    fn AXUIElementCreateSystemWide() -> Ref;
    fn AXUIElementCopyElementAtPosition(root: Ref, x: f32, y: f32, result: *mut Ref) -> i32;
    fn CGEventCreate(source: Ref) -> Ref;
    fn CGGetDisplaysWithPoint(
        point: Point,
        max_displays: u32,
        displays: *mut u32,
        count: *mut u32,
    ) -> i32;
    fn AXUIElementGetTypeID() -> usize;
    fn AXUIElementCopyAttributeValue(element: Ref, name: Ref, result: *mut Ref) -> i32;
    fn AXUIElementSetAttributeValue(element: Ref, name: Ref, value: Ref) -> i32;
    fn AXUIElementPerformAction(element: Ref, action: Ref) -> i32;
    fn AXUIElementCopyActionNames(element: Ref, result: *mut Ref) -> i32;
    fn AXUIElementIsAttributeSettable(element: Ref, name: Ref, result: *mut bool) -> i32;
    fn CGRectMakeWithDictionaryRepresentation(dictionary: Ref, rect: *mut Rect) -> bool;
    fn AXUIElementSetMessagingTimeout(element: Ref, timeout: f32) -> i32;
    fn AXValueGetTypeID() -> usize;
    fn AXValueGetValue(value: Ref, kind: u32, result: *mut c_void) -> bool;
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGWindowListCopyWindowInfo(options: u32, relative_to: u32) -> Ref;
    fn CGEventCreateMouseEvent(source: Ref, kind: u32, position: Point, button: u32) -> Ref;
    fn CGEventCreateKeyboardEvent(source: Ref, key: u16, down: bool) -> Ref;
    fn CGEventKeyboardSetUnicodeString(event: Ref, length: usize, text: *const u16);
    fn CGEventSetFlags(event: Ref, flags: u64);
    fn CGEventCreateScrollWheelEvent(source: Ref, units: u32, count: u32, ...) -> Ref;
    fn CGEventPost(tap: u32, event: Ref);
    fn CGEventGetLocation(event: Ref) -> Point;
    fn CGEventGetType(event: Ref) -> u32;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(value: Ref);
    fn CFRetain(value: Ref) -> Ref;
    fn CFEqual(left: Ref, right: Ref) -> bool;
    fn CFGetTypeID(value: Ref) -> usize;
    fn CFCopyTypeIDDescription(kind: usize) -> Ref;
    fn CFStringGetTypeID() -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(value: Ref) -> bool;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(value: Ref, kind: isize, result: *mut c_void) -> bool;
    static kCFBooleanTrue: Ref;
    fn CFStringGetCString(value: Ref, buffer: *mut c_char, size: isize, encoding: u32) -> bool;
    fn CFStringGetLength(value: Ref) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFArrayGetTypeID() -> usize;
    fn CFArrayGetCount(value: Ref) -> isize;
    fn CFArrayGetValueAtIndex(value: Ref, index: isize) -> Ref;
}
struct Owned(Ref);
impl Owned {
    fn new(value: Ref) -> Result<Self, String> {
        if value.is_null() {
            Err("macOS returned an empty native object".into())
        } else {
            Ok(Self(value))
        }
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

#[derive(Clone)]
struct Observation {
    id: String,
    app: String,
    pid: i32,
    at: Instant,
    bounds: Rect,
    window_id: u32,
    foreground: bool,
    pixels: bool,
    binding: Value,
    visual: Option<VisualObservation>,
}
#[derive(Clone, Copy)]
struct VisualObservation {
    width: f64,
    height: f64,
    generation: u64,
    selected_by_user: bool,
}
impl Observation {
    fn feedback_target(&self) -> crate::indicator::Target {
        crate::indicator::Target {
            window: self.window_id,
            pid: self.pid,
            bounds: self.bounds,
            generation: self.visual.map(|v| v.generation),
        }
    }

    fn validate_visual(&self) -> Result<(), String> {
        if let Some(visual) = self.visual {
            crate::sharing::validate(&self.binding, self.window_id, visual.generation)?;
        }
        Ok(())
    }
}
impl Rect {
    pub(crate) fn normalized(self, point: Point) -> Option<Point> {
        mac_observation::normalized_point(self.logical(), point.x, point.y)
            .map(|(x, y)| Point { x, y })
    }

    fn logical(self) -> crate::protocol::Bounds {
        crate::protocol::Bounds {
            x: self.origin.x,
            y: self.origin.y,
            width: self.size.width,
            height: self.size.height,
        }
    }
}
static OBSERVATION: Mutex<Option<Observation>> = Mutex::new(None);
// Presentation-only copy, like the visual thumbnail cache. No AX handles, images
// or sharing generation; the independent preview socket cannot acquire a target.
static AX_ACTIVITY: Mutex<Option<(Value, Instant, Value)>> = Mutex::new(None);
pub fn preview(binding: &Value, input: &Value) -> Result<Value, String> {
    if let Some((owner, at, metadata)) = AX_ACTIVITY
        .lock()
        .map_err(|_| "Desktop activity unavailable")?
        .as_ref()
    {
        if owner == binding && crate::protocol::check_observation_age(at.elapsed()).is_ok() {
            return Ok(if input["afterSequences"].is_object() {
                json!({"windows":[metadata]})
            } else {
                metadata.clone()
            });
        }
    }
    crate::sharing::preview(binding, input)
}

thread_local! {
    static AX_DIAGNOSTICS: RefCell<Value> = RefCell::new(json!({}));
}

pub fn diagnostics(gui: &crate::runtime::MainThread) -> Value {
    on_main_thread(
        gui,
        || Ok(AX_DIAGNOSTICS.with(|slot| slot.borrow().clone())),
    )
    .unwrap_or_else(|error| json!({"diagnosticsError":error}))
}

fn on_main_thread<T: Send + 'static>(
    app: &crate::runtime::MainThread,
    operation: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let result = objc2::rc::autoreleasepool(|_| operation());
        let _ = tx.send(result);
    })
    .map_err(|error| error.to_string())?;
    rx.recv().map_err(|error| error.to_string())?
}

unsafe fn string(value: *mut NSString) -> String {
    if value.is_null() {
        String::new()
    } else {
        (&*value).to_string()
    }
}
fn rect_json(bounds: Rect) -> Value {
    json!({"x":bounds.origin.x,"y":bounds.origin.y,"width":bounds.size.width,"height":bounds.size.height})
}

pub fn owns_observation(binding: &Value) -> Option<bool> {
    OBSERVATION
        .lock()
        .ok()
        .map(|slot| slot.as_ref().is_some_and(|s| &s.binding == binding))
}

pub fn status() -> Result<Value, String> {
    objc2::rc::autoreleasepool(|_| unsafe {
        let bundle: *mut AnyObject = msg_send![class!(NSBundle), mainBundle];
        let identifier: *mut NSString = msg_send![bundle, bundleIdentifier];
        let path: *mut NSString = msg_send![bundle, bundlePath];
        let mut executor = json!({"pid":std::process::id(),"bundleId":string(identifier),"bundlePath":string(path)});
        match std::env::current_exe() {
            Ok(path) => executor["executable"] = json!(path),
            Err(error) => executor["executableError"] = json!(error.to_string()),
        }
        Ok(json!({
            "executor":executor,
            "permissions":{"accessibility":AXIsProcessTrusted(),"screenCapture":CGPreflightScreenCaptureAccess()},
            "capabilities":{"capture":true,"accessibility":true,"input":true,
                "exactWindowIdentity":crate::window_identity::available(),"nativeWindowSharing":true,
                "observationTypes":["accessibility","pixels"],"observationContract":"ax-default","accessibilityRequiresScreenCapture":false,"pixelObservationRequiresAccessibility":false,
                "permissionsAreExecutorOnly":true}
        }))
    })
}

pub fn execute(
    gui: &crate::runtime::MainThread,
    binding: &Value,
    input: &Value,
) -> Result<Value, String> {
    // Do not attach an earlier request's ScreenCaptureKit evidence to this one.
    crate::sharing::take_failure();
    // GUI presentation requests are private Host commands, not model tools.
    // They neither consume an observation nor create an image artifact.
    if input["action"] == "computer:preview" {
        return crate::sharing::request(
            json!({"operation":"preview", "afterSequence":input["afterSequence"]}),
            binding,
        );
    }
    if input["action"] == "computer:activateTarget" {
        return accessibility::activate_shared_target(gui, binding, input);
    }
    // One physical desktop observation at a time, across all bound sessions.
    let mut observation = OBSERVATION
        .lock()
        .map_err(|_| "Computer state unavailable")?;
    on_main_thread(gui, || {
        AX_DIAGNOSTICS.with(|slot| *slot.borrow_mut() = json!({}));
        Ok(())
    })?;
    let result = objc2::rc::autoreleasepool(|_| unsafe {
        let action = input["action"]
            .as_str()
            .ok_or("Missing action")?
            .trim_start_matches("computer:");
        if action == "status" {
            let mut output = status()?;
            output["sharing"] = crate::sharing::status(binding)?;
            return Ok(output);
        }
        if action == "releaseRun" {
            if observation
                .as_ref()
                .is_some_and(|saved| saved.binding == *binding)
            {
                *observation = None;
            }
            let owner = binding.clone();
            on_main_thread(gui, move || {
                crate::indicator::hide_binding(&owner);
                Ok(())
            })?;
            return crate::sharing::release(binding, input["forImageReplacement"] == true);
        }
        if action == "listWindows" {
            return window_catalog::list_windows();
        }
        if action == "capture" {
            let (id, path, width, height) = capture_pixels(gui, input, binding)?;
            return Ok(
                json!({"captureId":id,"contentRef":path,"contentType":"image/png","width":width,"height":height,
                "target":if input["windowId"].is_number(){json!({"windowId":input["windowId"]})}else{json!({"display":"primary"})},
                "capturedAt":SystemTime::now().duration_since(UNIX_EPOCH).map_err(|error|error.to_string())?.as_millis().to_string()}),
            );
        }
        if action == "listApps" {
            return window_catalog::list_apps(gui);
        }
        let bundle = input["app"].as_str().ok_or("Missing app")?;
        if action != "observe" {
            let id = input["observationId"]
                .as_str()
                .ok_or("Missing observationId")?;
            if !gui.owns_observation(id) {
                return Err("Observation belongs to a different Computer Use executor; observe the exact window again. No input dispatched.".into());
            }
            let saved = observation
                .as_ref()
                .ok_or("No active observation; observe the exact window again before acting")?;
            if saved.id != id || saved.app != bundle || saved.binding != *binding {
                return Err("Observation ID, app or run no longer matches; observe the exact window again. No input dispatched.".into());
            }
            crate::protocol::check_observation_age(saved.at.elapsed())?;
        }
        if action == "observe" && input["observationContract"] != "ax-default" {
            return Err("The Host has not negotiated the macOS AX-only observation contract; update both components. No observation performed.".into());
        }
        let requested = (action == "observe")
            .then(|| Kind::parse(input))
            .transpose()?;
        let kind = requested.unwrap_or_else(|| match observation.as_ref() {
            Some(o) if o.pixels => Kind::Pixels,
            Some(o) if o.visual.is_some() => Kind::AxWithImage,
            _ => Kind::Ax,
        });
        let existing_share = if requested.is_some() {
            Some(crate::sharing::status(binding)?)
        } else {
            None
        };
        let using_picker_filter = match &existing_share {
            Some(s) => {
                kind != Kind::Ax
                    && s["state"] == "active"
                    && s["selectedByUser"] == true
                    && input["windowId"].is_u64()
                    && s["windowId"] == input["windowId"]
            }
            None => observation
                .as_ref()
                .and_then(|o| o.visual)
                .is_some_and(|v| v.selected_by_user),
        };
        mac_observation::check_access(
            kind,
            action != "observe",
            using_picker_filter,
            || AXIsProcessTrusted(),
            || CGPreflightScreenCaptureAccess(),
        )?;

        let target_window = if action == "observe" {
            input["windowId"].as_u64().map(|id| id as u32)
        } else {
            observation.as_ref().map(|saved| saved.window_id)
        };
        let input_owner = (action != "observe").then(|| binding.clone());
        let pid =
            window_catalog::resolve_target(gui, bundle.to_string(), target_window, input_owner)?;
        if action == "observe" {
            if let Ok(mut activity) = AX_ACTIVITY.lock() {
                *activity = None;
            }
            let sharing = existing_share.expect("observe reads its own sharing status");
            if !matches!(sharing["state"].as_str(), Some("inactive" | "active")) {
                return Err(format!("Window sharing is unavailable: {sharing}"));
            }
            *observation = None;
            let (fresh, output) = observe(gui, input, bundle, pid, binding, true)?;
            *observation = Some(fresh);
            return Ok(output);
        }
        let saved = observation
            .take()
            .ok_or("Observe the application before acting")?;
        if saved.pid != pid {
            return Err("Observed window owner changed; observe the exact window again. No input dispatched.".into());
        }
        crate::protocol::check_observation_age(saved.at.elapsed())?;
        let value_target = input::dispatch(gui, action, input, &saved)?;
        // A short bounded delay lets the application process dispatched input. A
        // screenshot remains an observation, not a claim that backend work settled.
        let after_dispatch = crate::sharing::display_time();
        std::thread::sleep(Duration::from_millis(200));
        let mut result = json!({"app":bundle,"action":action,"dispatched":true});
        if let Some(index) = value_target {
            crate::value_verification::record(
                &mut result,
                accessibility::verify_value_input(
                    gui,
                    pid,
                    index,
                    input["text"].as_str().ok_or("Missing text")?,
                ),
            );
        }
        let mut next = input.clone();
        next["windowId"] = json!(saved.window_id);
        next["includeScreenshot"] = json!(saved.visual.is_some());
        if let Some(visual) = saved.visual {
            next["expectedGeneration"] = json!(visual.generation);
            next["afterDisplayTime"] = json!(after_dispatch);
        }
        next["observationType"] = json!(if saved.pixels {
            "pixels"
        } else {
            "accessibility"
        });
        next["mode"] = json!(if saved.foreground {
            "foreground"
        } else {
            "background"
        });
        // Keep the observation's input mode, but do not activate the application
        // just to read the result. A later HID action restores and verifies the
        // retained window before dispatch; AX actions do not need that focus.
        match observe(gui, &next, bundle, pid, binding, false) {
            Ok((fresh, mut output)) => {
                *observation = Some(fresh);
                output
                    .as_object_mut()
                    .ok_or("Invalid observation output")?
                    .extend(result.as_object().ok_or("Invalid action output")?.clone());
                Ok(output)
            }
            Err(message) => {
                result["observationError"] = json!({"message":message});
                if let Some(details) = crate::sharing::take_failure() {
                    result["observationError"]["screenCaptureKit"] = details;
                }
                Ok(result)
            }
        }
    });
    // Update only from an accepted observation. A failed action that consumed
    // the observation clears the card; unrelated status/release preserves it.
    if let Ok(mut activity) = AX_ACTIVITY.lock() {
        if let (Some(saved), Ok(output)) = (observation.as_ref(), &result) {
            if saved.visual.is_none() && output["observationId"] == saved.id {
                *activity = Some((
                    saved.binding.clone(),
                    saved.at,
                    json!({"state":"accessibility","target":{
                    "windowId":saved.window_id,"observationId":saved.id,"pid":saved.pid,"app":saved.app,"title":output["window"]["title"],"width":saved.bounds.size.width,"height":saved.bounds.size.height}}),
                ));
            }
        }
        if !observation.as_ref().is_some_and(|o| {
            o.visual.is_none()
                && activity
                    .as_ref()
                    .is_some_and(|(_, _, v)| v["target"]["observationId"] == o.id)
        }) {
            *activity = None;
        }
    }
    if observation.is_none() {
        let cleanup = on_main_thread(gui, || {
            accessibility::release_window();
            Ok(())
        });
        if let Err(error) = cleanup {
            return match result {
                Ok(mut output) if output["dispatched"] == true => {
                    // Preserve an already-dispatched input and its original
                    // observation error when releasing the native target fails.
                    let original = output["observationError"]["message"]
                        .as_str()
                        .ok_or_else(|| format!("Could not release observed window: {error}"))?;
                    output["observationError"] = json!({"message":format!(
                        "{original}; could not release observed window: {error}"
                    )});
                    Ok(output)
                }
                Ok(_) => Err(format!("Could not release observed window: {error}")),
                Err(original) => Err(format!(
                    "{original}; could not release observed window: {error}"
                )),
            };
        }
    }
    result
}
