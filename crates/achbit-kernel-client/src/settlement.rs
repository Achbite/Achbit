//! A live wake-up hint. Only the normal Session projection determines the outcome.
use super::HttpKernelClient;

impl HttpKernelClient {
    /// Race once against the regular projection refresh. Old Hosts, disconnects,
    /// malformed frames and lag are all equivalent to a missed notification.
    pub async fn session_settlement_hint(&self, session_id: &str) -> bool {
        let Ok(mut response) = self
            .http
            .get(self.url("/api/conversation/events"))
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
        else {
            return false;
        };
        if !response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .is_some_and(|value| value.as_bytes().starts_with(b"text/event-stream"))
        {
            return false;
        }
        let mut frame = Frame::default();
        while let Ok(Some(chunk)) = response.chunk().await {
            match frame.feed(&chunk, session_id) {
                Some(hit) => return hit,
                None => continue,
            }
        }
        false
    }
}

// The Host emits one event and one JSON data line per frame. Bound partial
// lines, including when a proxy splits a UTF-8 code point across chunks.
#[derive(Default)]
struct Frame {
    line: Vec<u8>,
    settled: bool,
}

impl Frame {
    fn feed(&mut self, chunk: &[u8], id: &str) -> Option<bool> {
        for &byte in chunk {
            if byte != b'\n' {
                if self.line.len() >= 8192 {
                    return Some(false);
                }
                self.line.push(byte);
                continue;
            }
            let line = self.line.strip_suffix(b"\r").unwrap_or(&self.line);
            if line.is_empty() {
                self.settled = false;
            } else if let Some(event) = line.strip_prefix(b"event:") {
                self.settled = event.trim_ascii() == b"settled";
            } else if self.settled {
                if let Some(json) = line.strip_prefix(b"data:") {
                    if let Ok(data) = serde_json::from_slice::<serde_json::Value>(json) {
                        if data["sessionId"] == id {
                            return Some(true);
                        }
                    }
                }
            }
            self.line.clear();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_only_for_a_matching_settlement_across_chunk_boundaries() {
        let input = concat!(
            "event: change\ndata: {\"sessionId\":\"s\"}\n\n",
            "event: settled\ndata: {\"sessionId\":\"other\"}\n\n",
            "event: error\ndata: {\"sessionId\":\"s\"}\n\n",
            "event: settled\r\ndata: {\"sessionId\":\"s\"}\r\n"
        )
        .as_bytes();
        for split in 0..input.len() {
            let mut frame = Frame::default();
            assert_eq!(frame.feed(&input[..split], "s"), None);
            assert_eq!(frame.feed(&input[split..], "s"), Some(true));
        }
        assert_eq!(Frame::default().feed(&[b'a'; 8193], "s"), Some(false));
    }
}
