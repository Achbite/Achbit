//! Native tool errors and bounded single-request transport.
use serde_json::{json, Value};
use std::io::Read;

#[derive(Debug)]
pub struct ToolError {
    pub code: &'static str,
    pub message: String,
    pub http_status: Option<u16>,
}

impl ToolError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            http_status: None,
        }
    }
}

pub(crate) type ToolResult<T> = Result<T, ToolError>;

/// One tool call per process. Return invalid transport separately from tool errors.
pub fn run_request(
    call: impl FnOnce(&str, &Value, Option<&Value>) -> ToolResult<Value>,
) -> Result<(), String> {
    read_request(call, 4 * 1024 * 1024, false)
}

// Projection includes the bounded HTTP response. Keep the ordinary
// argument limit on planning and direct calls.
pub fn run_github(
    call: impl FnOnce(&str, &Value, Option<&Value>) -> ToolResult<Value>,
) -> Result<(), String> {
    read_request(call, 16 * 1024 * 1024, true)
}

fn read_request(
    call: impl FnOnce(&str, &Value, Option<&Value>) -> ToolResult<Value>,
    max_request: u64,
    github: bool,
) -> Result<(), String> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(max_request + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > max_request {
        return Err(format!(
            "Tool input exceeds {} MiB",
            max_request / (1024 * 1024)
        ));
    }
    let request: Value =
        serde_json::from_slice(&bytes).map_err(|error| format!("decode CLI input: {error}"))?;
    if github && bytes.len() > 4 * 1024 * 1024 && request["context"]["phase"] != "github.project.v1"
    {
        return Err("Tool input exceeds 4 MiB".into());
    }
    let name = request["name"].as_str().ok_or("CLI input requires name")?;
    let output = match call(name, &request["arguments"], request.get("context")) {
        Ok(value) => value,
        Err(error) => json!({"error":{"code":error.code,"message":error.message}}),
    };
    serde_json::to_writer(std::io::stdout(), &output).map_err(|error| error.to_string())
}
