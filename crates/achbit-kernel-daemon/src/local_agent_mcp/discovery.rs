//! Discover one server's tools and bind them to the plugin's public contract.
use super::sources::{split_args, McpServerContract};
use super::{
    McpClient, McpRuntimeError, McpServerSource, McpTool, McpToolBindingRequirement,
    McpToolEffectScope, RemoteToolDefinition, ToolClient, ToolInstance, MAX_MCP_TOOLS,
};
use crate::local_agent_cli::CliClient;
use crate::local_agent_first_party_plugins::{FirstPartyToolBinding, FirstPartyToolEffect};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

pub(super) struct DiscoveredTools {
    pub(super) client: ToolClient,
    pub(super) definitions: Vec<RemoteToolDefinition>,
    pub(super) revision: usize,
}

pub(super) fn discover_tools(
    server: &McpServerSource,
    session_workdir: Option<&Path>,
) -> Result<DiscoveredTools, McpRuntimeError> {
    if server.setting.transport == "cli" {
        let (definitions, args, reader) = match &server.contract {
            McpServerContract::FirstParty { tools, reader } => (
                tools
                    .iter()
                    .map(|tool| RemoteToolDefinition {
                        name: tool.remote_name.clone(),
                        description: Some(tool.description.clone()),
                        input_schema: tool.input_schema.clone(),
                    })
                    .collect(),
                split_args(&server.setting.args)?,
                Some(reader.clone().ok_or_else(|| {
                    McpRuntimeError::new(
                        "native_plugin_unavailable",
                        "Missing native plugin binding.",
                    )
                })?),
            ),
            McpServerContract::LocalCli { tools, args } => (tools.clone(), args.clone(), None),
            McpServerContract::External => {
                return Err(McpRuntimeError::new(
                    "cli_manifest_missing",
                    "CLI tools require a local manifest",
                ));
            }
        };

        return Ok(DiscoveredTools {
            client: ToolClient::Cli(CliClient {
                command: server.setting.command.clone(),
                args,
                entry: server.cli_entry.clone(),
                reader,
            }),
            definitions,
            revision: 0,
        });
    }
    let workspace = if server.descriptor.uri == "plugin://chrome-devtools@builtin" {
        Some(session_workdir.ok_or_else(|| {
            McpRuntimeError::new(
                "mcp_session_workdir_missing",
                "Chrome file tools require a private session working directory.",
            )
        })?)
    } else {
        None
    };
    let client = McpClient::start(&server.setting, workspace)?;
    let revision = client.tools_revision();
    let definitions = client.list_tools()?;

    Ok(DiscoveredTools {
        client: ToolClient::Mcp(client),
        definitions,
        revision,
    })
}

pub(super) fn append_tools(
    tools: &mut BTreeMap<(String, String), McpTool>,
    server: &McpServerSource,
    plugin_instance_ref: &str,
    instance: &Arc<ToolInstance>,
    definitions: Vec<RemoteToolDefinition>,
) -> Result<(), McpRuntimeError> {
    for definition in definitions {
        let mut contract = tool_contract(server, &definition)?;
        if server.descriptor.uri == "plugin://chrome-devtools@builtin"
            && definition.name == "new_page"
        {
            contract.input_schema["properties"]["background"]["description"] = json!(
                "Open in the background by default. Set false explicitly to bring the page forward."
            );
        }
        let public_name = contract.public_name;
        let tool = McpTool {
            public_name,
            previous_catalog_name: None,
            remote_name: definition.name.clone(),
            description: contract.description,
            input_schema: contract.input_schema,
            target: contract
                .logical_target
                .unwrap_or_else(|| format!("{}: {}", server.setting.name, definition.name)),
            plugin_uri: server.descriptor.uri.clone(),
            plugin_instance_ref: plugin_instance_ref.to_owned(),
            provider_ref: contract.provider_ref,
            contribution_ref: contract.contribution_ref,
            effect_scope: contract.effect_scope,
            binding_requirement: contract.binding_requirement,
            instance: Arc::clone(instance),
            reader: super::reader_resources::Reader::from_contract(
                &server.contract,
                &definition.name,
            ),
        };
        if tools
            .insert(
                (server.descriptor.uri.clone(), definition.name.clone()),
                tool,
            )
            .is_some()
        {
            return Err(McpRuntimeError::new(
                "mcp_tool_duplicate",
                format!(
                    "{} declared tool {} more than once.",
                    server.descriptor.uri, definition.name
                ),
            ));
        }
        if tools.len() > MAX_MCP_TOOLS {
            return Err(McpRuntimeError::new(
                "mcp_tool_limit_exceeded",
                format!("MCP tool count exceeds initial limit {MAX_MCP_TOOLS}"),
            ));
        }
    }
    Ok(())
}

