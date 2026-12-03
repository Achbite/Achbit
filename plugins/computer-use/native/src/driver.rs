//! Physical macOS I/O in the independently signed helper. Kernel admits every call.
use crate::mac_observation::{self, Kind};
use objc2::{class, msg_send, runtime::AnyObject};
use objc2_foundation::{NSPoint, NSRect, NSString};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    ffi::{c_char, c_void},
    path::Path,
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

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

// The mutex serializes physical operations. Only the AppKit thread owns AX refs;
// this is the retained window of that one observation, not a second session.
struct ObservedWindow {
    element: Owned,
    bounds: Rect,
    elements: Vec<Owned>,
}
thread_local! {
    static AX_DIAGNOSTICS: RefCell<Value> = RefCell::new(json!({}));
    static OBSERVED_WINDOW: RefCell<Option<ObservedWindow>> = const { RefCell::new(None) };
}

// Per-request AX evidence lives on the same AppKit thread as the AX calls.
fn ax_failure(stage: &str, code: Option<i32>, message: &str) {
    AX_DIAGNOSTICS.with(|slot| {
        let mut data = slot.borrow_mut();
        data["stage"] = json!(stage);
        data["nativeCode"] = json!(code);
        if !data["errors"].is_array() {
            data["errors"] = json!([]);
        }
        data["errors"]
            .as_array_mut()
            .expect("AX errors")
            .push(json!({"stage":stage,"nativeCode":code,"message":message}));
    });
}

pub fn diagnostics(gui: &crate::runtime::MainThread) -> Value {
    on_main_thread(
        gui,
        || Ok(AX_DIAGNOSTICS.with(|slot| slot.borrow().clone())),
    )
    .unwrap_or_else(|error| json!({"diagnosticsError":error}))
}

unsafe fn exact_window_id(element: Ref) -> Result<u32, String> {
    crate::window_identity::id(element).map_err(|error| {
        ax_failure("AXWindowIdentity", error.code, &error.message);
        error.message
    })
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

fn with_accessibility<T: Send + 'static>(
    app: &crate::runtime::MainThread,
    pid: i32,
    operation: impl FnOnce(Ref) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    // AX calls targeting this process can synchronously enter AppKit. Keep
    // every AX object and callback on the GUI thread; never send raw refs.
    on_main_thread(app, move || unsafe {
        let root = Owned::new(AXUIElementCreateApplication(pid))?;
        let error = AXUIElementSetMessagingTimeout(root.0, 0.3);
        if error != 0 {
            ax_failure(
                "AXMessagingTimeout",
                Some(error),
                "Could not set AX messaging timeout",
            );
            return Err(format!(
                "Could not set AX messaging timeout (AX error {error})"
            ));
        }
        operation(root.0)
    })
}

unsafe fn string(value: *mut NSString) -> String {
    if value.is_null() {
        String::new()
    } else {
        (&*value).to_string()
    }
}
unsafe fn applications() -> *mut AnyObject {
    let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
    msg_send![workspace, runningApplications]
}
unsafe fn target(bundle: &str) -> Result<*mut AnyObject, String> {
    let apps = applications();
    let count: usize = msg_send![apps, count];
    let mut matched = None;
    for index in 0..count {
        let app: *mut AnyObject = msg_send![apps, objectAtIndex:index];
        let id: *mut NSString = msg_send![app, bundleIdentifier];
        if string(id) == bundle {
            if matched.is_some() {
                return Err("Multiple running applications share this bundle ID; select an exact windowId from listWindows".into());
            }
            matched = Some(app);
        }
    }
    if let Some(app) = matched {
        return Ok(app);
    }
    Err(format!(
        "Application is not running: {bundle}. Use listApps to choose a running app."
    ))
}
unsafe fn attribute(element: Ref, key: &str) -> Result<Option<Owned>, String> {
    let name = NSString::from_str(key);
    let mut result = std::ptr::null();
    match AXUIElementCopyAttributeValue(element, (&*name as *const NSString).cast(), &mut result) {
        0 => Owned::new(result).map(Some),
        // kAXErrorAttributeUnsupported / kAXErrorNoValue are legitimate absence.
        -25205 | -25212 => Ok(None),
        error => {
            let message = format!("Could not read {key} (AX error {error})");
            ax_failure(key, Some(error), &message);
            Err(message)
        }
    }
}
unsafe fn text_attribute(element: Ref, key: &str) -> Result<Option<String>, String> {
    attribute(element, key)?
        .map(|value| text_value(value.0))
        .transpose()
}
unsafe fn text_value(value: Ref) -> Result<String, String> {
    if CFGetTypeID(value) != CFStringGetTypeID() {
        return Err("AX text attribute is not a string".into());
    }
    let size = CFStringGetMaximumSizeForEncoding(CFStringGetLength(value), 0x08000100)
        .checked_add(1)
        .filter(|size| *size > 0)
        .ok_or("Invalid AX string length")?;
    let mut bytes = vec![0u8; size as usize];
    if !CFStringGetCString(
        value,
        bytes.as_mut_ptr().cast(),
        bytes.len() as isize,
        0x08000100,
    ) {
        return Err("AX string UTF-8 conversion failed".into());
    }
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8(bytes[..end].to_vec()).map_err(|error| error.to_string())
}
unsafe fn value_attribute(element: Ref, key: &str) -> Result<Option<Value>, String> {
    let Some(value) = attribute(element, key)? else {
        return Ok(None);
    };
    let kind = CFGetTypeID(value.0);
    if kind == CFStringGetTypeID() {
        return text_value(value.0).map(|text| Some(Value::String(text)));
    }
    if kind == CFBooleanGetTypeID() {
        return Ok(Some(Value::Bool(CFBooleanGetValue(value.0))));
    }
    if kind == CFNumberGetTypeID() {
        let mut number = 0.0_f64;
        // kCFNumberFloat64Type; preserve zero-valued controls as actual facts.
        if CFNumberGetValue(value.0, 6, (&mut number as *mut f64).cast()) {
            return serde_json::Number::from_f64(number)
                .map(|number| Some(Value::Number(number)))
                .ok_or_else(|| "AX numeric value is not finite".into());
        }
        return Err("AX numeric conversion failed".into());
    }
    if kind == AXUIElementGetTypeID() {
        // A selected control (for example a tab group) can be an AXValue.
        // Preserve the reference's description without traversing its children
        // or inventing an actionable id outside this observation's handle list.
        let mut item = json!({"type":"AXUIElement"});
        for (key, name) in [
            ("AXRole", "role"),
            ("AXTitle", "title"),
            ("AXDescription", "description"),
        ] {
            if let Some(text) = text_attribute(value.0, key)? {
                item[name] = json!(text);
            }
        }
        return Ok(Some(item));
    }
    let description = Owned::new(CFCopyTypeIDDescription(kind))?;
    Err(format!(
        "{key} has unsupported type {} (CFTypeID {kind})",
        text_value(description.0)?
    ))
}
unsafe fn frontmost(root: Ref) -> Result<bool, String> {
    let value = attribute(root, "AXFrontmost")?
        .ok_or("Could not read the target application's foreground state")?;
    if CFGetTypeID(value.0) != CFBooleanGetTypeID() {
        return Err("Target application's foreground state is not a boolean".into());
    }
    Ok(CFBooleanGetValue(value.0))
}

