//! Keep at most one idle receive buffer per Debug control session. The limit
//! applies to reuse only: larger responses are still read and sent in full.
use std::sync::{Arc, Mutex};

const MAX_IDLE_CAPACITY: usize = 64 * 1024 * 1024;

#[derive(Clone, Default)]
pub(crate) struct MetricBuffer(Arc<Mutex<String>>);

pub(super) struct Frame {
    pub(super) text: String,
    buffer: MetricBuffer,
}

impl MetricBuffer {
    pub(super) fn take(&self) -> Frame {
        // Hold the lock only to swap an idle allocation, never for network I/O.
        let text = self
            .0
            .lock()
            .map(|mut slot| std::mem::take(&mut *slot))
            .unwrap_or_default();
        Frame {
            text,
            buffer: self.clone(),
        }
    }
}

impl AsRef<[u8]> for Frame {
    fn as_ref(&self) -> &[u8] {
        self.text.as_bytes()
    }
}

// Bytes::from_owner keeps the frame alive until the last HTTP body slice
// is released, even if a client disconnects or another request arrives.
impl Drop for Frame {
    fn drop(&mut self) {
        if self.text.capacity() > MAX_IDLE_CAPACITY {
            return;
        }
        let mut bytes = std::mem::take(&mut self.text).into_bytes();
        bytes.fill(0);
        bytes.clear();
        if let Ok(mut slot) = self.buffer.0.lock() {
            if slot.capacity() < bytes.capacity() {
                *slot = String::from_utf8(bytes).expect("empty receive buffer");
            }
        }
    }
}

#[cfg(test)]
mod debug_tests {
    use super::*;
    use bytes::Bytes;

    #[test]
    fn reuse_waits_for_the_last_slice_and_keeps_overlapping_replies_separate() {
        let buffer = MetricBuffer::default();
        let mut first = buffer.take();
        first.text.push_str("prefix:original");
        let original = first.text.as_ptr();
        let reply = Bytes::from_owner(first).slice(7..);
        let mut next = buffer.clone().take();
        assert_eq!(next.text.capacity(), 0);
        next.text.push_str("other");
        assert_eq!(reply.as_ref(), b"original");
        drop(reply);
        let reused = buffer.take();
        assert!(reused.text.is_empty());
        assert_eq!(reused.text.as_ptr(), original);
        assert_eq!(next.text, "other");
        drop(next);
        drop(reused);
        assert_eq!(buffer.take().text.as_ptr(), original);
    }

    #[test]
    fn the_last_response_releases_a_detached_controls_buffer() {
        let buffer = MetricBuffer::default();
        let lifetime = Arc::downgrade(&buffer.0);
        let mut frame = buffer.take();
        frame.text.push_str("pending");
        let reply = Bytes::from_owner(frame);
        drop(buffer);
        assert_eq!(reply.as_ref(), b"pending");
        assert!(lifetime.upgrade().is_some());
        drop(reply);
        assert!(lifetime.upgrade().is_none());
    }

    #[test]
    fn oversized_responses_are_not_retained() {
        let buffer = MetricBuffer::default();
        let mut frame = buffer.take();
        frame.text.reserve(MAX_IDLE_CAPACITY + 1);
        frame.text.push_str("still served");
        let reply = Bytes::from_owner(frame);
        assert_eq!(reply.as_ref(), b"still served");
        drop(reply);
        assert_eq!(buffer.take().text.capacity(), 0);
    }
}
