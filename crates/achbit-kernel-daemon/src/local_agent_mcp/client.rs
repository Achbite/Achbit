//! Negotiate the MCP protocol and keep control-plane deadlines separate from running tools.
use super::sources::McpServerSetting;
use super::transport::{McpTransport, McpWaiter};
use super::worker::OwnedMcpProcess;
use super::{
    McpRuntimeError, McpToolCallFailure, McpToolCallResult, RemoteToolDefinition, MAX_MCP_TOOLS,
};
use achbit_kernel_runtime::executors::KernelCancellationToken;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) const MCP_PROTOCOL_VERSION: &str = "2025-06-18";
const MCP_RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub(super) struct McpClient {
    server_id: Arc<str>,
    pub(super) process: Arc<Mutex<OwnedMcpProcess>>,
    pub(super) transport: Arc<McpTransport>,
}

impl McpClient {
    pub(super) fn start(
        server: &McpServerSetting,
        workspace: Option<&Path>,
    ) -> Result<Self, McpRuntimeError> {
        let transport = Arc::new(McpTransport::default());
        let process = OwnedMcpProcess::spawn(server, workspace, Arc::clone(&transport))?;
        let client = Self {
            server_id: Arc::from(server.id.as_str()),
            transport,
            process: Arc::new(Mutex::new(process)),
        };
        let initialized = client.request(
            "initialize",
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "Achbit", "version": env!("CARGO_PKG_VERSION") },
            }),
            None,
        )?;
        // These stdio revisions share the tool-list and tool-call contracts this adapter uses.
        match initialized.get("protocolVersion").and_then(Value::as_str) {
            Some(MCP_PROTOCOL_VERSION | "2025-03-26" | "2024-11-05") => {}
            _ => {
                return Err(McpRuntimeError::new(
                    "mcp_protocol_version_unsupported",
                    format!(
                        "MCP Server {} returned an unsupported or missing protocol version",
                        server.id
                    ),
                ))
            }
        }
        let tools = initialized
            .pointer("/capabilities/tools")
            .and_then(Value::as_object)
            .ok_or_else(|| {
                McpRuntimeError::new(
                    "mcp_tools_unsupported",
                    format!(
                        "MCP Server {} did not advertise the tools capability",
                        server.id
                    ),
                )
            })?;
        if let Some(changed) = tools.get("listChanged") {
            let enabled = changed.as_bool().ok_or_else(|| {
                McpRuntimeError::new(
                    "mcp_tools_unsupported",
                    format!(
                        "MCP Server {} returned a non-boolean tools.listChanged capability",
                        server.id
                    ),
                )
            })?;
            client
                .transport
                .list_changes
                .store(enabled, Ordering::Release);
        }
        client.notify("notifications/initialized", json!({}))?;
        Ok(client)
    }

    pub(super) fn tools_revision(&self) -> usize {
        self.transport.tools_revision.load(Ordering::Acquire)
    }

    pub(super) fn list_tools(&self) -> Result<Vec<RemoteToolDefinition>, McpRuntimeError> {
        let mut cursor: Option<String> = None;
        let mut seen_cursors = BTreeSet::new();
        let mut tools = Vec::new();
        loop {
            let result = self.request(
                "tools/list",
                cursor
                    .as_ref()
                    .map_or_else(|| json!({}), |cursor| json!({ "cursor": cursor })),
                None,
            )?;
            let page = result.get("tools").cloned().ok_or_else(|| {
                McpRuntimeError::new("mcp_tools_invalid", "MCP tools/list lacks tools.")
            })?;
            let mut decoded: Vec<RemoteToolDefinition> =
                serde_json::from_value(page).map_err(|error| {
                    McpRuntimeError::new(
                        "mcp_tools_invalid",
                        format!("Invalid MCP tools/list response: {error}"),
                    )
                })?;
            if decoded
                .iter()
                .any(|tool| tool.name.is_empty() || !tool.input_schema.is_object())
            {
                return Err(McpRuntimeError::new(
                    "mcp_tools_invalid",
                    "Invalid MCP tool name or inputSchema.",
                ));
            }
            tools.append(&mut decoded);
            if tools.len() > MAX_MCP_TOOLS {
                return Err(McpRuntimeError::new(
                    "mcp_tool_limit_exceeded",
                    format!("MCP tool count exceeds initial limit {MAX_MCP_TOOLS}"),
                ));
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_string);
            match cursor.as_ref() {
                None => return Ok(tools),
                Some(next) if !seen_cursors.insert(next.clone()) => {
                    return Err(McpRuntimeError::new(
                        "mcp_tools_invalid",
                        "MCP tools/list returned a repeated pagination cursor.",
                    ));
                }
                Some(_) => {}
            }
        }
    }

    pub(super) fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        metadata: Option<Value>,
        cancellation: &KernelCancellationToken,
    ) -> Result<McpToolCallResult, McpRuntimeError> {
        let mut params = json!({ "name": name, "arguments": arguments });
        if let Some(metadata) = metadata {
            params["_meta"] = metadata;
        }
        let result = self.request("tools/call", params, Some(cancellation))?;
        decode_tool_call_result(name, result)
    }

    fn request(
        &self,
        method: &str,
        params: Value,
        cancellation: Option<&KernelCancellationToken>,
    ) -> Result<Value, McpRuntimeError> {
        let waiter = Arc::new(McpWaiter::default());
        let _subscription = cancellation.map(|token| {
            let waiter = Arc::downgrade(&waiter);
            token.on_cancel(move || {
                if let Some(waiter) = waiter.upgrade() {
                    waiter.cancel();
                }
            })
        });
        if cancellation.is_some_and(KernelCancellationToken::is_cancelled) {
            return Err(McpRuntimeError::new(
                "mcp_tool_cancelled",
                "MCP request was cancelled before dispatch.",
            ));
        }
        let deadline = Instant::now() + MCP_RESPONSE_TIMEOUT;
        let id = match self
            .transport
            .enqueue(method, params, Arc::clone(&waiter), true)
        {
            Ok(id) => id,
            Err(error) => return Err(self.reclaim_transport_error(error)),
        };
        // The request frame and control plane stay bounded. A running tool
        // completes through its response, cancellation, or instance termination.
        let response_deadline = (method != "tools/call").then_some(deadline);
        let result = waiter.wait(true, deadline, response_deadline, &self.server_id);
        self.transport.forget(id);
        let value = result
            .map_err(|error| self.reclaim_transport_error(error))?
            .expect("request completed with response");
        if let Some(error) = value.get("error") {
            return Err(McpRuntimeError::new(
                "mcp_request_failed",
                format!("MCP server {} rejected {method}: {error}", self.server_id),
            ));
        }
        value.get("result").cloned().ok_or_else(|| {
            McpRuntimeError::new(
                "mcp_response_invalid",
                format!("MCP server {} reply lacks result.", self.server_id),
            )
        })
    }

    pub(super) fn notify(&self, method: &str, params: Value) -> Result<(), McpRuntimeError> {
        let waiter = Arc::new(McpWaiter::default());
        let deadline = Instant::now() + MCP_RESPONSE_TIMEOUT;
        let id = self
            .transport
            .enqueue(method, params, Arc::clone(&waiter), false)
            .map_err(|error| self.reclaim_transport_error(error))?;
        let result = waiter.wait(false, deadline, Some(deadline), &self.server_id);
        self.transport.forget(id);
        result
            .map(|_| ())
            .map_err(|error| self.reclaim_transport_error(error))
    }

    fn reclaim_transport_error(&self, error: McpRuntimeError) -> McpRuntimeError {
        if matches!(
            error.code,
            "mcp_request_encode_failed" | "mcp_request_too_large"
        ) {
            return error;
        }
        match self.process.lock() {
            Ok(mut process) => process.stop_after_error(error),
            Err(_) => {
                McpRuntimeError::new("mcp_server_lock_failed", "MCP server state lock poisoned.")
            }
        }
    }

    pub(super) fn shutdown(&self) -> Result<(), McpRuntimeError> {
        let mut process = self.process.lock().map_err(|_| {
            McpRuntimeError::new("mcp_server_lock_failed", "MCP server state lock poisoned.")
        })?;
        process.stop()
    }
}

