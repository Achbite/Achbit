//! AppKit-thread AX handles. Traverse, retain and act on the exact observed window.
use super::{
    kCFBooleanTrue, on_main_thread, rect_json, window_snapshot, AXUIElementCopyActionNames,
    AXUIElementCopyAttributeValue, AXUIElementCreateApplication, AXUIElementGetTypeID,
    AXUIElementIsAttributeSettable, AXUIElementPerformAction, AXUIElementSetAttributeValue,
    AXUIElementSetMessagingTimeout, AXValueGetTypeID, AXValueGetValue, CFArrayGetCount,
    CFArrayGetTypeID, CFArrayGetValueAtIndex, CFBooleanGetTypeID, CFBooleanGetValue,
    CFCopyTypeIDDescription, CFEqual, CFGetTypeID, CFNumberGetTypeID, CFNumberGetValue, CFRetain,
    CFStringGetCString, CFStringGetLength, CFStringGetMaximumSizeForEncoding, CFStringGetTypeID,
    Observation, Owned, Point, Rect, Ref, Size, AX_DIAGNOSTICS,
};
use crate::mac_observation::Kind;
use objc2::{class, msg_send, runtime::AnyObject};
use objc2_foundation::NSString;
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

// The mutex serializes physical operations. Only the AppKit thread owns AX refs;
// this is the retained window of that one observation, not a second session.
pub(super) struct ObservedWindow {
    element: Owned,
    bounds: Rect,
    elements: Vec<Owned>,
}
thread_local! {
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

pub(super) unsafe fn exact_window_id(element: Ref) -> Result<u32, String> {
    crate::window_identity::id(element).map_err(|error| {
        ax_failure("AXWindowIdentity", error.code, &error.message);
        error.message
    })
}

pub(super) fn with_accessibility<T: Send + 'static>(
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

pub(super) unsafe fn attribute(element: Ref, key: &str) -> Result<Option<Owned>, String> {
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
pub(super) unsafe fn text_attribute(element: Ref, key: &str) -> Result<Option<String>, String> {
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
    pub(super) unsafe fn validate_geometry(&self) -> Result<(), String> {
        if window_bounds(self.element.0)? != self.bounds {
            return Err("Observed window moved or resized; observe again before acting".into());
        }
        if value_attribute(self.element.0, "AXMinimized")? == Some(json!(true)) {
            return Err("Observed window is minimized; observe again before acting".into());
        }
        Ok(())
    }

    pub(super) unsafe fn focused(&self, root: Ref) -> Result<bool, String> {
        // AXUIElement is a CFType; CFEqual compares the underlying accessibility
        // objects, unlike pointer or window-title equality.
        Ok(frontmost(root)?
            && attribute(root, "AXFocusedWindow")?
                .is_some_and(|focused| CFEqual(focused.0, self.element.0)))
    }
}

pub(super) fn with_observed_window<T: Send + 'static>(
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

pub(super) unsafe fn restore_observed_window(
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

pub(super) fn release_window() {
    OBSERVED_WINDOW.with(|slot| slot.borrow_mut().take());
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

pub(super) unsafe fn observe_window(
    root: Ref,
    window_id: Option<u32>,
    pid: i32,
    owner: &Value,
    kind: Kind,
    activate: bool,
) -> Result<(Vec<Value>, Value, Value, u32, Rect), String> {
    let (element, window_id, bounds) = select_window(root, window_id, pid)?;
    crate::indicator::observe_target(owner, window_id, pid, bounds, kind != Kind::Ax);
    if activate {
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

pub(super) fn verify_value_input(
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

pub(super) unsafe fn dispatch_semantic(
    window: &ObservedWindow,
    arguments: &Value,
    saved: &Observation,
) -> Result<Option<usize>, String> {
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
        let owner = attribute(element.0, "AXWindow")?
            .ok_or("Observed element no longer identifies its window; no input dispatched")?;
        if !CFEqual(owner.0, window.element.0) {
            return Err(
                "Observed element belongs to a different window; no input dispatched".into(),
            );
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
                text_value(CFArrayGetValueAtIndex(actions.0, i)).as_deref() == Ok("AXPress")
            })
        {
            return Err(
                "The observed control does not support AXPress; no input dispatched".into(),
            );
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
        let value = NSString::from_str(arguments["text"].as_str().ok_or("Missing text")?);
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
    crate::indicator::dispatched(saved.feedback_target(), &saved.binding, marker);
    Ok((!press).then_some(index))
}

pub(super) fn activate_shared_target(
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
