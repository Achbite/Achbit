//! Transient, nonactivating feedback. The OS owns the persistent sharing indicator.
use crate::driver::{point_on_display, window_snapshot, Point, Rect};
use crate::{protocol::POINTER_FEEDBACK_MS, sharing};
use objc2::{rc::Retained, runtime::AnyObject};
use serde_json::Value;
use std::cell::RefCell;

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Target {
    pub window: u32,
    pub pid: i32,
    pub bounds: Rect,
    pub generation: Option<u64>, // None = local AX feedback only.
}

struct Feedback {
    target: Target,
    binding: Value,
    panel: Option<Retained<AnyObject>>,
    until_ns: u64,
    point: Point,
}
// Main queue only, oldest to newest. At most one short-lived position per run.
thread_local! { static ACTIVE: RefCell<Vec<Feedback>> = const { RefCell::new(Vec::new()) }; }

extern "C" {
    fn ac_pointer_now_ns() -> u64;
    fn ac_computer_create_dot() -> *mut AnyObject;
    fn ac_computer_order_dot(panel: *const AnyObject, above: u32);
    fn ac_computer_place_dot(
        panel: *const AnyObject,
        bounds: Rect,
        point: Point,
        until: u64,
    ) -> bool;
}

impl Feedback {
    fn order_out(&self) {
        if let Some(panel) = &self.panel {
            unsafe { ac_computer_order_dot(&**panel, 0) };
        }
    }
    fn dismiss(&self) {
        self.order_out();
        if let Some(generation) = self.target.generation {
            sharing::pointer_feedback(&self.binding, self.target, generation, None, 0);
        }
    }
}

fn remove_if(test: impl Fn(&Feedback) -> bool) {
    ACTIVE.with(|slot| {
        slot.borrow_mut().retain(|feedback| {
            if !test(feedback) {
                return true;
            }
            feedback.dismiss();
            false
        })
    });
}

pub fn hide_binding(binding: &Value) {
    remove_if(|f| &f.binding == binding);
}

/// ScreenCaptureKit invalidated this exact generation. A second run may still
/// own feedback on the very same WindowServer window, under another generation.
pub fn hide_window(window: u32, generation: u64) {
    remove_if(|f| f.target.window == window && f.target.generation == Some(generation));
}

/// A read may invalidate old ownership, but cannot mint or renew feedback.
pub(crate) fn observe_target(binding: &Value, window: u32, pid: i32, bounds: Rect, visual: bool) {
    remove_if(|f| {
        &f.binding == binding
            && (f.target.window != window
                || f.target.pid != pid
                || f.target.bounds != bounds
                || f.target.generation.is_some() != visual)
    });
}

/// Called only after an AX success or a real CGEventPost. Failure to decorate
/// an already-dispatched input cannot fail it or induce a replay.
pub(crate) unsafe fn dispatched(target: Target, binding: &Value, point: Option<Point>) {
    let until_ns = ac_pointer_now_ns() + POINTER_FEEDBACK_MS * 1_000_000;
    let Some((point, normalized)) = point.and_then(|p| target.bounds.normalized(p).map(|n| (p, n)))
    else {
        hide_binding(binding);
        return;
    };
    if !point_on_display(point)
        || window_snapshot(target.window).ok() != Some((target.pid, target.bounds))
    {
        hide_binding(binding);
        return;
    }
    remove_if(|f| &f.binding == binding && f.target != target);
    if let Some(generation) = target.generation {
        if !sharing::pointer_feedback(binding, target, generation, Some(normalized), until_ns) {
            hide_binding(binding);
            return;
        }
    }
    ACTIVE.with(|slot| {
        let mut all = slot.borrow_mut();
        let existing = all.iter().position(|f| &f.binding == binding);
        let panel = existing
            .and_then(|i| all.remove(i).panel)
            .or_else(|| Retained::from_raw(ac_computer_create_dot()));
        let panel = panel.filter(|panel| {
            if ac_computer_place_dot(&**panel, target.bounds, point, until_ns) {
                return true;
            }
            ac_computer_order_dot(&**panel, 0);
            false
        });
        if panel.is_none() {
            eprintln!("computer_pointer_panel_unavailable");
        }
        // Keep the preview lease independent of the panel even if drawing failed.
        all.push(Feedback {
            target,
            binding: binding.clone(),
            panel,
            until_ns,
            point,
        });
        order_panels(&all);
    });
}

fn order_panels(all: &[Feedback]) {
    for (i, f) in all.iter().enumerate() {
        // Only the newest dot is visible on a shared window. Releasing its run
        // can reveal the other owner's still-live dot, never extend its lease.
        if all[i + 1..]
            .iter()
            .any(|next| next.target.window == f.target.window)
        {
            f.order_out();
        } else if let Some(panel) = &f.panel {
            unsafe { ac_computer_order_dot(&**panel, f.target.window) };
        }
    }
}

pub fn refresh() {
    let now = unsafe { ac_pointer_now_ns() };
    remove_if(|f| {
        now >= f.until_ns
            || !unsafe { point_on_display(f.point) }
            || unsafe { window_snapshot(f.target.window) }.ok()
                != Some((f.target.pid, f.target.bounds))
    });
    ACTIVE.with(|slot| order_panels(&slot.borrow()));
}