pub(super) struct McpToolContract {
    pub(super) public_name: String,
    description: String,
    input_schema: Value,
    provider_ref: String,
    pub(super) contribution_ref: String,
    effect_scope: McpToolEffectScope,
    logical_target: Option<String>,
    binding_requirement: McpToolBindingRequirement,
}

pub(super) fn tool_contract(
    server: &McpServerSource,
    definition: &RemoteToolDefinition,
) -> Result<McpToolContract, McpRuntimeError> {
    match &server.contract {
        McpServerContract::External | McpServerContract::LocalCli { .. } => {
            let server_name = normalized_name(&server.setting.id);
            let remote_name = normalized_name(&definition.name);
            let contribution_name = format!("mcp.{server_name}.{remote_name}");
            let public_name = if server.setting.transport == "cli" {
                format!("{}.{}", server.setting.id, definition.name)
            } else {
                contribution_name.clone()
            };
            if remote_name.is_empty() || public_name.len() > 128 {
                return Err(McpRuntimeError::new(
                    "mcp_tool_name_invalid",
                    format!("Cannot map MCP tool name: {}", definition.name),
                ));
            }
            Ok(McpToolContract {
                public_name,
                description: definition
                    .description
                    .clone()
                    .unwrap_or_else(|| format!("MCP tool {}", definition.name)),
                input_schema: definition.input_schema.clone(),
                provider_ref: server.descriptor.provider_ref.clone(),
                contribution_ref: format!("tool-contribution:mcp:{contribution_name}"),
                effect_scope: McpToolEffectScope::External,
                logical_target: None,
                binding_requirement: McpToolBindingRequirement::None,
            })
        }
        McpServerContract::FirstParty { tools, .. } => {
            let tool = tools
                .iter()
                .find(|tool| tool.remote_name == definition.name)
                .expect("validated first-party tool set");
            Ok(McpToolContract {
                public_name: tool.canonical_name.clone(),
                description: tool.description.clone(),
                input_schema: tool.input_schema.clone(),
                provider_ref: server.descriptor.provider_ref.clone(),
                contribution_ref: tool.tool_contribution_ref.clone(),
                effect_scope: match tool.effect {
                    FirstPartyToolEffect::NetworkRead => McpToolEffectScope::Network,
                    FirstPartyToolEffect::External => McpToolEffectScope::External,
                    FirstPartyToolEffect::WorkspaceRead => McpToolEffectScope::WorkspaceRead,
                },
                logical_target: tool.logical_target.clone(),
                binding_requirement: match &tool.binding {
                    FirstPartyToolBinding::None => McpToolBindingRequirement::None,
                    FirstPartyToolBinding::WorkspacePath { argument } => {
                        McpToolBindingRequirement::WorkspacePath {
                            argument: argument.clone(),
                        }
                    }
                },
            })
        }
    }
}

fn normalized_name(value: &str) -> String {
    value
        .chars()
        .filter_map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                Some(character)
            } else if character == '/' || character.is_whitespace() {
                Some('_')
            } else {
                None
            }
        })
        .collect()
}
