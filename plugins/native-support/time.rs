use crate::protocol::{ToolError, ToolResult};
use std::time::{SystemTime, UNIX_EPOCH};
pub(crate) fn now_millis() -> ToolResult<u128> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .map_err(|error| ToolError::new("system_clock_invalid", error.to_string()))
}
