//! Apple public ScreenCaptureKit bridge. Physical sharing is bound to a run;
//! it is neither a second Session nor controlled by model visibility commands.
use crate::driver::{Point, Size};
use crate::indicator::Target;
use objc2_foundation::NSString;
use serde_json::{json, Value};
use std::ffi::{c_char, CStr, CString};

extern "C" {
    fn ac_sharing_request(request: *const c_char) -> *mut c_char;
    fn ac_sharing_free(response: *mut c_char);
    fn ac_sharing_preview(request: *const c_char) -> *mut c_char;
    fn ac_sharing_pointer_feedback(
        session: *const NSString,
        run: *const NSString,
        window: u32,
        pid: i32,
        generation: u64,
        size: Size,
        x: f64,
        y: f64,
        until_ns: u64,
    ) -> bool;
    fn mach_absolute_time() -> u64;
}

pub fn display_time() -> u64 {
    unsafe { mach_absolute_time() }
}

/// Local presentation metadata only, never an independent capture source.
pub(crate) fn pointer_feedback(
    binding: &Value,
    target: Target,
    generation: u64,
    normalized: Option<Point>,
    until_ns: u64,
) -> bool {
    let (Some(session), Some(run)) = (binding["sessionId"].as_str(), binding["runId"].as_str())
    else {
        return false;
    };
    let (session, run) = (NSString::from_str(session), NSString::from_str(run));
    let point = normalized.unwrap_or(Point { x: 0.0, y: 0.0 });
    unsafe {
        ac_sharing_pointer_feedback(
            &*session,
            &*run,
            target.window,
            target.pid,
            generation,
            target.bounds.size,
            point.x,
            point.y,
            until_ns,
        )
    }
}

pub fn request(mut input: Value, binding: &Value) -> Result<Value, String> {
    input["binding"] = binding.clone();
    let encoded = CString::new(input.to_string()).map_err(|e| e.to_string())?;
    let response = unsafe { ac_sharing_request(encoded.as_ptr()) };
    decode(response)
}

/// Immutable presentation cache only; never dispatches to the AppKit queue.
pub fn preview(binding: &Value, input: &Value) -> Result<Value, String> {
    let encoded =
        CString::new(json!({"binding":binding,"afterSequence":input["afterSequence"],"afterSequences":input["afterSequences"]}).to_string())
            .map_err(|error| error.to_string())?;
    decode(unsafe { ac_sharing_preview(encoded.as_ptr()) })
}

// The serialized execute thread owns this request's native diagnostic. The
// independent preview thread cannot replace it, even when both read status.
thread_local! { static FAILURE: std::cell::RefCell<Option<Value>> = const { std::cell::RefCell::new(None) }; }
pub fn take_failure() -> Option<Value> {
    FAILURE.with(|slot| slot.take())
}

fn decode(response: *mut c_char) -> Result<Value, String> {
    if response.is_null() {
        return Err("ScreenCaptureKit response unavailable".into());
    }
    let decoded = unsafe { serde_json::from_slice::<Value>(CStr::from_ptr(response).to_bytes()) };
    unsafe { ac_sharing_free(response) };
    let mut response = decoded.map_err(|e| format!("ScreenCaptureKit response invalid: {e}"))?;
    if response["ok"] != true {
        if let Some(details) = response.get("diagnostics") {
            FAILURE.with(|slot| {
                slot.replace(Some(details.clone()));
            });
        }
        return Err(format!(
            "ScreenCaptureKit: {}",
            response["error"]
                .as_str()
                .unwrap_or("missing error message")
        ));
    }
    Ok(response["data"].take())
}

pub fn status(binding: &Value) -> Result<Value, String> {
    request(json!({"operation":"status"}), binding)
}

pub fn validate(binding: &Value, window: u32, generation: u64) -> Result<(), String> {
    request(
        json!({"operation":"validate","windowId":window,"generation":generation}),
        binding,
    )?;
    Ok(())
}

pub fn release(binding: &Value, for_image_replacement: bool) -> Result<Value, String> {
    request(
        json!({"operation":"release","forImageReplacement":for_image_replacement}),
        binding,
    )
}

#[no_mangle]
extern "C" fn ac_computer_feedback_clear(window: u32, generation: u64) {
    // The Objective-C bridge calls this only on the AppKit main thread.
    crate::indicator::hide_window(window, generation);
}