pub(super) fn decode_tool_call_result(
    name: &str,
    output: Value,
) -> Result<McpToolCallResult, McpRuntimeError> {
    let is_error = match output.get("isError") {
        None => false,
        Some(value) => value.as_bool().ok_or_else(|| {
            McpRuntimeError::new(
                "mcp_response_invalid",
                format!("MCP tool {name} isError must be a boolean."),
            )
        })?,
    };
    let failure = is_error.then(|| {
        let provider_error = output
            .pointer("/structuredContent/error")
            .and_then(Value::as_object);
        McpToolCallFailure {
            code: provider_error
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str)
                .filter(|code| !code.is_empty())
                .unwrap_or("mcp_tool_failed")
                .to_string(),
            message: provider_error
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
                .filter(|message| !message.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    // Image bytes belong to the artifact archive, never to diagnostic text.
                    if !output["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|block| block["type"] == "image")
                    {
                        return format!("MCP tool {name} returned an error: {output}");
                    }
                    let text = output["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|block| block["type"] == "text")
                        .filter_map(|block| block["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    if text.is_empty() {
                        format!("MCP tool {name} returned an error. See tool result.")
                    } else {
                        format!("MCP tool {name} returned an error: {text}")
                    }
                }),
        }
    });
    Ok(McpToolCallResult { output, failure })
}
