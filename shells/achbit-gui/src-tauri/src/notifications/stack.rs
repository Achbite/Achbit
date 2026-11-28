use super::Reminder;
use std::{collections::VecDeque, sync::Arc};

/// Physical work-area pixels. Dock/taskbar, negative monitor origins and fractional DPI count.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layout {
    pub w: u32,
    pub h: u32,
    pub capacity: usize,
    x: i32,
    bottom: i32,
    stride: i32,
}
impl Layout {
    pub fn for_area(x: i32, y: i32, w: u32, h: u32, scale: f64) -> Option<Self> {
        if w == 0 || h == 0 || !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        let px = |v: f64| (v * scale).round().max(1.0) as u32;
        let cw = w.min(px(360.0));
        let ch = h.min(px(116.0));
        let gap = px(8.0);
        let mx = px(20.0).min((w - cw) / 2);
        let my = px(20.0).min((h - ch) / 2);
        let cap = ((h - 2 * my).saturating_add(gap) / ch.saturating_add(gap)).clamp(1, 3);
        Some(Self {
            w: cw,
            h: ch,
            capacity: cap as usize,
            x: x.saturating_add_unsigned(w - mx - cw),
            bottom: y.saturating_add_unsigned(h - my - ch),
            stride: ch.saturating_add(gap) as i32,
        })
    }
    pub fn position(&self, index: usize) -> (i32, i32) {
        (
            self.x,
            self.bottom
                .saturating_sub((index as i32).saturating_mul(self.stride)),
        )
    }
}

pub(super) struct Slot {
    pub id: u64,
    pub notice: Arc<Reminder>,
    pub timer: Option<tauri::async_runtime::JoinHandle<()>>,
}
impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(task) = self.timer.take() {
            task.abort()
        }
    }
}

#[derive(Default)]
pub(super) struct Stack {
    waiting: VecDeque<Arc<Reminder>>,
    pub visible: Vec<Slot>,
    next: u64,
    pub layout: Option<Layout>,
    stopped: bool,
}
impl Stack {
    pub fn enqueue(&mut self, notice: Reminder) {
        if !self.stopped {
            self.waiting.push_back(Arc::new(notice));
        }
    }
    pub fn inactive(&self) -> bool {
        self.waiting.is_empty() && self.visible.is_empty()
    }
    pub fn promote(&mut self, cap: usize) -> Option<(usize, u64, Arc<Reminder>)> {
        let position = self.visible.len();
        if position >= cap {
            return None;
        }
        let notice = self.waiting.pop_front()?;
        self.next = self
            .next
            .checked_add(1)
            .expect("notification sequence exhausted");
        let id = self.next;
        self.visible.push(Slot {
            id,
            notice: Arc::clone(&notice),
            timer: None,
        });
        Some((position, id, notice))
    }
    pub fn session(&self, id: u64) -> Option<&str> {
        self.visible
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.notice.session_id.as_str())
    }
    pub fn remove(&mut self, id: u64) -> bool {
        if let Some(i) = self.visible.iter().position(|s| s.id == id) {
            self.visible.remove(i);
            true
        } else {
            false
        }
    }
    /// If the desktop shrinks, put overflow ahead of waiters in original order. A later promotion gets a fresh window and timer identity.
    pub fn fit(&mut self, layout: Layout) -> Vec<u64> {
        self.layout = Some(layout);
        let mut retired = vec![];
        while self.visible.len() > layout.capacity {
            let s = self.visible.pop().unwrap();
            retired.push(s.id);
            self.waiting.push_front(Arc::clone(&s.notice));
        }
        retired
    }
    pub fn stop(&mut self) {
        self.stopped = true;
        self.waiting.clear();
        self.visible.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn r(s: &str) -> Reminder {
        Reminder {
            session_id: s.into(),
            title: "Done".into(),
            body: "Same title".into(),
            open_label: "Open".into(),
            dismiss_label: "Close".into(),
            appearance: None,
            foreground_sound: false,
        }
    }
    #[test]
    fn burst_fills_bottom_up_promotes_fifo_and_never_reuses_a_ticket() {
        let mut q = Stack::default();
        for s in ["A", "B", "C", "D", "A"] {
            q.enqueue(r(s))
        }
        let a = q.promote(3).unwrap();
        let b = q.promote(3).unwrap();
        let c = q.promote(3).unwrap();
        assert!(q.promote(3).is_none());
        assert_eq!(q.session(b.1), Some("B"));
        assert!(q.remove(b.1));
        let d = q.promote(3).unwrap();
        assert_eq!(d.2.session_id, "D");
        assert!(!q.remove(b.1));
        assert!(q.remove(a.1));
        let last = q.promote(3).unwrap();
        assert_eq!(last.2.session_id, "A");
        assert_ne!(last.1, a.1);
        assert_eq!(q.session(c.1), Some("C"));
        assert!(!q.remove(a.1));
        q.stop();
        assert!(q.inactive());
        q.enqueue(r("X"));
        assert!(q.promote(3).is_none());
    }
    #[test]
    fn smaller_work_area_requeues_visible_overflow_before_waiters() {
        let mut q = Stack::default();
        for s in ["A", "B", "C", "D"] {
            q.enqueue(r(s))
        }
        let old = (0..3).map(|_| q.promote(3).unwrap().1).collect::<Vec<_>>();
        let small = Layout::for_area(-400, 0, 400, 160, 1.0).unwrap();
        let retired = q.fit(small);
        assert_eq!(retired, vec![old[2], old[1]]);
        q.remove(old[0]);
        for s in ["B", "C", "D"] {
            let (_, id, r) = q.promote(1).unwrap();
            assert_eq!(r.session_id, s);
            assert!(!old.contains(&id));
            assert!(q.remove(id));
        }
        assert!(q.inactive());
    }
    #[test]
    fn geometry_stays_on_screen_and_never_overlaps() {
        for (x, y, w, h, dpi, cap) in [
            (0, 0, 1440, 900, 1., 3),
            (-1280, 30, 960, 365, 1., 2),
            (0, -400, 512, 185, 1.25, 1),
            (10, 12, 240, 96, 2., 1),
            (-2200, 38, 1800, 1200, 1.5, 3),
        ] {
            let l = Layout::for_area(x, y, w, h, dpi).unwrap();
            assert_eq!(l.capacity, cap);
            let mut upper = y + h as i32 + 1;
            for i in 0..cap {
                let (left, top) = l.position(i);
                assert!(left >= x && left + l.w as i32 <= x + w as i32);
                assert!(top >= y && top + (l.h as i32) < upper);
                upper = top;
            }
        }
        assert!(Layout::for_area(0, 0, 0, 0, 1.).is_none());
    }
}
