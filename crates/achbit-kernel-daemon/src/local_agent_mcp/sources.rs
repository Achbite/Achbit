//! Resolve configured, built-in and first-party registrations before run selection.
use super::{McpPluginDescriptor, McpRuntimeError, RemoteToolDefinition};
use crate::local_agent_first_party_plugins::{
    self, FirstPartyPluginDescriptor, FirstPartyToolDescriptor,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub(crate) struct McpServerSource {
    pub(super) setting: McpServerSetting,
    pub(crate) descriptor: McpPluginDescriptor,
    pub(super) contract: McpServerContract,
    pub(super) cli_entry: Option<(String, Vec<u8>)>,
}

#[derive(Debug, Clone)]
pub(super) enum McpServerContract {
    External,
    LocalCli {
        tools: Vec<RemoteToolDefinition>,
        args: Vec<String>,
    },
    FirstParty(Vec<FirstPartyToolDescriptor>),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpServerSetting {
    pub(super) id: String,
    #[serde(default = "default_server_name")]
    pub(super) name: String,
    #[serde(default)]
    description: String,
    #[serde(default = "default_transport")]
    pub(super) transport: String,
    pub(super) command: String,
    #[serde(default)]
    pub(super) args: String,
    #[serde(default = "enabled_by_default")]
    pub(super) enabled: bool,
}

pub(crate) fn available_server_sources(
    settings: &Value,
) -> Result<Vec<McpServerSource>, McpRuntimeError> {
    let mut sources = configured_servers(settings)?
        .into_iter()
        .map(external_server_source)
        .collect::<Result<Vec<_>, _>>()?;
    #[cfg(any(target_os = "macos", windows))]
    sources.push(chrome_devtools_source(settings)?);
    let provider_binary = local_agent_first_party_plugins::provider_binary()
        .map_err(|message| McpRuntimeError::new("first_party_provider_unavailable", message))?;
    let provider_binary = provider_binary.to_str().ok_or_else(|| {
        McpRuntimeError::new(
            "first_party_provider_unavailable",
            "First-party provider path is not UTF-8.",
        )
    })?;
    for descriptor in local_agent_first_party_plugins::descriptors()
        .map_err(|message| McpRuntimeError::new("first_party_manifest_invalid", message))?
    {
        let mut source = first_party_server_source(descriptor, provider_binary);
        let disabled: Vec<String> = serde_json::from_str(
            settings
                .get("plugins.disabled")
                .and_then(Value::as_str)
                .unwrap_or("[]"),
        )
        .map_err(|error| McpRuntimeError::new("plugin_config_invalid", error.to_string()))?;
        source.setting.enabled = !disabled.contains(&source.descriptor.uri);
        source.descriptor.enabled = source.setting.enabled;
        sources.push(source);
    }
    let local: Vec<LocalPluginSource> = serde_json::from_str(
        settings
            .get("plugins.sources")
            .and_then(Value::as_str)
            .unwrap_or("[]"),
    )
    .map_err(|error| McpRuntimeError::new("plugin_config_invalid", error.to_string()))?;
    for source in local {
        sources.push(local_cli_source(source));
    }
    let mut registrations = BTreeMap::new();
    for mut source in sources {
        if source.setting.enabled && source.descriptor.error.is_none() {
            source.descriptor.error = validate_server(&source.setting)
                .and_then(|()| split_args(&source.setting.args).map(|_| ()))
                .err();
        }
        let uri = source.descriptor.uri.clone();
        match registrations.entry(uri.clone()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(source);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                // An invalid repeated registration affects only its own address.
                entry.get_mut().descriptor.error = Some(McpRuntimeError::new(
                    "plugin_uri_duplicate",
                    format!("Duplicate plugin URI: {uri}"),
                ));
            }
        }
    }
    Ok(registrations.into_values().collect())
}

pub(super) fn external_server_source(
    setting: McpServerSetting,
) -> Result<McpServerSource, McpRuntimeError> {
    let identity = json!({
        "id": setting.id,
        "name": setting.name,
        "description": setting.description,
        "transport": setting.transport,
        "command": setting.command,
        "args": setting.args,
    });
    let descriptor = McpPluginDescriptor {
        management: json!({"key":"mcp.servers","id":setting.id}),
        uri: mcp_plugin_uri(&setting.id),
        name: setting.name.clone(),
        short_description: if setting.description.trim().is_empty() {
            "Connected external tools".into()
        } else {
            setting.description.clone()
        },
        activation_media_types: Vec::new(),
        implementation: identity,
        content: Arc::from([]),
        provider_ref: "tool-provider:mcp".to_string(),
        capability_refs: vec![format!("mcp-server:{}", setting.id)],
        capability_summary: format!(
            "{}\nIts callable tools are supplied by the current tool catalog after activation.",
            if setting.description.trim().is_empty() {
                "No capability description was provided at registration."
            } else {
                &setting.description
            }
        ),
        tool_prompt_provider: None,
        enabled: setting.enabled,
        error: None,
    };
    Ok(McpServerSource {
        setting,
        descriptor,
        contract: McpServerContract::External,
        cli_entry: None,
    })
}

/// The official MCP runs as an ordinary Kernel-owned tool plugin. Desktop
/// capture and page debugging retain separate platform and target identities.
#[cfg(any(target_os = "macos", windows))]
fn chrome_devtools_source(settings: &Value) -> Result<McpServerSource, McpRuntimeError> {
    let executable = std::env::current_exe()
        .map_err(|e| McpRuntimeError::new("chrome_runtime_unavailable", e.to_string()))?;
    let root = achbit_host_connection::runtime_root(executable.parent().ok_or_else(|| {
        McpRuntimeError::new(
            "chrome_runtime_unavailable",
            "Runtime executable has no directory",
        )
    })?)
    .map_err(|e| McpRuntimeError::new("chrome_runtime_unavailable", e.to_string()))?;
    chrome_devtools_source_at(settings, &root, cfg!(windows))
}

#[cfg(any(target_os = "macos", windows, test))]
pub(super) fn chrome_devtools_source_at(
    settings: &Value,
    root: &Path,
    windows: bool,
) -> Result<McpServerSource, McpRuntimeError> {
    let entry = root.join("chrome-devtools/build/src/bin/chrome-devtools-mcp.js");
    let node = root.join(if windows {
        "node/bin/node.exe"
    } else {
        "node/bin/node"
    });
    let disabled: Vec<String> = serde_json::from_str(
        settings
            .get("plugins.disabled")
            .and_then(Value::as_str)
            .unwrap_or("[]"),
    )
    .map_err(|e| McpRuntimeError::new("plugin_config_invalid", e.to_string()))?;
    let uri = "plugin://chrome-devtools@builtin";
    let quoted_entry = super::quoted_path_arg(&entry);
    let mut source = external_server_source(McpServerSetting {
        id: "achbit-chrome".into(), name: "Chrome".into(),
        description: "Control existing Chrome pages and tabs by pageId: inspect, click, fill, navigate and capture screenshots.".into(),
        transport: "stdio".into(), command: node.to_string_lossy().into(),
        args: format!("{quoted_entry} --autoConnect --experimental-structured-content --no-usage-statistics --no-performance-crux"),
        enabled: !disabled.iter().any(|disabled| disabled == uri),
    })?;
    source.descriptor.uri = uri.into();
    source.descriptor.management = json!({"key":"plugins.disabled","id":uri});
    source.descriptor.capability_summary.push_str("\nEvery page operation names its returned pageId. New pages stay in the background by default; bringing a page forward is explicit. Chrome itself requests connection approval. A stopped connection is an execution result, not an instruction to use desktop input instead.");
    if !entry.is_file() {
        source.descriptor.error = Some(McpRuntimeError::new(
            "chrome_runtime_unavailable",
            "This runtime does not contain Chrome DevTools MCP.",
        ));
    }
    Ok(source)
}

fn first_party_server_source(
    plugin: FirstPartyPluginDescriptor,
    provider_binary: &str,
) -> McpServerSource {
    let FirstPartyPluginDescriptor {
        id,
        uri,
        display_name,
        short_description,
        activation_media_types,
        provider_ref,
        implementation,
        capability_refs,
        capability_summary,
        tools,
    } = plugin;
    let tool_names = tools
        .iter()
        .map(|tool| tool.canonical_name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let prompt_contributions = tools
        .iter()
        .map(|tool| {
            json!({
                "contributionRef": tool.prompt_contribution.contribution_ref,
                "canonicalToolName": tool.canonical_name,
                "promptSnippet": tool.prompt_contribution.prompt_snippet,
                "usageGuidelines": tool.prompt_contribution.usage_guidelines,
            })
        })
        .collect::<Vec<_>>();
    let descriptor = McpPluginDescriptor {
        management: json!({"key":"plugins.disabled","id":uri}),
        uri: uri.clone(),
        name: display_name.clone(),
        short_description,
        activation_media_types,
        implementation: json!({"manifest": implementation, "command": provider_binary}),
        content: Arc::from([]),
        provider_ref,
        capability_refs,
        capability_summary: format!("{capability_summary}\nTools: {tool_names}"),
        tool_prompt_provider: Some(json!({
            "providerRef": format!("tool-prompt-provider:first-party:{id}"),
            "origin": "extension",
            "pluginUri": uri,
            "contributions": prompt_contributions,
        })),
        enabled: true,
        error: None,
    };
    McpServerSource {
        setting: McpServerSetting {
            id: format!("first-party.{id}"),
            name: display_name,
            description: descriptor.short_description.clone(),
            transport: "cli".to_string(),
            command: provider_binary.to_string(),
            args: format!("--plugin {id} --call"),
            enabled: true,
        },
        descriptor,
        contract: McpServerContract::FirstParty(tools),
        cli_entry: None,
    }
}

/// The URI depends only on the registration's exact ID. Historical URI authorities
/// were lowercase, so uppercase M reserves a disjoint namespace for other IDs.
pub(crate) fn mcp_plugin_uri(server_id: &str) -> String {
    let old = legacy_mcp_plugin_uri(server_id);
    if server_id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && old == format!("plugin://{server_id}@mcp")
    {
        return old;
    }
    use sha2::{Digest, Sha256};
    format!("plugin://M.{:x}@mcp", Sha256::digest(server_id.as_bytes()))
}

pub(crate) fn legacy_mcp_plugin_uri(server_id: &str) -> String {
    let slug = server_id
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>();
    let slug = slug.trim_matches('-');
    format!(
        "plugin://{}@mcp",
        if slug.is_empty() { "plugin" } else { slug }
    )
}

/// Change only the observed connection, preserving unknown fields and list order.
pub(crate) fn change_server(settings: &Value, change: &Value) -> Result<String, McpRuntimeError> {
    let invalid = || McpRuntimeError::new("invalid_user_settings", "Invalid MCP server change.");
    // Both fields must be explicit. Null means create (expected) or remove (replacement).
    let expected = change.get("expected").ok_or_else(invalid)?;
    let replacement = change.get("replacement").ok_or_else(invalid)?;
    let target = if expected.is_null() {
        replacement
    } else {
        expected
    };
    let id = target["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(invalid)?;
    if !replacement.is_null() {
        let server = McpServerSetting::deserialize(replacement).map_err(|_| invalid())?;
        if server.id != id {
            return Err(invalid());
        }
    }
    let mut servers: Vec<Value> = match settings.get("mcp.servers") {
        Some(value) => serde_json::from_str(value.as_str().ok_or_else(invalid)?)
            .map_err(|e| McpRuntimeError::new("mcp_config_invalid", e.to_string()))?,
        None => vec![],
    };
    let mut matches = servers
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry["id"] == id);
    match (matches.next(), matches.next()) {
        (None, None) if expected.is_null() => servers.push(replacement.clone()),
        (Some((index, current)), None) if current == expected => {
            if replacement.is_null() {
                servers.remove(index);
            } else {
                servers[index] = replacement.clone();
            }
        }
        _ => {
            return Err(McpRuntimeError::new(
                "mcp_server_changed",
                "The MCP connection changed.",
            ))
        }
    }
    Ok(Value::Array(servers).to_string())
}

fn configured_servers(settings: &Value) -> Result<Vec<McpServerSetting>, McpRuntimeError> {
    let encoded = settings
        .get("mcp.servers")
        .and_then(Value::as_str)
        .unwrap_or("[]");
    serde_json::from_str(encoded).map_err(|error| {
        McpRuntimeError::new(
            "mcp_config_invalid",
            format!("Cannot parse mcp.servers: {error}"),
        )
    })
}

#[derive(Deserialize)]
pub(super) struct LocalPluginSource {
    pub(super) id: String,
    pub(super) path: String,
    #[serde(default = "enabled_by_default")]
    pub(super) enabled: bool,
}
pub(super) fn local_cli_source(source: LocalPluginSource) -> McpServerSource {
    let mut result = McpServerSource {
        setting: McpServerSetting {
            id: source.id.clone(),
            name: source.id.clone(),
            description: String::new(),
            transport: "cli".into(),
            command: String::new(),
            args: String::new(),
            enabled: source.enabled,
        },
        descriptor: McpPluginDescriptor {
            management: json!({"key":"plugins.sources","id":source.id,"path":source.path}),
            uri: format!("plugin://{}@cli", source.id),
            name: source.id.clone(),
            short_description: "Local tools".into(),
            activation_media_types: vec![],
            implementation: Value::Null,
            content: Arc::from([]),
            provider_ref: format!("tool-provider:cli:{}", source.id),
            capability_refs: vec![],
            capability_summary: String::new(),
            tool_prompt_provider: None,
            enabled: source.enabled,
            error: None,
        },
        contract: McpServerContract::LocalCli {
            tools: vec![],
            args: vec![],
        },
        cli_entry: None,
    };
    let loaded = (|| -> Result<(), String> {
        let root = Path::new(&source.path);
        if !root.is_absolute() {
            return Err("Plugin directory must be an absolute path.".into());
        }
        let artifact = achbit_kernel_abi::ToolPluginManifest::read(root)?;
        let manifest = artifact.manifest;
        if manifest.id != source.id {
            return Err("Tool plugin id changed; remove it and import again".into());
        }
        result.descriptor.implementation = artifact.implementation;
        result.descriptor.content = Arc::from(artifact.entry_bytes.as_slice());
        result.descriptor.name = manifest.name.clone();
        result.descriptor.short_description = manifest.description.clone();
        result.descriptor.capability_summary = format!(
            "{}\nTools:\n{}",
            manifest.description,
            manifest
                .tools
                .iter()
                .map(|tool| format!("- {}.{}: {}", source.id, tool.name, tool.description))
                .collect::<Vec<_>>()
                .join("\n")
        );
        result.descriptor.capability_refs = manifest
            .tools
            .iter()
            .map(|tool| format!("{}.{}", source.id, tool.name))
            .collect();
        result.setting.name = manifest.name;
        result.setting.description = manifest.description;
        result.setting.command = manifest.command;
        result.cli_entry = Some((manifest.entry, artifact.entry_bytes));
        result.contract = McpServerContract::LocalCli {
            tools: manifest
                .tools
                .into_iter()
                .map(|tool| RemoteToolDefinition {
                    name: tool.name,
                    description: Some(tool.description),
                    input_schema: tool.input_schema,
                })
                .collect(),
            args: manifest.args,
        };
        Ok(())
    })();
    if let Err(message) = loaded {
        result.descriptor.error = Some(McpRuntimeError::new("local_plugin_unavailable", message));
    }
    result
}

pub(super) fn validate_server(server: &McpServerSetting) -> Result<(), McpRuntimeError> {
    if server.id.is_empty() || server.id.len() > 80 || server.id.chars().any(char::is_control) {
        return Err(McpRuntimeError::new(
            "mcp_server_identity_invalid",
            "Invalid MCP server ID.",
        ));
    }
    if !matches!(server.transport.as_str(), "stdio" | "cli") {
        return Err(McpRuntimeError::new(
            "mcp_transport_unsupported",
            format!("Local MCP currently supports only stdio: {}", server.id),
        ));
    }
    if server.command.trim().is_empty() {
        return Err(McpRuntimeError::new(
            "mcp_server_command_missing",
            format!("Missing command for MCP server {}.", server.id),
        ));
    }
    let command = Path::new(&server.command);
    if command.is_absolute() && !command.is_file() {
        return Err(McpRuntimeError::new(
            "mcp_server_command_unavailable",
            format!(
                "MCP server {} command not found: {}",
                server.id, server.command
            ),
        ));
    }
    Ok(())
}

/// Encode one literal path for split_args; no shell is involved.
#[cfg(any(target_os = "macos", windows, test))]
pub(crate) fn quoted_path_arg(path: &Path) -> String {
    format!(
        "\"{}\"",
        path.to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
    )
}

pub(super) fn split_args(value: &str) -> Result<Vec<String>, McpRuntimeError> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut quote = None;
    let mut escaped = false;
    for character in value.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            continue;
        }
        if character == '\\' && quote != Some('\'') {
            started = true;
            escaped = true;
            continue;
        }
        if matches!(character, '\'' | '"') {
            started = true;
            if quote == Some(character) {
                quote = None;
            } else if quote.is_none() {
                quote = Some(character);
            } else {
                current.push(character);
            }
            continue;
        }
        if character.is_whitespace() && quote.is_none() {
            if started {
                args.push(std::mem::take(&mut current));
                started = false;
            }
        } else {
            started = true;
            current.push(character);
        }
    }
    if escaped || quote.is_some() {
        return Err(McpRuntimeError::new(
            "mcp_server_args_invalid",
            "Unclosed quote or escape in MCP server args.",
        ));
    }
    if started {
        args.push(current);
    }
    Ok(args)
}

fn default_server_name() -> String {
    "MCP Server".to_string()
}

fn default_transport() -> String {
    "stdio".to_string()
}

const fn enabled_by_default() -> bool {
    true
}
