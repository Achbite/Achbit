//! One offer per native editor. A timeout before claim is retryable; a timeout
//! after claim must wait for the original workbench reply, never resend.
use std::time::{Duration, Instant};

pub(super) const WAIT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Phase {
    #[default]
    Editing,
    Offered(Instant),
    Submitting,
    Unconfirmed,
    Rejected,
    Accepted,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Submission {
    pub request: u32,
    pub phase: Phase,
    last_input: Option<Instant>,
}

impl Submission {
    pub fn edited(&mut self, now: Instant) {
        self.last_input = Some(now);
        if self.phase == Phase::Rejected {
            self.phase = Phase::Editing;
        }
    }

    pub fn pending(self) -> bool {
        matches!(
            self.phase,
            Phase::Offered(_) | Phase::Submitting | Phase::Unconfirmed
        )
    }

    pub fn offer(&mut self, request: u32, now: Instant) -> bool {
        if !matches!(self.phase, Phase::Editing | Phase::Rejected) {
            return false;
        }
        self.request = request;
        self.phase = Phase::Offered(now + WAIT);
        true
    }

    pub fn claim(&mut self, request: u32, now: Instant) -> bool {
        if self.request != request || !matches!(self.phase, Phase::Offered(end) if now < end) {
            return false;
        }
        self.phase = Phase::Submitting;
        true
    }

    pub fn timeout(&mut self) {
        self.phase = match self.phase {
            Phase::Offered(_) => Phase::Rejected,
            Phase::Submitting => Phase::Unconfirmed,
            other => other,
        };
    }

    pub fn finish(&mut self, request: u32, accepted: bool) -> bool {
        if request != self.request || !self.pending() {
            return false;
        }
        self.phase = if accepted {
            Phase::Accepted
        } else {
            Phase::Rejected
        };
        true
    }

    pub fn needs_guard(self, manual: bool, draft: bool, composing: bool, now: Instant) -> bool {
        draft
            || composing
            || self.pending()
            || (!manual
                && self
                    .last_input
                    .is_some_and(|at| now.duration_since(at) < WAIT))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_offer_cannot_claim_or_redirect_a_retry() {
        let mut s = Submission::default();
        let t = Instant::now();
        assert!(s.offer(1, t));
        assert!(!s.claim(1, t + WAIT));
        s.timeout();
        assert_eq!(s.phase, Phase::Rejected);
        assert!(s.offer(2, t + WAIT));
        assert!(!s.claim(1, t + WAIT));
        assert!(!s.finish(1, true));
        assert!(s.claim(2, t + WAIT));
        assert!(s.finish(2, false));
        s.edited(t + WAIT);
        assert_eq!(s.phase, Phase::Editing);
    }

    #[test]
    fn claimed_timeout_keeps_the_guard_and_accepts_exactly_one_late_reply() {
        let mut s = Submission::default();
        let t = Instant::now();
        assert!(s.offer(8, t));
        assert!(s.claim(8, t));
        assert!(!s.claim(8, t));
        s.timeout();
        assert_eq!(s.phase, Phase::Unconfirmed);
        assert!(!s.offer(9, t + WAIT));
        assert!(s.needs_guard(true, false, false, t + WAIT));
        assert!(s.finish(8, true));
        assert!(!s.finish(8, false));
        assert_eq!(s.phase, Phase::Accepted);
        assert!(!s.needs_guard(false, false, false, t + WAIT));
    }

    #[test]
    fn automatic_updates_wait_after_deletion_and_manual_updates_report_real_drafts() {
        let t = Instant::now();
        let mut s = Submission::default();
        s.edited(t);
        assert!(s.needs_guard(false, false, false, t + WAIT - Duration::from_millis(1)));
        assert!(!s.needs_guard(false, false, false, t + WAIT));
        assert!(!s.needs_guard(true, false, false, t));
        for manual in [true, false] {
            assert!(s.needs_guard(manual, true, false, t + WAIT));
            assert!(s.needs_guard(manual, false, true, t + WAIT));
        }
    }
}
