//! One short-lived position per admitted run/window capture. Native feedback and
//! private thumbnails read the same slot; reading it never extends its deadline.
use crate::protocol::{Bounds, POINTER_FEEDBACK_MS};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// A UIA action can succeed even when its current control position is unknown.
pub(super) fn visible_control_center(
    offscreen: Option<bool>,
    read_bounds: impl FnOnce() -> Option<Bounds>,
) -> Option<(f64, f64)> {
    if offscreen != Some(false) {
        return None;
    }
    let bounds = read_bounds()?;
    Some((bounds.x + bounds.width / 2., bounds.y + bounds.height / 2.))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Mark {
    pub xy: (f64, f64), // target-normalized
    pub at: Instant,
    bounds: Bounds, // physical frame at dispatch, including desktop origin
}

#[derive(Clone, Default, Debug)]
pub(super) struct Slot(Arc<Mutex<Option<Mark>>>);

impl Slot {
    #[cfg(windows)]
    pub fn same_source(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn clear(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub fn set(&self, bounds: Bounds, point: (f64, f64), at: Instant) {
        let (x, y) = (
            (point.0 - bounds.x) / bounds.width,
            (point.1 - bounds.y) / bounds.height,
        );
        let valid = bounds.width.is_finite()
            && bounds.height.is_finite()
            && bounds.width > 0.
            && bounds.height > 0.
            && (0.0..1.0).contains(&x)
            && (0.0..1.0).contains(&y);
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = valid.then_some(Mark {
            xy: (x, y),
            at,
            bounds,
        });
    }

    /// Observe the native receipt; feedback cannot change its result or dispatch input.
    pub fn completed<T, E>(
        &self,
        bounds: Bounds,
        receipt: Result<(T, Option<(f64, f64)>), E>,
        now: Instant,
        on_display: impl FnOnce(i32, i32) -> bool,
    ) -> Result<T, E> {
        // Query the containing physical pixel, including on negative-origin monitors.
        // Do not round across a seam or let a floating-point cast saturate into a display.
        let pixel = |n: f64| {
            let n = n.floor();
            (f64::from(i32::MIN)..=f64::from(i32::MAX))
                .contains(&n)
                .then_some(n as i32)
        };
        let (value, point) = match receipt {
            Ok(receipt) => receipt,
            Err(error) => {
                self.clear();
                return Err(error);
            }
        };
        match point {
            Some(point)
                if pixel(point.0)
                    .zip(pixel(point.1))
                    .is_some_and(|(x, y)| on_display(x, y)) =>
            {
                self.set(bounds, point, now);
            }
            _ => self.clear(),
        }
        Ok(value)
    }

    pub fn sample(&self, bounds: Bounds, now: Instant) -> Option<(Mark, u64)> {
        self.sample_after(bounds, now, now)
    }

    pub fn sample_after(
        &self,
        bounds: Bounds,
        inspected: Instant,
        now: Instant,
    ) -> Option<(Mark, u64)> {
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mark = (*slot)?;
        // A slow preview with older geometry must neither show nor clear a newer dispatch.
        if mark.at > inspected {
            return None;
        }
        let elapsed = now.saturating_duration_since(mark.at).as_millis();
        if bounds != mark.bounds || elapsed >= u128::from(POINTER_FEEDBACK_MS) {
            *slot = None; // Moving back to the old geometry cannot revive it.
            return None;
        }
        Some((mark, POINTER_FEEDBACK_MS - elapsed as u64))
    }
}

/// The physical surface shows at most one dot, even when several runs own the window.
pub(super) fn newest<'a>(
    slots: impl Iterator<Item = &'a Slot>,
    bounds: Bounds,
    now: Instant,
) -> Option<Mark> {
    slots
        .filter_map(|slot| slot.sample(bounds, now).map(|(mark, _)| mark))
        .max_by_key(|mark| mark.at)
}

#[derive(Debug, PartialEq)]
pub(super) struct Dot {
    /// Full (uncut) glyph; place its center at the actual operation point.
    pub x: i32,
    pub y: i32,
    pub size: i32,
    /// Visible local rectangle; clip the glyph, never clamp its center.
    pub clip: [i32; 4],
}

impl Dot {
    pub fn layout(bounds: Bounds, mark: Mark, dpi_scale: f64) -> Self {
        let size = (10.0 * dpi_scale).round().max(1.) as i32;
        let x = (bounds.x + mark.xy.0 * bounds.width - f64::from(size) / 2.).round() as i32;
        let y = (bounds.y + mark.xy.1 * bounds.height - f64::from(size) / 2.).round() as i32;
        let clip = |edge: f64, origin: i32| {
            (edge - f64::from(origin))
                .round()
                .clamp(0., f64::from(size)) as i32
        };
        Self {
            x,
            y,
            size,
            clip: [
                clip(bounds.x, x),
                clip(bounds.y, y),
                clip(bounds.x + bounds.width, x),
                clip(bounds.y + bounds.height, y),
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn frame() -> Bounds {
        Bounds {
            x: -200.,
            y: 40.,
            width: 200.,
            height: 100.,
        }
    }

    #[test]
    fn semantic_feedback_requires_reported_current_visibility_and_bounds() {
        for offscreen in [None, Some(true)] {
            assert_eq!(
                visible_control_center(offscreen, || panic!("skip untrusted bounds")),
                None
            );
        }
        assert_eq!(visible_control_center(Some(false), || None), None);
        let rect = frame();
        assert_eq!(
            visible_control_center(Some(false), || Some(rect)),
            Some((-100., 90.))
        );
    }

    #[test]
    fn readers_share_one_absolute_deadline_and_geometry_invalidation() {
        let now = Instant::now();
        let local = Slot::default();
        let preview = local.clone();
        let frame = frame();
        local.set(frame, (-150., 90.), now);
        assert_eq!(
            preview.sample(frame, now).map(|(m, ms)| (m.xy, ms)),
            Some(((0.25, 0.5), 900))
        );
        assert_eq!(
            local
                .sample(frame, now + Duration::from_millis(899))
                .unwrap()
                .1,
            1
        );
        assert_eq!(
            preview.sample(frame, now + Duration::from_millis(900)),
            None
        );
        local.set(frame, (-150., 90.), now);
        assert!(preview
            .sample(
                Bounds {
                    x: frame.x + 1.,
                    ..frame
                },
                now
            )
            .is_none());
        assert!(local.sample(frame, now).is_none());
        local.set(frame, (-150., 90.), now);
        preview.clear();
        assert!(local.sample(frame, now).is_none());
    }

    #[test]
    fn clearing_one_owner_leaves_the_other_and_a_late_read_cannot_erase_a_new_dot() {
        let frame = frame();
        let (a, b) = (Slot::default(), Slot::default());
        let t = Instant::now();
        let t1 = t + Duration::from_millis(1);
        a.set(frame, (-100., 90.), t);
        b.set(frame, (-150., 100.), t1);
        assert_eq!(
            newest([&a, &b].into_iter(), frame, t1).unwrap().xy,
            (0.25, 0.6)
        );
        let other_geometry = Bounds {
            width: 212.,
            ..frame
        };
        assert!(b.sample_after(other_geometry, t, t1).is_none());
        assert!(b.sample(frame, t1).is_some());
        b.clear();
        assert_eq!(
            newest([&a, &b].into_iter(), frame, t1).unwrap().xy,
            (0.5, 0.5)
        );
    }

    #[test]
    fn only_an_actual_successful_spatial_dispatch_replaces_the_mark() {
        let frame = frame();
        let now = Instant::now();
        let slot = Slot::default();
        let observed = || slot.sample(frame, now).map(|(m, _)| m.xy);
        let point = (-100., 90.);
        assert_eq!(
            slot.completed(frame, Ok::<_, &str>((7, Some(point))), now, |_, _| true),
            Ok(7)
        );
        assert_eq!(observed(), Some((0.5, 0.5)));
        assert_eq!(
            slot.completed(frame, Ok::<_, &str>((8, None)), now, |_, _| panic!(
                "no monitor query for nonspatial input"
            )),
            Ok(8)
        ); // key or control without bounds
        assert_eq!(observed(), None);
        slot.set(frame, point, now);
        assert_eq!(
            slot.completed::<u32, _>(
                frame,
                Err("partially sent; inspect first"),
                now,
                |_, _| panic!("no monitor query on uncertain dispatch")
            ),
            Err("partially sent; inspect first")
        );
        assert_eq!(observed(), None); // no fabricated drag endpoint or semantic location
    }

    #[test]
    fn monitor_gaps_do_not_produce_marks_or_change_a_successful_receipt() {
        let now = Instant::now();
        let slot = Slot::default();
        let bounds = frame();
        // Entire row is inside the window; the left monitor ends before -100,
        // the right one starts at -50. Negative fractions belong to the pixel below them.
        let on_display = |x: i32, _: i32| x < -100 || x >= -50;
        for (x, visible) in [
            (-100.25, true),
            (-100., false),
            (-50.25, false),
            (-50., true),
        ] {
            assert_eq!(
                slot.completed(bounds, Ok::<_, &str>((17, Some((x, 90.)))), now, on_display),
                Ok(17)
            );
            assert_eq!(slot.sample(bounds, now).is_some(), visible);
        }
    }

    #[test]
    fn invalid_centers_are_absent_and_edge_glyphs_are_clipped_about_the_real_center() {
        let frame = frame();
        let now = Instant::now();
        let slot = Slot::default();
        for xy in [(f64::NAN, 50.), (-201., 50.), (0., 50.), (-199., 140.)] {
            slot.set(frame, xy, now);
            assert!(slot.sample(frame, now).is_none());
        }
        slot.set(frame, (-200., 40.), now);
        let mark = slot.sample(frame, now).unwrap().0;
        assert_eq!(
            Dot::layout(frame, mark, 1.),
            Dot {
                x: -205,
                y: 35,
                size: 10,
                clip: [5, 5, 10, 10]
            }
        );
        assert_eq!(
            Dot::layout(frame, mark, 2.),
            Dot {
                x: -210,
                y: 30,
                size: 20,
                clip: [10, 10, 20, 20]
            }
        );
        slot.set(frame, (-1., 139.), now);
        assert_eq!(
            Dot::layout(frame, slot.sample(frame, now).unwrap().0, 1.),
            Dot {
                x: -6,
                y: 134,
                size: 10,
                clip: [0, 0, 6, 6]
            }
        );
    }
}
