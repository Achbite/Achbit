use super::{
    is_normalized_logical_path, ConversationError, ErrorDiagnostics, FileChangeProjection,
    SessionProjection,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentActivityProjection {
    pub agent_session_id: String,
    pub task_id: Option<String>,
    pub phase: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityProjection {
    pub activity_id: String,
    pub kind: String,
    pub status: String,
    pub label: String,
    pub run_id: String,
    pub call_id: Option<String>,
    pub sequence: u64,
    pub started_at: Option<String>,
    pub live_output: Option<ToolOutputProjection>,
    pub tool: Option<ToolActivityProjection>,
    pub input_rejection: Option<ToolInputRejectionProjection>,
    pub not_executed: Option<ToolNotExecutedProjection>,
    pub interruption: Option<ConversationError>,
    pub provider_hosted: Option<ProviderHostedActivityProjection>,
    pub agent: Option<AgentActivityProjection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolOutputProjection {
    pub stdout: String,
    pub stderr: String,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolInputRejectionProjection {
    pub code: String,
    pub message: String,
    pub diagnostics: Option<ErrorDiagnostics>,
    pub issues: Vec<ToolInputIssueProjection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolNotExecutedProjection {
    pub reason: String,
    pub predecessor_call_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolInputIssueProjection {
    pub path: String,
    pub rule: String,
    pub message: String,
    pub expected: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderHostedActivityProjection {
    pub provider_tool_type: String,
    pub provider_call_id: String,
    #[serde(default, deserialize_with = "deserialize_hosted_search_action")]
    pub action: Option<serde_json::Map<String, Value>>,
}

// Missing details are allowed; an explicitly supplied value must be an object.
pub(super) fn deserialize_hosted_search_action<'de, D>(
    deserializer: D,
) -> Result<Option<serde_json::Map<String, Value>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    serde_json::Map::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolActivityProjection {
    pub record_id: Option<String>,
    pub operation: String,
    pub error: Option<ConversationError>,
    pub projection_error: Option<ConversationError>,
    pub resources: Vec<ActivityResourceProjection>,
    pub shell: Option<ShellActivityProjection>,
    #[serde(default)]
    pub shell_intents: Vec<ShellCommandIntent>,
    pub process: Option<ProcessActivityProjection>,
    #[serde(default)]
    pub file_changes: Vec<FileChangeProjection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCommandIntent {
    pub kind: String,
    pub targets: Vec<String>,
    pub query: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessActivityProjection {
    pub job_id: String,
    pub blocking: Option<bool>,
    pub command: String,
    pub output: ToolOutputProjection,
    pub result: Option<ProcessActivityResult>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessActivityResult {
    pub exit_code: Option<i64>,
    pub duration_ms: u64,
    pub timed_out: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellActivityProjection {
    pub command: String,
    pub cwd: String,
    pub execution_scope: String,
    pub terminal: bool,
    pub result: Option<ShellActivityResultProjection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShellActivityResultProjection {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i64>,
    pub success: bool,
    pub timed_out: bool,
    pub truncated: bool,
    pub captured_bytes: u64,
    pub duration_ms: u64,
    pub environment: ShellExecutionEnvironmentProjection,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShellExecutionEnvironmentProjection {
    pub shell: String,
    pub interactive: bool,
    pub execution_scope: String,
    pub terminal: bool,
    pub path_source: String,
    pub write_scope: String,
    pub home_writable: bool,
    pub network_access: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityResourceProjection {
    pub kind: String,
    pub label: String,
    pub workspace_id: Option<String>,
    pub logical_path: Option<String>,
    pub uri: Option<String>,
}

impl SessionProjection {
    pub(super) fn validate_activities(&self) -> Result<(), String> {
        let mut activity_ids = HashSet::new();
        if self.activities.iter().any(|activity| {
            activity.activity_id.is_empty()
                || activity.label.is_empty()
                || activity.run_id.is_empty()
                || activity.sequence == 0
                || activity.sequence > self.revision
                || !activity_ids.insert(activity.activity_id.as_str())
                || !matches!(
                    activity.kind.as_str(),
                    "run"
                        | "tool"
                        | "providerHosted"
                        | "approval"
                        | "interaction"
                        | "agent"
                        | "plan"
                )
                || (activity.kind == "agent") != activity.agent.is_some()
                || activity
                    .agent
                    .as_ref()
                    .is_some_and(|agent| self.invalid_agent_activity(agent, &activity.run_id))
                || !matches!(
                    activity.status.as_str(),
                    "active"
                        | "requested"
                        | "waiting"
                        | "completed"
                        | "denied"
                        | "rejected"
                        | "failed"
                        | "cancelled"
                        | "indeterminate"
                )
                || invalid_tool_execution(activity)
                || activity.kind != "providerHosted" && activity.provider_hosted.is_some()
                || activity.kind == "providerHosted"
                    && activity.provider_hosted.as_ref().is_none_or(|hosted| {
                        hosted.provider_tool_type != "web_search"
                            || hosted.provider_call_id.is_empty()
                    })
                || activity
                    .tool
                    .as_ref()
                    .is_some_and(|tool| invalid_tool_activity(tool, &activity.status))
        }) {
            return Err("shared Session projection has invalid canonical activities".to_string());
        }
        Ok(())
    }

    fn invalid_agent_activity(&self, agent: &AgentActivityProjection, run_id: &str) -> bool {
        if agent.phase == "updated" {
            agent.task_id.is_some()
                || self
                    .agent_children
                    .iter()
                    .flatten()
                    .all(|child| child.agent_session_id != agent.agent_session_id)
        } else {
            !matches!(agent.phase.as_str(), "started" | "completed")
                || self.agent_tasks.iter().flatten().all(|task| {
                    Some(&task.task_id) != agent.task_id.as_ref()
                        || task.agent_session_id != agent.agent_session_id
                        || task.parent_run_id != run_id
                })
        }
    }
}

fn invalid_tool_execution(activity: &ActivityProjection) -> bool {
    activity.kind == "tool" && activity.call_id.as_deref().is_none_or(str::is_empty)
        || activity.started_at.as_ref().is_some_and(|started| {
            activity.kind != "tool"
                || started.is_empty()
                || !started.bytes().all(|byte| byte.is_ascii_digit())
                || started.parse::<u64>().is_err()
        })
        || activity.live_output.is_some()
            && (activity.kind != "tool"
                || activity.status != "active"
                || activity.started_at.is_none())
        || activity.kind != "tool" && activity.tool.is_some()
        || (activity.kind == "tool"
            && activity.status == "rejected"
            && activity.not_executed.is_none())
            != activity.input_rejection.is_some()
        || activity.status == "rejected" && activity.tool.is_some()
        || activity.not_executed.as_ref().is_some_and(|disposition| {
            activity.kind != "tool"
                || activity.tool.is_some()
                || activity.started_at.is_some()
                || activity.input_rejection.is_some()
                || activity.interruption.is_some()
                || match disposition.reason.as_str() {
                    "cancelled" => {
                        activity.status != "cancelled" || disposition.predecessor_call_id.is_some()
                    }
                    "approvalRequired" => {
                        activity.status != "rejected" || disposition.predecessor_call_id.is_some()
                    }
                    "dependencyFailed" | "dependencyPending" => {
                        activity.status != "rejected"
                            || disposition
                                .predecessor_call_id
                                .as_deref()
                                .is_none_or(str::is_empty)
                    }
                    _ => true,
                }
        })
        || activity.interruption.as_ref().is_some_and(|error| {
            activity.kind != "tool"
                || activity.status != "indeterminate"
                || activity.tool.is_some()
                || error.code.is_empty()
                || error.message.is_empty()
        })
        || activity.input_rejection.as_ref().is_some_and(|error| {
            error.code.is_empty()
                || error.message.is_empty()
                || error.issues.is_empty()
                || error.issues.iter().any(|issue| {
                    issue.path.is_empty() || issue.rule.is_empty() || issue.message.is_empty()
                })
        })
}

fn invalid_tool_activity(tool: &ToolActivityProjection, status: &str) -> bool {
    tool.operation.is_empty()
        || tool
            .error
            .as_ref()
            .is_some_and(|error| error.code.is_empty() || error.message.is_empty())
        || tool
            .projection_error
            .as_ref()
            .is_some_and(|error| error.code.is_empty() || error.message.is_empty())
        || tool.shell.as_ref().is_some_and(|shell| {
            !matches!(tool.operation.as_str(), "bash" | "powershell")
                || shell.command.trim().is_empty()
                || !is_normalized_logical_path(&shell.cwd)
                || !matches!(shell.execution_scope.as_str(), "workspace" | "host")
                || shell.result.as_ref().is_some_and(|result| {
                    !valid_shell_execution_environment(&result.environment)
                        || result.environment.execution_scope != shell.execution_scope
                        || result.environment.terminal != shell.terminal
                        || result.success && (result.timed_out || result.exit_code != Some(0))
                })
        })
        || tool.process.as_ref().is_some_and(|process| {
            process.job_id.is_empty() || process.command.is_empty() || tool.shell.is_some()
        })
        || tool.process.is_none()
            && matches!(tool.operation.as_str(), "bash" | "powershell")
            && (tool.shell.is_none() && tool.projection_error.is_none()
                || tool.shell.as_ref().is_some_and(|shell| match status {
                    "completed" => shell.result.is_none(),
                    "failed" | "indeterminate" => false,
                    _ => shell.result.is_some(),
                }))
        || tool.resources.iter().any(invalid_activity_resource)
}

fn invalid_activity_resource(resource: &ActivityResourceProjection) -> bool {
    resource.label.is_empty()
        || match resource.kind.as_str() {
            "workspacePath" => {
                resource
                    .workspace_id
                    .as_deref()
                    .is_none_or(|workspace_id| workspace_id.is_empty())
                    || resource
                        .logical_path
                        .as_deref()
                        .is_none_or(|path| !is_normalized_logical_path(path))
                    || resource.uri.is_some()
            }
            "url" => {
                resource.workspace_id.is_some()
                    || resource.logical_path.is_some()
                    || resource.uri.as_deref().is_none_or(|uri| {
                        !uri.starts_with("http://") && !uri.starts_with("https://")
                    })
            }
            "logicalTarget" => {
                resource.workspace_id.is_some()
                    || resource.logical_path.is_some()
                    || resource.uri.is_some()
            }
            _ => true,
        }
}

fn valid_shell_execution_environment(environment: &ShellExecutionEnvironmentProjection) -> bool {
    !environment.shell.trim().is_empty()
        && matches!(environment.execution_scope.as_str(), "workspace" | "host")
        && environment.interactive == environment.terminal
        && !environment.path_source.trim().is_empty()
        && !environment.write_scope.trim().is_empty()
}
