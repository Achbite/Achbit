use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default()
}

pub(crate) fn now_text() -> String {
    now_millis().to_string()
}
