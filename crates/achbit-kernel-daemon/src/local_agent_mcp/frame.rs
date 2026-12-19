//! Bounded, newline-delimited JSON-RPC on the server's stdio streams.
use super::McpRuntimeError;
use serde_json::{json, Value};
use std::io::{BufRead, Read};

pub(super) const MAX_MCP_FRAME_BYTES: usize = 4 * 1024 * 1024;

pub(super) fn encode_frame(
    method: &str,
    params: Value,
    request_id: Option<u64>,
) -> Result<Vec<u8>, McpRuntimeError> {
    let mut value = json!({"jsonrpc":"2.0", "method":method, "params":params});
    if let Some(id) = request_id {
        value["id"] = json!(id);
    }
    let mut bytes = serde_json::to_vec(&value).map_err(|error| {
        McpRuntimeError::new(
            "mcp_request_encode_failed",
            format!("Cannot encode MCP request: {error}"),
        )
    })?;
    if bytes.len() > MAX_MCP_FRAME_BYTES {
        return Err(McpRuntimeError::new(
            "mcp_request_too_large",
            "MCP request exceeds local transport limit.",
        ));
    }
    bytes.push(b'\n');

    Ok(bytes)
}

pub(super) fn read_frame(reader: &mut impl BufRead) -> std::io::Result<Option<Vec<u8>>> {
    let mut frame = Vec::new();
    let count = reader
        .take((MAX_MCP_FRAME_BYTES + 2) as u64)
        .read_until(b'\n', &mut frame)?;
    if count == 0 {
        return Ok(None);
    }
    if frame.len() > MAX_MCP_FRAME_BYTES + 1 || frame.last() != Some(&b'\n') {
        return Err(std::io::Error::other(
            "MCP response exceeds the frame limit or lacks its final newline",
        ));
    }
    frame.pop();
    if frame.last() == Some(&b'\r') {
        frame.pop();
    }
    Ok(Some(frame))
}

pub(super) fn decode_frame(server_id: &str, frame: Vec<u8>) -> Result<Value, McpRuntimeError> {
    let value: Value = serde_json::from_slice(&frame).map_err(|error| {
        McpRuntimeError::new(
            "mcp_response_json_invalid",
            format!("Invalid JSON in MCP server {server_id} reply: {error}"),
        )
    })?;
    if value.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(McpRuntimeError::new(
            "mcp_response_invalid",
            format!("MCP server {server_id} reply lacks JSON-RPC version."),
        ));
    }
    Ok(value)
}
