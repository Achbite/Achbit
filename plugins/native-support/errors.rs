//! Types shared by the trusted Host adapters and plugin processes.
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
