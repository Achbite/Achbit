//! The compatibility provider uses the standalone reader's implementation.
#[path = "../../../plugins/pdf-reader/src/reader.rs"]
mod reader;

use crate::{ToolError, ToolResult};
use serde_json::Value;

pub(crate) fn call(name: &str, input: &Value, metadata: Option<&Value>) -> ToolResult<Value> {
    reader::call(name, input, metadata).map_err(|error| ToolError::new(error.code, error.message))
}
