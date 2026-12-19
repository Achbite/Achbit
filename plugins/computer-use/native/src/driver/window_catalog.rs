//! WindowServer identity, application lookup and foreground checks for pixel input.
use super::{
    on_main_thread, rect_json, string, CFArrayGetCount, CFArrayGetValueAtIndex,
    CFDictionaryGetTypeID, CFGetTypeID, CFNumberGetTypeID, CFNumberGetValue, CFStringGetTypeID,
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, Owned, Point, Rect, Ref,
    Size, AX_DIAGNOSTICS,
};
use objc2::{class, msg_send, runtime::AnyObject};
use objc2_foundation::NSString;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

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

pub(super) unsafe fn list_apps(gui: &crate::runtime::MainThread) -> Result<Value, String> {
    on_main_thread(gui, || {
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
    })
}

pub(super) unsafe fn resolve_target(
    gui: &crate::runtime::MainThread,
    target_bundle: String,
    target_window: Option<u32>,
    input_owner: Option<Value>,
) -> Result<i32, String> {
    on_main_thread(gui, move || {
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

pub(super) unsafe fn list_windows() -> Result<Value, String> {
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
pub(super) unsafe fn pixel_app_active(pid: i32, window_id: u32) -> Result<bool, String> {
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

pub(super) fn activate_pixel_target(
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