unsafe fn window_bounds(window: Ref) -> Result<Rect, String> {
    let position = attribute(window, "AXPosition")?.ok_or("Target window has no position")?;
    let size = attribute(window, "AXSize")?.ok_or("Target window has no size")?;
    let mut rect = Rect {
        origin: Point { x: 0.0, y: 0.0 },
        size: Size {
            width: 0.0,
            height: 0.0,
        },
    };
    if CFGetTypeID(position.0) != AXValueGetTypeID()
        || CFGetTypeID(size.0) != AXValueGetTypeID()
        || !AXValueGetValue(position.0, 1, (&mut rect.origin as *mut Point).cast())
        || !AXValueGetValue(size.0, 2, (&mut rect.size as *mut Size).cast())
        || !rect.origin.x.is_finite()
        || !rect.origin.y.is_finite()
        || !rect.size.width.is_finite()
        || !rect.size.height.is_finite()
        || rect.size.width <= 0.0
        || rect.size.height <= 0.0
    {
        return Err("Target window has invalid geometry; observe again".into());
    }
    Ok(rect)
}

unsafe fn set_true(element: Ref, key: &str) -> Result<(), String> {
    let name = NSString::from_str(key);
    let error =
        AXUIElementSetAttributeValue(element, (&*name as *const NSString).cast(), kCFBooleanTrue);
    if error != 0 {
        return Err(format!("Could not set {key} (AX error {error})"));
    }
    Ok(())
}

unsafe fn raise(window: Ref) -> Result<(), String> {
    let name = NSString::from_str("AXRaise");
    let error = AXUIElementPerformAction(window, (&*name as *const NSString).cast());
    if error != 0 {
        return Err(format!(
            "Could not raise the observed window (AX error {error}); observe again"
        ));
    }
    Ok(())
}

unsafe fn activate_window(pid: i32, window: Ref) -> Result<(), String> {
    let application: *mut AnyObject =
        msg_send![class!(NSRunningApplication), runningApplicationWithProcessIdentifier:pid];
    if application.is_null() {
        return Err(format!(
            "The observed application is no longer running (PID {pid})"
        ));
    }
    set_true(window, "AXMain")?;
    // Request application activation through AppKit. Setting AXFrontmost can
    // succeed while the application remains inactive. The caller still checks
    // AXFrontmost and the exact focused window before dispatching any input.
    let requested: bool = msg_send![application, activateWithOptions:0_usize];
    if !requested {
        return Err(format!(
            "macOS did not accept activation of the observed application (PID {pid})"
        ));
    }
    raise(window)
}

impl ObservedWindow {
    unsafe fn validate_geometry(&self) -> Result<(), String> {
        if window_bounds(self.element.0)? != self.bounds {
            return Err("Observed window moved or resized; observe again before acting".into());
        }
        if value_attribute(self.element.0, "AXMinimized")? == Some(json!(true)) {
            return Err("Observed window is minimized; observe again before acting".into());
        }
        Ok(())
    }

    unsafe fn focused(&self, root: Ref) -> Result<bool, String> {
        // AXUIElement is a CFType; CFEqual compares the underlying accessibility
        // objects, unlike pointer or window-title equality.
        Ok(frontmost(root)?
            && attribute(root, "AXFocusedWindow")?
                .is_some_and(|focused| CFEqual(focused.0, self.element.0)))
    }
}

fn with_observed_window<T: Send + 'static>(
    gui: &crate::runtime::MainThread,
    pid: i32,
    operation: impl FnOnce(Ref, &ObservedWindow) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    with_accessibility(gui, pid, move |root| {
        OBSERVED_WINDOW.with(|slot| {
            let window = slot.borrow();
            operation(
                root,
                window
                    .as_ref()
                    .ok_or("Observed window is unavailable; observe again")?,
            )
        })
    })
}

