use super::{ConversationError, PlanRef, SessionProjection};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentSettings {
    pub enabled: bool,
    pub profile_id: String,
    pub reasoning_effort: String,
    pub max_concurrent: u64,
    pub max_calls_per_run: u64,
    pub max_members_per_session: u64,
    pub allow_member_analysis: bool,
    pub allow_full_configuration: bool,
    pub presets: String,
}

impl AgentSettings {
    pub fn validate(&self) -> Result<(), String> {
        if self.profile_id.trim() != self.profile_id
            || self.profile_id.chars().any(char::is_control)
            || !matches!(
                self.reasoning_effort.as_str(),
                "" | "low" | "medium" | "high" | "xhigh" | "max"
            )
            || [
                self.max_concurrent,
                self.max_calls_per_run,
                self.max_members_per_session,
            ]
            .iter()
            .any(|value| *value == 0 || *value > 9_007_199_254_740_991)
            || !serde_json::from_str::<Value>(&self.presets).is_ok_and(|value| value.is_array())
        {
            return Err("subagent settings are invalid".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingAgentDecision {
    pub agent_session_id: String,
    pub display_name: String,
    pub run_id: String,
    pub plan: Option<PlanRef>,
    pub interaction_ids: Vec<String>,
    pub approval: Option<PendingAgentApproval>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingAgentApproval {
    pub approval_id: String,
    pub call_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentCapabilities {
    pub messaging: AgentMessaging,
    pub continuation: bool,
    pub delegation: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum AgentMessaging {
    Enabled(bool),
    Scope(AgentMessagingScope),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentMessagingScope {
    Parent,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentContext {
    pub peer_group: Option<String>,
    pub helpers: Option<Vec<Value>>,
    pub capabilities: AgentCapabilities,
    pub configuration: Option<AgentConfiguration>,
    pub model: Option<AgentModelConfiguration>,
    pub owner_session_id: String,
    pub parent_session_id: String,
    pub parent_run_id: String,
    pub parent_call_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentContributionSelection {
    pub id: String,
    pub parameters: Option<serde_json::Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentConfiguration {
    pub context: AgentContributionSelection,
    pub compaction: AgentContributionSelection,
    pub controls: AgentContributionSelection,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentModelConfiguration {
    pub profile_id: String,
    pub model: String,
    pub reasoning_effort: Option<String>,
    pub thinking: Option<String>,
    pub parameters: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentTaskDelivery {
    Wait,
    Async,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentTaskOutcome {
    Completed,
    Failed,
    Cancelled,
    Indeterminate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentTaskStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
    Indeterminate,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTaskResult {
    pub outcome: AgentTaskOutcome,
    pub content: Option<String>,
    pub error: Option<ConversationError>,
    pub final_message_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTaskProjection {
    pub helper_id: Option<String>,
    pub task_id: String,
    pub agent_session_id: String,
    pub capabilities: AgentCapabilities,
    pub display_name: String,
    pub text: String,
    pub delivery: AgentTaskDelivery,
    pub parent_run_id: String,
    pub child_run_id: Option<String>,
    pub status: AgentTaskStatus,
    pub result: Option<AgentTaskResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentChildProjection {
    pub agent_session_id: String,
    pub display_name: String,
    pub capabilities: AgentCapabilities,
    pub closed: bool,
}

impl SessionProjection {
    pub(super) fn validate_agents(&self) -> Result<(), String> {
        if self.agent_context.as_ref().is_some_and(|context| {
            [
                &context.owner_session_id,
                &context.parent_session_id,
                &context.parent_run_id,
                &context.parent_call_id,
            ]
            .iter()
            .any(|id| id.is_empty())
        }) || self.agent_tasks.as_ref().is_some_and(|tasks| {
            tasks.iter().any(|task| {
                [&task.task_id, &task.agent_session_id, &task.parent_run_id]
                    .iter()
                    .any(|id| id.is_empty())
                    || task.display_name.trim().is_empty()
                    || task.text.trim().is_empty()
                    || task.child_run_id.as_ref().is_some_and(|id| id.is_empty())
                    || task
                        .result
                        .as_ref()
                        .and_then(|result| result.final_message_id.as_ref())
                        .is_some_and(|id| id.is_empty())
            })
        }) || self.agent_children.as_ref().is_some_and(|children| {
            children.iter().any(|child| {
                child.agent_session_id.is_empty() || child.display_name.trim().is_empty()
            })
        }) || self
            .pending_agent_decisions
            .iter()
            .flatten()
            .any(|decision| {
                decision.agent_session_id.is_empty()
                    || decision.display_name.trim().is_empty()
                    || decision.run_id.is_empty()
                    || decision.interaction_ids.iter().any(String::is_empty)
                    || decision
                        .plan
                        .as_ref()
                        .is_some_and(|plan| plan.plan_id.is_empty() || plan.revision == 0)
                    || decision.approval.as_ref().is_some_and(|approval| {
                        approval.approval_id.is_empty() || approval.call_id.is_empty()
                    })
                    || (decision.plan.is_none()
                        && decision.approval.is_none()
                        && decision.interaction_ids.is_empty())
            })
        {
            return Err("shared Agent projection is invalid".into());
        }
        Ok(())
    }
}
