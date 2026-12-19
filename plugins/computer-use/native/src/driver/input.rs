//! Validate the retained target before dispatching accessibility or physical input.
use super::{
    accessibility::{self, attribute, exact_window_id, text_attribute},
    on_main_thread,
    window_catalog::{activate_pixel_target, pixel_app_active},
    window_snapshot, AXUIElementCopyElementAtPosition, AXUIElementCreateApplication,
    AXUIElementCreateSystemWide, CGEventCreate, CGEventCreateKeyboardEvent,
    CGEventCreateMouseEvent, CGEventCreateScrollWheelEvent, CGEventGetLocation, CGEventGetType,
    CGEventKeyboardSetUnicodeString, CGEventPost, CGEventSetFlags, CGGetDisplaysWithPoint,
    Observation, Owned, Point,
};
use crate::mac_observation;
use objc2::{class, msg_send, runtime::AnyObject};
use objc2_foundation::{NSPoint, NSRect};
use serde_json::Value;
use std::time::Duration;

/// A successful setValue returns the retained element index for read-back.
/// Other dispatched actions have no text value to verify.
pub(super) unsafe fn dispatch(
    gui: &crate::runtime::MainThread,
    action: &str,
    input: &Value,
    saved: &Observation,
) -> Result<Option<usize>, String> {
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
            point(input, "x", "y", saved)?;
        }
        if action == "drag" {
            point(input, "toX", "toY", saved)?;
        }
        if saved.pixels {
            activate_pixel_target(gui, saved.pid, saved.window_id, saved.bounds)?;
        } else {
            accessibility::restore_observed_window(gui, saved)?;
        }
    }
    let arguments = input.clone();
    let saved_for_input = saved.clone();
    if saved.pixels {
        on_main_thread(gui, move || {
            saved_for_input.validate_visual()?;
            if window_snapshot(saved_for_input.window_id)?
                != (saved_for_input.pid, saved_for_input.bounds)
                || !pixel_app_active(saved_for_input.pid, saved_for_input.window_id)?
            {
                return Err("Pixel target window changed or application lost foreground before input; observe again".into());
            }
            dispatch_input(&arguments, &saved_for_input).map(|()| None)
        })
    } else {
        accessibility::with_observed_window(gui, saved.pid, move |root, window| {
            saved_for_input.validate_visual()?;
            window.validate_geometry()?;
            if window_snapshot(saved_for_input.window_id)?
                != (saved_for_input.pid, saved_for_input.bounds)
            {
                return Err("Target window changed; observe again before acting".into());
            }
            if semantic {
                accessibility::dispatch_semantic(window, &arguments, &saved_for_input)
            } else {
                if !window.focused(root)? {
                    return Err("Observed window lost focus before input; observe again".into());
                }
                dispatch_input(&arguments, &saved_for_input).map(|()| None)
            }
        })
    }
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