unsafe fn restore_observed_window(
    gui: &crate::runtime::MainThread,
    saved: &Observation,
) -> Result<(), String> {
    let pid = saved.pid;
    with_observed_window(gui, pid, move |root, window| {
        window.validate_geometry()?;
        if !window.focused(root)? {
            // Restore only the retained window. Never choose the application's
            // current window as a substitute after approval changes focus.
            activate_window(pid, window.element.0)?;
        }
        Ok(())
    })?;
    let started = Instant::now();
    loop {
        if with_observed_window(gui, saved.pid, |root, window| {
            window.validate_geometry()?;
            window.focused(root)
        })? {
            return Ok(());
        }
        if started.elapsed() > Duration::from_secs(2) {
            // Read only after the original timeout; this snapshot does not
            // change the focus check or authorize dispatching input.
            let focus_state = with_observed_window(gui, saved.pid, |root, window| {
                let is_frontmost = frontmost(root)?;
                let focused = attribute(root, "AXFocusedWindow")?;
                Ok(json!({
                    "AXFrontmost": is_frontmost,
                    "focusedWindowID": focused.as_ref()
                        .map(|focused| exact_window_id(focused.0)).transpose()?,
                    "observedWindowID": exact_window_id(window.element.0)?,
                    "CFEqual": focused.as_ref()
                        .map(|focused| CFEqual(focused.0, window.element.0)),
                }))
            });
            let focus_state = match focus_state {
                Ok(snapshot) => snapshot,
                Err(error) => json!({"focusStateError": error}),
            };
            return Err(format!(
                "Observed window did not regain focus; observe again before acting; focus state after timeout: {focus_state}"
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
unsafe fn tree_item(element: Ref, depth: usize) -> Result<Value, String> {
    let mut item = json!({"depth":depth});
    for (key, name) in [
        ("AXRole", "role"),
        ("AXTitle", "title"),
        ("AXDescription", "description"),
    ] {
        if let Some(text) = text_attribute(element, key)? {
            if !text.is_empty() {
                item[name] = json!(text);
            }
        }
    }
    let mut position = Point { x: 0.0, y: 0.0 };
    let mut size = Size {
        width: 0.0,
        height: 0.0,
    };
    if let (Some(p), Some(s)) = (
        attribute(element, "AXPosition")?,
        attribute(element, "AXSize")?,
    ) {
        if AXValueGetValue(p.0, 1, (&mut position as *mut Point).cast())
            && AXValueGetValue(s.0, 2, (&mut size as *mut Size).cast())
        {
            item["bounds"] =
                json!({"x":position.x,"y":position.y,"width":size.width,"height":size.height});
        } else {
            return Err("AX position or size conversion failed".into());
        }
    }
    Ok(item)
}

unsafe fn prepare_value_input(element: Ref, role: Option<&str>) -> Result<(), String> {
    let name = NSString::from_str("AXValue");
    let mut settable = false;
    let error =
        AXUIElementIsAttributeSettable(element, (&*name as *const NSString).cast(), &mut settable);
    if error != 0 || !settable {
        return Err(format!(
            "The observed control's AXValue is not writable (AX error {error}); setValue was not dispatched"
        ));
    }
    if matches!(role, Some("AXTextField" | "AXTextArea" | "AXComboBox"))
        && value_attribute(element, "AXFocused")? != Some(json!(true))
    {
        // WebKit edits through its current editor selection. Focus the exact
        // retained control before setting its value; never inject global keys.
        set_true(element, "AXFocused")?;
        let started = Instant::now();
        while value_attribute(element, "AXFocused")? != Some(json!(true)) {
            if started.elapsed() >= Duration::from_secs(2) {
                return Err("The observed text control did not acquire AX focus; setValue was not dispatched".into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    Ok(())
}

fn verify_value_input(
    gui: &crate::runtime::MainThread,
    pid: i32,
    index: usize,
    expected: &str,
) -> Result<Value, String> {
    crate::value_verification::verify(expected, || {
        with_observed_window(gui, pid, move |_, window| unsafe {
            let element = window
                .elements
                .get(index)
                .ok_or("Observed control was released")?;
            value_attribute(element.0, "AXValue")?
                .ok_or_else(|| "Observed control has no AXValue".into())
        })
    })
}

unsafe fn tree(root: Ref) -> (Vec<Value>, Value, Vec<Owned>) {
    // Arrays own their children while on the stack. No fixed element/depth cap.
    let mut stack: Vec<(Owned, isize, usize)> = vec![];
    let mut current = Some((root, 0));
    let started = Instant::now();
    let mut items = vec![];
    let mut handles = vec![];
    let mut errors = vec![];
    while let Some((element, depth)) = current.take() {
        if started.elapsed() > Duration::from_secs(4) {
            errors.push(json!({"phase":"accessibilityTree","message":"Accessibility observation time budget reached; tree is incomplete"}));
            break;
        }
        match tree_item(element, depth) {
            Ok(mut item) => {
                item["elementId"] = json!(format!("element:{}", handles.len()));
                match value_attribute(element, "AXValue") {
                    Ok(Some(value)) => item["value"] = value,
                    Ok(None) => {}
                    Err(message) => errors.push(json!({"depth":depth,
                        "elementId":item["elementId"],"role":item["role"],
                        "attribute":"AXValue","message":message})),
                }
                // Match UIA's sparse flag: only a native false proves disabled. A missing
                // or unreadable optional attribute must not discard this node or its handle.
                let enabled = attribute(element, "AXEnabled").and_then(|flag| match flag {
                    Some(flag) if CFGetTypeID(flag.0) == CFBooleanGetTypeID() => {
                        Ok(Some(CFBooleanGetValue(flag.0)))
                    }
                    Some(_) => Err("AXEnabled is not a boolean".into()),
                    None => Ok(None),
                });
                match enabled {
                    Ok(Some(false)) => item["enabled"] = json!(false),
                    Err(message) => errors
                        .push(json!({"depth":depth,"elementId":item["elementId"],
                        "role":item["role"],"attribute":"AXEnabled","message":message})),
                    _ => {}
                }
                let retained = match Owned::new(CFRetain(element)) {
                    Ok(retained) => retained,
                    Err(message) => {
                        errors.push(json!({"depth":depth,"message":message}));
                        break;
                    }
                };
                handles.push(retained);
                let mut actions = std::ptr::null();
                let error = AXUIElementCopyActionNames(element, &mut actions);
                if error == 0 {
                    match Owned::new(actions) {
                        Ok(actions) if CFGetTypeID(actions.0) == CFArrayGetTypeID() => {
                            let names = (0..CFArrayGetCount(actions.0))
                                .map(|i| text_value(CFArrayGetValueAtIndex(actions.0, i)))
                                .collect::<Result<Vec<_>, _>>();
                            match names {
                                Ok(names) => item["actions"] = json!(names),
                                Err(message) => {
                                    errors.push(json!({"depth":depth,"message":message}))
                                }
                            }
                        }
                        Ok(_) => errors
                            .push(json!({"depth":depth,"message":"AX actions are not an array"})),
                        Err(message) => errors.push(json!({"depth":depth,"message":message})),
                    }
                } else if error != -25206 {
                    errors.push(json!({"depth":depth,"message":format!("Could not read AX actions (AX error {error})")}));
                }
                let name = NSString::from_str("AXValue");
                let mut settable = false;
                let error = AXUIElementIsAttributeSettable(
                    element,
                    (&*name as *const NSString).cast(),
                    &mut settable,
                );
                if error == 0 {
                    item["valueSettable"] = json!(settable);
                } else if error != -25205 {
                    errors.push(json!({"depth":depth,"message":format!("Could not inspect AXValue (AX error {error})")}));
                }
                items.push(item);
            }
            Err(message) => errors.push(json!({"depth":depth,"message":message})),
        }
        match attribute(element, "AXChildren") {
            Ok(Some(children)) if CFGetTypeID(children.0) == CFArrayGetTypeID() => {
                stack.push((children, 0, depth + 1))
            }
            Ok(Some(_)) => {
                errors.push(json!({"depth":depth,"message":"AXChildren is not an array"}))
            }
            Ok(None) => {}
            Err(message) => errors.push(json!({"depth":depth,"message":message})),
        }
        while let Some((children, index, depth)) = stack.last_mut() {
            if *index < CFArrayGetCount(children.0) {
                current = Some((CFArrayGetValueAtIndex(children.0, *index), *depth));
                *index += 1;
                break;
            }
            stack.pop();
        }
    }
    (
        items,
        json!({"complete":errors.is_empty(),"errors":errors}),
        handles,
    )
}
fn point(input: &Value, x: &str, y: &str, observation: &Observation) -> Result<Point, String> {
    let (x, y) = mac_observation::desktop_point(
        input,
        x,
        y,
        observation.bounds.logical(),
        observation.visual.map(|v| (v.width, v.height)),
    )?;
    Ok(Point { x, y })
}

unsafe fn select_window(
    root: Ref,
    window_id: Option<u32>,
    pid: i32,
) -> Result<(Owned, u32, Rect), String> {
    let element = if let Some(id) = window_id {
        let windows = attribute(root, "AXWindows")?.ok_or("Application has no AX windows")?;
        if CFGetTypeID(windows.0) != CFArrayGetTypeID() {
            return Err("AXWindows is not an array".into());
        }
        let mut matches = Vec::new();
        for index in 0..CFArrayGetCount(windows.0) {
            let window = CFArrayGetValueAtIndex(windows.0, index);
            match exact_window_id(window) {
                Ok(found) if found == id => matches.push(Owned::new(CFRetain(window))?),
                Ok(_) => {}
                Err(message) => AX_DIAGNOSTICS.with(|slot| {
                    let mut data = slot.borrow_mut();
                    if !data["candidateErrors"].is_array() {
                        data["candidateErrors"] = json!([]);
                    }
                    let code = data["nativeCode"].clone();
                    data["candidateErrors"]
                        .as_array_mut()
                        .expect("candidate errors")
                        .push(json!({"index":index,"nativeCode":code,"message":message}));
                }),
            }
        }
        if matches.len() != 1 {
            return Err(format!("WindowServer window {id} has {} exact AX matches; observe an available, unambiguous window", matches.len()));
        }
        matches.pop().expect("one window")
    } else {
        attribute(root, "AXFocusedWindow")?.ok_or("Target application has no focused window")?
    };
    let id = exact_window_id(element.0)?;
    AX_DIAGNOSTICS.with(|slot| slot.borrow_mut()["windowId"] = json!(id));
    let (owner, bounds) = window_snapshot(id)?;
    if owner != pid {
        return Err("Window does not belong to the requested app".into());
    }
    // Geometry validates the observation, not the window's identity.
    if window_bounds(element.0)? != bounds {
        return Err("Window geometry changed while binding the observation; observe again".into());
    }
    Ok((element, id, bounds))
}

fn rect_json(bounds: Rect) -> Value {
    json!({"x":bounds.origin.x,"y":bounds.origin.y,"width":bounds.size.width,"height":bounds.size.height})
}

unsafe fn observe(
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
            OBSERVED_WINDOW.with(|slot| slot.borrow_mut().take());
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
        with_accessibility(app, pid, move |root| {
            let (element, window_id, bounds) = select_window(root, window_id, pid)?;
            crate::indicator::observe_target(&owner, window_id, pid, bounds, kind != Kind::Ax);
            if foreground && activate_requested {
                activate_window(pid, element.0)?;
            }
            let window_info = json!({"windowId":window_id,"pid":pid,"title":text_attribute(element.0, "AXTitle")?,"bounds":rect_json(bounds)});
            let (items, mut accessibility, elements) = tree(element.0);
            AX_DIAGNOSTICS.with(|slot| {
                if let Some(errors) = slot.borrow().get("candidateErrors") {
                    accessibility["candidateErrors"] = errors.clone();
                }
            });
            OBSERVED_WINDOW.with(|slot| {
                *slot.borrow_mut() = Some(ObservedWindow {
                    element,
                    bounds,
                    elements,
                })
            });
            Ok((items, accessibility, window_info, window_id, bounds))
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
        with_observed_window(app, pid, move |_, window| window.validate_geometry())?;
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

unsafe fn capture_pixels(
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

unsafe fn dictionary_value(dictionary: Ref, name: &str) -> *mut AnyObject {
    let key = NSString::from_str(name);
    msg_send![dictionary as *mut AnyObject, objectForKey:&*key]
}
unsafe fn window_number(item: Ref, key: &str) -> Option<i64> {
    let number: Ref = dictionary_value(item, key).cast();
    if number.is_null() || CFGetTypeID(number) != CFNumberGetTypeID() {
        return None;
    }
    let mut value = 0_i64;
    CFNumberGetValue(number, 4, (&mut value as *mut i64).cast()).then_some(value)
}

unsafe fn window_owner_and_id(item: Ref) -> Option<(i32, u32)> {
    let pid = i32::try_from(window_number(item, "kCGWindowOwnerPID")?).ok()?;
    let id = u32::try_from(window_number(item, "kCGWindowNumber")?).ok()?;
    (pid > 0 && id != 0).then_some((pid, id))
}

unsafe fn server_window_bounds(item: Ref) -> Result<Rect, String> {
    let mut bounds = Rect {
        origin: Point { x: 0.0, y: 0.0 },
        size: Size {
            width: 0.0,
            height: 0.0,
        },
    };
    let dictionary: Ref = dictionary_value(item, "kCGWindowBounds").cast();
    if dictionary.is_null()
        || CFGetTypeID(dictionary) != CFDictionaryGetTypeID()
        || !CGRectMakeWithDictionaryRepresentation(dictionary, &mut bounds)
    {
        return Err("WindowServer returned invalid geometry".into());
    }
    if !bounds.origin.x.is_finite()
        || !bounds.origin.y.is_finite()
        || !bounds.size.width.is_finite()
        || !bounds.size.height.is_finite()
        || bounds.size.width <= 0.0
        || bounds.size.height <= 0.0
    {
        return Err("Target window has invalid geometry; observe again".into());
    }
    Ok(bounds)
}

pub(crate) unsafe fn window_snapshot(window_id: u32) -> Result<(i32, Rect), String> {
    let list = Owned::new(CGWindowListCopyWindowInfo(8 | 16, window_id))?;
    if CFArrayGetCount(list.0) != 1 {
        return Err("Target window is closed or unavailable; observe again".into());
    }
    let item = CFArrayGetValueAtIndex(list.0, 0);
    let visible: bool = msg_send![dictionary_value(item, "kCGWindowIsOnscreen"), boolValue];
    if !visible {
        return Err("Target window is minimized or off-screen; observe again".into());
    }
    let (owner, id) = window_owner_and_id(item).ok_or("Target window identity is unavailable")?;
    if id != window_id {
        return Err("Target window identity changed; observe again".into());
    }
    Ok((owner, server_window_bounds(item)?))
}

unsafe fn windows() -> Result<Value, String> {
    let list = Owned::new(CGWindowListCopyWindowInfo(1 | 16, 0))?;
    let mut windows = Vec::new();
    let mut omitted = 0_usize;
    for index in 0..CFArrayGetCount(list.0) {
        let item = CFArrayGetValueAtIndex(list.0, index);
        match window_number(item, "kCGWindowLayer") {
            Some(0) => {}
            Some(_) => continue,
            None => {
                omitted += 1;
                continue;
            }
        }
        let (Some((pid, id)), Ok(bounds)) = (window_owner_and_id(item), server_window_bounds(item))
        else {
            omitted += 1;
            continue;
        };
        let mut row = json!({"windowId":id,"pid":pid,"bounds":rect_json(bounds)});
        for (field, native) in [("title", "kCGWindowName"), ("owner", "kCGWindowOwnerName")] {
            let text = dictionary_value(item, native);
            if !text.is_null() && CFGetTypeID(text.cast()) == CFStringGetTypeID() {
                row[field] = json!(string(text.cast()));
            }
        }
        windows.push(row);
    }
    let mut result = json!({"windows":windows});
    if omitted > 0 {
        result["omittedIncompleteEntries"] = json!(omitted);
    }
    Ok(result)
}

// Pixels carry an exact capture/coordinate target, not an AX focus proof.
// WindowServer z-order includes system decorations under the app's PID and
// cannot identify its key window. Verify the foreground app before HID input;
// the caller checks the bound window's owner, geometry and sharing generation.
unsafe fn pixel_app_active(pid: i32, window_id: u32) -> Result<bool, String> {
    let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
    let front: *mut AnyObject = msg_send![workspace, frontmostApplication];
    let front_pid: Option<i32> = if front.is_null() {
        None
    } else {
        Some(msg_send![front, processIdentifier])
    };
    AX_DIAGNOSTICS.with(|slot| {
        slot.borrow_mut()["focus"] = json!({
            "frontmostPid":front_pid,"expectedPid":pid,"captureWindowId":window_id,
            "inputFocus":"foregroundApplication"
        })
    });
    Ok(front_pid == Some(pid))
}

fn activate_pixel_target(
    gui: &crate::runtime::MainThread,
    pid: i32,
    window_id: u32,
    bounds: Rect,
) -> Result<(), String> {
    on_main_thread(gui, move || unsafe {
        if window_snapshot(window_id)? != (pid, bounds) {
            return Err("Target window changed; observe again".into());
        }
        if pixel_app_active(pid, window_id)? {
            return Ok(());
        }
        let app: *mut AnyObject =
            msg_send![class!(NSRunningApplication), runningApplicationWithProcessIdentifier:pid];
        if app.is_null() {
            return Err("Target application is no longer running".into());
        }
        let accepted: bool = msg_send![app, activateWithOptions:2_usize];
        if !accepted {
            return Err("macOS did not accept target application activation".into());
        }
        Ok(())
    })?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if on_main_thread(gui, move || unsafe {
            if window_snapshot(window_id)? != (pid, bounds) {
                return Err("Target window changed; observe again".into());
            }
            pixel_app_active(pid, window_id)
        })? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("Pixel target application PID {pid} did not become active; bring the application forward and observe again"));
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

fn key(value: &str) -> Result<(u16, u64), String> {
    let mut parts: Vec<_> = value.split('+').collect();
    let name = parts.pop().ok_or("Missing key")?.to_ascii_lowercase();
    let mut flags = 0;
    for part in parts {
        flags |= match part.to_ascii_lowercase().as_str() {
            "cmd" | "super" => 1 << 20,
            "shift" => 1 << 17,
            "ctrl" | "control" => 1 << 18,
            "alt" | "option" => 1 << 19,
            _ => return Err(format!("Unsupported modifier: {part}")),
        };
    }
    let code = match name.as_str() {
        "return" | "enter" => 36,
        "tab" => 48,
        "space" => 49,
        "escape" | "esc" => 53,
        "backspace" => 51,
        "delete" => 117,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        "home" => 115,
        "end" => 119,
        "pageup" => 116,
        "pagedown" => 121,
        "a" => 0,
        "s" => 1,
        "d" => 2,
        "f" => 3,
        "h" => 4,
        "g" => 5,
        "z" => 6,
        "x" => 7,
        "c" => 8,
        "v" => 9,
        "b" => 11,
        "q" => 12,
        "w" => 13,
        "e" => 14,
        "r" => 15,
        "y" => 16,
        "t" => 17,
        "1" => 18,
        "2" => 19,
        "3" => 20,
        "4" => 21,
        "6" => 22,
        "5" => 23,
        "=" | "equal" => 24,
        "9" => 25,
        "7" => 26,
        "-" | "minus" => 27,
        "8" => 28,
        "0" => 29,
        "o" => 31,
        "u" => 32,
        "i" => 34,
        "p" => 35,
        "l" => 37,
        "j" => 38,
        "k" => 40,
        "n" => 45,
        "m" => 46,
        _ => return Err(format!("Unsupported key: {name}; use type for text")),
    };
    Ok((code, flags))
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
        return activate_shared_target(gui, binding, input);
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
            return windows();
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
            return on_main_thread(gui, || {
                let apps = applications();
                let count: usize = msg_send![apps, count];
                let mut result = vec![];
                for index in 0..count {
                    let app: *mut AnyObject = msg_send![apps, objectAtIndex:index];
                    let id: *mut NSString = msg_send![app, bundleIdentifier];
                    let name: *mut NSString = msg_send![app, localizedName];
                    let id = string(id);
                    if !id.is_empty() {
                        result.push(json!({"app":id,"name":string(name)}));
                    }
                }
                Ok(json!({"applications":result}))
            });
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
        let target_bundle = bundle.to_string();
        let target_window = if action == "observe" {
            input["windowId"].as_u64().map(|id| id as u32)
        } else {
            observation.as_ref().map(|saved| saved.window_id)
        };
        let input_owner = (action != "observe").then(|| binding.clone());
        let pid: i32 = on_main_thread(gui, move || {
            // Only a new input for an already matched observation replaces its
            // run's old point. Status, capture and automatic reads never refresh it.
            if let Some(owner) = input_owner {
                crate::indicator::hide_binding(&owner);
            }
            AX_DIAGNOSTICS.with(|slot| *slot.borrow_mut() = json!({"targetBundleId":target_bundle,"windowId":target_window,"stage":"target"}));
            let app = if let Some(id) = target_window {
                let (pid, _) = window_snapshot(id)?;
                AX_DIAGNOSTICS.with(|slot| slot.borrow_mut()["targetPid"] = json!(pid));
                let app: *mut AnyObject = msg_send![class!(NSRunningApplication), runningApplicationWithProcessIdentifier:pid];
                if app.is_null() {
                    return Err("Window owner is no longer running".into());
                }
                let id: *mut NSString = msg_send![app, bundleIdentifier];
                if string(id) != target_bundle {
                    return Err("Window does not belong to the requested app bundle".into());
                }
                app
            } else {
                target(&target_bundle)?
            };
            let pid: i32 = msg_send![app, processIdentifier];
            AX_DIAGNOSTICS.with(|slot| slot.borrow_mut()["targetPid"] = json!(pid));
            Ok(pid)
        })?;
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
        let semantic = matches!(action, "press" | "setValue");
        if semantic && saved.pixels {
            return Err("Pixel observation has no semantic elements; use a supported pixel action or observe with observationType=accessibility".into());
        }
        if !semantic && !saved.foreground {
            return Err("This input requires an explicit foreground observation; background mode supports press and setValue only".into());
        }
        saved.validate_visual()?;
        if !semantic {
            // Reject invalid or ambiguous units before focus restoration.
            if matches!(action, "click" | "drag") {
                point(input, "x", "y", &saved)?;
            }
            if action == "drag" {
                point(input, "toX", "toY", &saved)?;
            }
            if saved.pixels {
                activate_pixel_target(gui, saved.pid, saved.window_id, saved.bounds)?;
            } else {
                restore_observed_window(gui, &saved)?;
            }
        }
        let arguments = input.clone();
        let saved_for_input = saved.clone();
        let value_target = if saved.pixels {
            on_main_thread(gui, move || {
                saved_for_input.validate_visual()?;
                if window_snapshot(saved_for_input.window_id)?
                    != (saved_for_input.pid, saved_for_input.bounds)
                    || !pixel_app_active(saved_for_input.pid, saved_for_input.window_id)?
                {
                    return Err(
                        "Pixel target window changed or application lost foreground before input; observe again"
                            .into(),
                    );
                }
                dispatch_input(&arguments, &saved_for_input).map(|()| None)
            })?
        } else {
            with_observed_window(gui, pid, move |root, window| {
                saved_for_input.validate_visual()?;
                window.validate_geometry()?;
                if window_snapshot(saved_for_input.window_id)?
                    != (saved_for_input.pid, saved_for_input.bounds)
                {
                    return Err("Target window changed; observe again before acting".into());
                }
                if semantic {
                    let id = arguments["elementId"].as_str().ok_or("Missing elementId")?;
                    let index = id
                        .strip_prefix("element:")
                        .and_then(|s| s.parse::<usize>().ok())
                        .ok_or("Invalid elementId")?;
                    if id != format!("element:{index}") {
                        return Err("Expected the original elementId from this observation".into());
                    }
                    let element = window
                        .elements
                        .get(index)
                        .ok_or("Unknown elementId; observe again")?;
                    if !CFEqual(element.0, window.element.0) {
                        let owner = attribute(element.0, "AXWindow")?.ok_or(
                            "Observed element no longer identifies its window; no input dispatched",
                        )?;
                        if !CFEqual(owner.0, window.element.0) {
                            return Err("Observed element belongs to a different window; no input dispatched".into());
                        }
                    }
                    if value_attribute(element.0, "AXEnabled")? == Some(json!(false)) {
                        return Err("The observed control is disabled; no input dispatched".into());
                    }
                    let press = arguments["action"] == "computer:press";
                    if press {
                        let mut actions = std::ptr::null();
                        let code = AXUIElementCopyActionNames(element.0, &mut actions);
                        if code != 0 {
                            return Err(format!(
                                "Could not read supported AX actions ({code}); no input dispatched"
                            ));
                        }
                        let actions = Owned::new(actions)?;
                        if CFGetTypeID(actions.0) != CFArrayGetTypeID()
                            || !(0..CFArrayGetCount(actions.0)).any(|i| {
                                text_value(CFArrayGetValueAtIndex(actions.0, i)).as_deref()
                                    == Ok("AXPress")
                            })
                        {
                            return Err("The observed control does not support AXPress; no input dispatched".into());
                        }
                    } else {
                        let role = text_attribute(element.0, "AXRole")?;
                        prepare_value_input(element.0, role.as_deref())?;
                    }
                    // Only optional geometry is best-effort. The element/window,
                    // enabled, action, focus and writability checks above are not.
                    // Focusing an editor can scroll it, so sample after preparation.
                    let marker = window_bounds(element.0).ok().map(|r| Point {
                        x: r.origin.x + r.size.width / 2.0,
                        y: r.origin.y + r.size.height / 2.0,
                    });
                    let error = if press {
                        let action = NSString::from_str("AXPress");
                        AXUIElementPerformAction(element.0, (&*action as *const NSString).cast())
                    } else {
                        let name = NSString::from_str("AXValue");
                        let value =
                            NSString::from_str(arguments["text"].as_str().ok_or("Missing text")?);
                        AXUIElementSetAttributeValue(
                            element.0,
                            (&*name as *const NSString).cast(),
                            (&*value as *const NSString).cast(),
                        )
                    };
                    if error != 0 {
                        ax_failure(
                            if press { "AXPress" } else { "AXSetValue" },
                            Some(error),
                            "AX effect is not confirmed",
                        );
                        return Err(format!("AX operation returned error {error}; effect is not confirmed. Observe before deciding any further action; no HID fallback was attempted."));
                    }
                    crate::indicator::dispatched(
                        saved_for_input.feedback_target(),
                        &saved_for_input.binding,
                        marker,
                    );
                    Ok((!press).then_some(index))
                } else {
                    if !window.focused(root)? {
                        return Err("Observed window lost focus before input; observe again".into());
                    }
                    dispatch_input(&arguments, &saved_for_input).map(|()| None)
                }
            })?
        };
        // A short bounded delay lets the application process dispatched input. A
        // screenshot remains an observation, not a claim that backend work settled.
        let after_dispatch = crate::sharing::display_time();
        std::thread::sleep(Duration::from_millis(200));
        let mut result = json!({"app":bundle,"action":action,"dispatched":true});
        if let Some(index) = value_target {
            crate::value_verification::record(
                &mut result,
                verify_value_input(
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
            OBSERVED_WINDOW.with(|slot| slot.borrow_mut().take());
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

fn activate_shared_target(
    gui: &crate::runtime::MainThread,
    binding: &Value,
    input: &Value,
) -> Result<Value, String> {
    let window = input["windowId"]
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value > 0)
        .ok_or("Invalid preview windowId")?;
    let generation = input["generation"]
        .as_u64()
        .filter(|value| *value > 0)
        .ok_or("Invalid preview generation")?;
    let shared = crate::sharing::request(
        json!({"operation":"validatePreview", "windowId":window, "generation":generation}),
        binding,
    )?;
    let pid = shared["pid"]
        .as_i64()
        .and_then(|value| i32::try_from(value).ok())
        .filter(|value| *value > 0)
        .ok_or("Shared window has no process identity")?;
    let binding = binding.clone();
    with_accessibility(gui, pid, move |root| unsafe {
        crate::sharing::request(
            json!({"operation":"validatePreview","windowId":window,"generation":generation}),
            &binding,
        )?;
        let (element, _, _) = select_window(root, Some(window), pid)?;
        if value_attribute(element.0, "AXMinimized")? == Some(json!(true)) {
            return Err("The shared window is minimized".into());
        }
        activate_window(pid, element.0)?;
        Ok(())
    })?;
    let started = Instant::now();
    loop {
        let focused = with_accessibility(gui, pid, move |root| unsafe {
            let (element, _, _) = select_window(root, Some(window), pid)?;
            Ok(frontmost(root)?
                && attribute(root, "AXFocusedWindow")?
                    .is_some_and(|focused| CFEqual(focused.0, element.0)))
        })?;
        if focused {
            return Ok(json!({"activated":true,"windowId":window,"generation":generation}));
        }
        if started.elapsed() >= Duration::from_secs(2) {
            return Err("The exact shared window did not gain focus".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub(crate) unsafe fn point_on_display(p: Point) -> bool {
    let (mut display, mut count) = (0, 0);
    CGGetDisplaysWithPoint(p, 1, &mut display, &mut count) == 0 && count > 0
}

// A single-window bitmap does not prove the same screen point is unobstructed.
// Ask the system which window would receive mouse-down, not which rectangular
// window bounds overlap. This also handles mouse-through panels and holes in
// windows, and does not depend on the covering window having an AX provider.
unsafe fn verify_pointer_target(p: Point, saved: &Observation) -> Result<(), String> {
    if !point_on_display(p) {
        return Err("Point is not on an active display; no input dispatched".into());
    }
    if !(saved.bounds.origin.x..saved.bounds.origin.x + saved.bounds.size.width).contains(&p.x)
        || !(saved.bounds.origin.y..saved.bounds.origin.y + saved.bounds.size.height).contains(&p.y)
    {
        return Err("Point is not in the visible observed window; no input dispatched".into());
    }
    // CGEvent uses a top-left global origin; NSWindow wants AppKit screen
    // points. Flip about the primary screen, not the target's display or DPI.
    let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
    let primary: *mut AnyObject = msg_send![screens, firstObject];
    if primary.is_null() {
        return Err("Cannot resolve the input display; no input dispatched".into());
    }
    let frame: NSRect = msg_send![primary, frame];
    let appkit = NSPoint::new(p.x, frame.origin.y + frame.size.height - p.y);
    let hit: isize = msg_send![class!(NSWindow), windowNumberAtPoint:appkit, belowWindowWithWindowNumber:0_isize];
    if hit <= 0 {
        return Err("No window receives mouse input at this point; no input dispatched".into());
    }
    if u32::try_from(hit).ok() != Some(saved.window_id) {
        return Err("Screen point is covered by another window; no input dispatched".into());
    }
    if !saved.pixels {
        let root = Owned::new(AXUIElementCreateSystemWide())?;
        let mut hit = std::ptr::null();
        if AXUIElementCopyElementAtPosition(root.0, p.x as f32, p.y as f32, &mut hit) != 0 {
            return Err("Could not verify the AX hit window; no input dispatched".into());
        }
        let hit = Owned::new(hit)?;
        let id = if text_attribute(hit.0, "AXRole")?.as_deref() == Some("AXWindow") {
            exact_window_id(hit.0)?
        } else {
            let w = attribute(hit.0, "AXWindow")?.ok_or("Point has no verifiable AX window")?;
            exact_window_id(w.0)?
        };
        if id != saved.window_id {
            return Err("AX hit belongs to a different window; no input dispatched".into());
        }
    }
    Ok(())
}

unsafe fn dispatch_input(input: &Value, saved: &Observation) -> Result<(), String> {
    let action = input["action"]
        .as_str()
        .ok_or("Missing action")?
        .trim_start_matches("computer:");
    let null = std::ptr::null();
    let mut events = vec![];
    let mut scroll_displacement = false;
    match action {
        "click" => {
            let p = point(input, "x", "y", &saved)?;
            events.push(Owned::new(CGEventCreateMouseEvent(null, 1, p, 0))?);
            events.push(Owned::new(CGEventCreateMouseEvent(null, 2, p, 0))?);
        }
        "drag" => {
            let from = point(input, "x", "y", &saved)?;
            let to = point(input, "toX", "toY", &saved)?;
            events.push(Owned::new(CGEventCreateMouseEvent(null, 1, from, 0))?);
            for step in 1..=12 {
                let amount = step as f64 / 12.0;
                events.push(Owned::new(CGEventCreateMouseEvent(
                    null,
                    6,
                    Point {
                        x: from.x + (to.x - from.x) * amount,
                        y: from.y + (to.y - from.y) * amount,
                    },
                    0,
                ))?);
            }
            events.push(Owned::new(CGEventCreateMouseEvent(null, 2, to, 0))?);
        }
        "key" => {
            let (code, flags) = key(input["key"].as_str().ok_or("Missing key")?)?;
            for down in [true, false] {
                let event = Owned::new(CGEventCreateKeyboardEvent(null, code, down))?;
                CGEventSetFlags(event.0, flags);
                events.push(event);
            }
        }
        "type" => {
            let text = input["text"].as_str().ok_or("Missing text")?;
            if text.len() > 8192 {
                return Err("Text exceeds 8192 bytes".into());
            }
            let text: Vec<_> = text.encode_utf16().collect();
            for down in [true, false] {
                let event = Owned::new(CGEventCreateKeyboardEvent(null, 0, down))?;
                // Text input has no modifiers. Do not inherit the event source's
                // flags after a shortcut and turn Unicode text into commands.
                CGEventSetFlags(event.0, 0);
                CGEventKeyboardSetUnicodeString(event.0, text.len(), text.as_ptr());
                events.push(event);
            }
        }
        "scroll" => {
            let dx = i32::try_from(input["deltaX"].as_i64().ok_or("Missing deltaX")?)
                .map_err(|_| "deltaX too large")?;
            let dy = i32::try_from(input["deltaY"].as_i64().ok_or("Missing deltaY")?)
                .map_err(|_| "deltaY too large")?;
            scroll_displacement = dx != 0 || dy != 0;
            events.push(Owned::new(CGEventCreateScrollWheelEvent(
                null, 0, 2, dy, dx,
            ))?);
        }
        _ => return Err("Unsupported computer action".into()),
    }
    // Validate all sampled positions before the first mouse-down; do not
    // leave a drag half-dispatched as a consequence of a bad destination.
    let mut verified_scroll = None;
    if matches!(action, "click" | "drag") {
        for event in &events {
            verify_pointer_target(CGEventGetLocation(event.0), saved)?;
        }
    } else if action == "scroll" {
        let cursor = Owned::new(CGEventCreate(null))?;
        let p = CGEventGetLocation(cursor.0);
        verify_pointer_target(p, saved)?;
        verified_scroll = scroll_displacement.then_some(p);
    } else if saved.pixels {
        let root = Owned::new(AXUIElementCreateApplication(saved.pid))?;
        let window = attribute(root.0,"AXFocusedWindow")?.ok_or("Pixel target's key window cannot be verified; use a fresh AX observation before keyboard input")?;
        if exact_window_id(window.0)? != saved.window_id {
            return Err("Keyboard focus is in a different window; no input dispatched".into());
        }
    }
    crate::protocol::check_observation_age(saved.at.elapsed())?;
    saved.validate_visual()?;
    if window_snapshot(saved.window_id)? != (saved.pid, saved.bounds) {
        return Err("Target changed during hit verification; no input dispatched".into());
    }
    for event in events {
        let kind = CGEventGetType(event.0);
        let marker = if matches!(kind, 1 | 2 | 6) {
            Some(CGEventGetLocation(event.0))
        } else {
            // A wheel is routed at the real mouse. Never reposition it. If the
            // preflight, event location and cursor at dispatch disagree, omit the dot.
            verified_scroll.filter(|p| {
                CGEventGetLocation(event.0) == *p
                    && Owned::new(CGEventCreate(null))
                        .ok()
                        .is_some_and(|now| CGEventGetLocation(now.0) == *p)
            })
        };
        CGEventPost(0, event.0);
        if marker.is_some() {
            crate::indicator::dispatched(saved.feedback_target(), &saved.binding, marker);
        }
        if action == "drag" && matches!(kind, 1 | 6) {
            // Pace the real input events, not a later replay animation. Target
            // frames and published pointer positions remain readable through
            // the separate presentation channel while this dispatch is active.
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    Ok(())
}
