use crate::invocation_types::{
    KernelToolKind, MAX_CANONICAL_INVOCATION_BYTES, MAX_EDITS, MAX_ORDINARY_STRING_BYTES,
    MAX_TERMINAL_STDIN_BYTES,
};
use serde_json::Value;

pub(super) fn provider_schema_for_tool(tool: KernelToolKind) -> Value {
    let mut schema = match tool {
        KernelToolKind::FsRead => serde_json::json!({
            "type": "object",
            "required": ["path"],
            "properties": {
                "path": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Use the exact path supplied by the user, a source reference or a discovery result. Resolve it relative to its project or referring file. Authorized absolute file paths are supported. Directory listings use paths within a bound workspace."
                },
                "startByte": { "type": "integer", "minimum": 0, "maximum": 9007199254740991u64, "description": "Files only. Resume at nextByte, including within long lines. Takes precedence over startLine." },
                "startLine": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": u32::MAX,
                    "description": "First one-based line or directory entry; resume listings at nextStartLine. Defaults to 1."
                },
                "maxLines": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 5000,
                    "description": "Maximum number of lines or directory entries. Defaults to 2000."
                },
                "maxBytes": {
                    "type": "integer",
                    "minimum": 1024,
                    "maximum": 1048576,
                    "description": "Maximum UTF-8 output bytes. Defaults to 262144."
                }
            },
            "additionalProperties": false
        }),
        KernelToolKind::FsWrite => serde_json::json!({
            "type": "object",
            "required": ["path", "content"],
            "properties": {
                "path": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Workspace-relative or absolute file path. External files require permission."
                },
                "content": { "type": "string", "description": format!("The normalized call, including its content, is limited to {MAX_CANONICAL_INVOCATION_BYTES} bytes.") },
                "executable": {
                    "type": "boolean",
                    "description": "Optional executable state. New files default to false; existing files preserve their mode when omitted."
                }
            },
            "additionalProperties": false
        }),
        KernelToolKind::FsEdit => serde_json::json!({
            "type": "object",
            "required": ["path", "edits"],
            "properties": {
                "path": { "type": "string", "minLength": 1, "description": "Workspace-relative or absolute file path. External files require permission." },
                "edits": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": MAX_EDITS,
                    "description": format!("Group non-overlapping changes to this file in one call. Each oldText/newText is limited to {MAX_ORDINARY_STRING_BYTES} UTF-8 bytes; the normalized call to {MAX_CANONICAL_INVOCATION_BYTES} bytes."),
                    "items": {
                        "type": "object",
                        "required": ["oldText", "newText"],
                        "properties": {
                            "oldText": { "type": "string", "minLength": 1, "description": "Exact text from the original file, including whitespace. Use the shortest unique match." },
                            "newText": { "type": "string", "description": "Replacement text, including any newline to retain. An empty string deletes the match." }
                        },
                        "additionalProperties": false
                    }
                }
            },
            "additionalProperties": false
        }),
        KernelToolKind::FsDelete => serde_json::json!({
            "type": "object",
            "required": ["path", "targetKind"],
            "properties": {
                "path": { "type": "string", "minLength": 1, "description": "Selected file or directory path in the workspace, or an authorized external absolute path." },
                "targetKind": {
                    "type": "string",
                    "enum": ["file", "directoryTree"],
                    "description": "Required exact deletion target kind."
                }
            },
            "additionalProperties": false
        }),
        KernelToolKind::ProcessPowerShell => {
            let mut schema = provider_schema_for_tool(KernelToolKind::ProcessShell);
            schema["properties"]["command"]["description"] = serde_json::json!(format!("PowerShell script with newlines, at most {MAX_ORDINARY_STRING_BYTES} UTF-8 bytes. Use literal single-quoted strings or here-strings. Native programs expose $LASTEXITCODE; preserve it explicitly when later commands print diagnostics. PowerShell 5.1 does not support && or ||."));
            schema
        }
        KernelToolKind::ProcessShell => serde_json::json!({
            "type": "object",
            "required": ["command"],
            "properties": {
                "command": {
                    "type": "string",
                    "minLength": 1,
                    "description": format!("Bash script, at most {MAX_ORDINARY_STRING_BYTES} UTF-8 bytes. Each call starts at the selected workspace root. In the sandbox, HOME is the session home directory; TMPDIR is removed after this call. Use an explicit template for temporary files, e.g. mktemp -d \"$TMPDIR/build.XXXXXX\". Preserve the target command's exit status through pipelines and trailing diagnostics.")
                },
                "requestNetworkPermission": {
                    "type": "string", "minLength": 1, "maxLength": 1024,
                    "description": "If the sandboxed command needs the network, include its destination and purpose in this call before execution, unless this environment already has a network grant. For a failed command, establish that the operation needs the network before requesting it. File access stays unchanged."
                },
                "requestHostPermission": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 1024,
                    "description": "Request Host execution with this reason. Use requestFileAccess for additional files while keeping the sandbox."
                },
                "requestFileAccess": {
                    "type": "object",
                    "description": "Request read or write access to the listed external absolute paths. Approved read-only runFiles scopes can be reused in the same task and file environment. File access retains existing workspace bindings; writes, network and Host execution have separate permissions.",
                    "properties": {
                        "reason": { "type": "string", "minLength": 1, "maxLength": 1024, "description": "Explain why the external paths are needed." },
                        "read": { "type": "array", "items": { "type": "string", "minLength": 1 } },
                        "write": { "type": "array", "items": { "type": "string", "minLength": 1 }, "description": "External paths only. Select the owning workspace for project writes; this field does not grant them." },
                        "gitMetadataWrite": { "type": "array", "minItems": 1, "maxItems": crate::kernel_internal::WINDOWS_GIT_METADATA_AREAS.len(), "uniqueItems": true,
                            "items": { "type": "string", "enum": crate::kernel_internal::WINDOWS_GIT_METADATA_AREAS },
                            "description": "Windows LPAC only: request one-call user approval to create or replace tag entries in the bound repository's existing .git/refs/tags. Supply a reason. Does not grant other Git metadata, the worktree, Host, or network." }
                    },
                    "additionalProperties": false
                },
                "timeout": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 4294967295u64,
                    "description": "Optional total runtime limit in seconds. Omit for no time limit; cancellation remains available."
                },
                "terminal": {
                    "type": "object",
                    "required": ["stdin"],
                    "properties": {
                        "stdin": {
                            "type": "string",
                            "description": format!("Exact input written once to a temporary PTY, at most {MAX_TERMINAL_STDIN_BYTES} UTF-8 bytes. Include commands that terminate the interactive program and shell.")
                        }
                    },
                    "additionalProperties": false,
                    "description": "Optional one-call PTY. When omitted, stdin is closed. No persistent terminal session is created."
                }
            },
            "additionalProperties": false
        }),
        KernelToolKind::WebSearch => serde_json::json!({
            "type": "object",
            "required": ["query"],
            "properties": {
                "query": { "type": "string", "minLength": 1 },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 10,
                    "description": "Maximum result count. Defaults to 5."
                }
            },
            "additionalProperties": false
        }),
        KernelToolKind::WebFetch => serde_json::json!({
            "type": "object",
            "required": ["url"],
            "properties": {
                "url": {
                    "type": "string",
                    "minLength": 1,
                    "description": "HTTP or HTTPS URL without user-info."
                },
                "maxBytes": {
                    "type": "integer",
                    "minimum": 1024,
                    "maximum": 262144,
                    "description": "Maximum response body bytes. Defaults to 98304."
                }
            },
            "additionalProperties": false
        }),
    };
    if matches!(
        tool,
        KernelToolKind::FsRead
            | KernelToolKind::FsWrite
            | KernelToolKind::FsEdit
            | KernelToolKind::FsDelete
    ) {
        schema["properties"]["requestFileAccess"] =
            provider_schema_for_tool(KernelToolKind::ProcessShell)["properties"]
                ["requestFileAccess"]
                .clone();
    }
    if matches!(
        tool,
        KernelToolKind::FsRead
            | KernelToolKind::FsWrite
            | KernelToolKind::FsEdit
            | KernelToolKind::FsDelete
    ) || !cfg!(windows)
        && matches!(
            tool,
            KernelToolKind::ProcessShell | KernelToolKind::ProcessPowerShell
        )
    {
        schema["properties"]["requestFileAccess"]["properties"]
            .as_object_mut()
            .expect("file access properties")
            .remove("gitMetadataWrite");
    }
    schema
}
