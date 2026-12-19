use super::{SessionProjection, SessionTimelineItem, SESSION_PROJECTION_VERSION};
use std::collections::{HashMap, HashSet};

impl SessionProjection {
    pub fn validate(&self) -> Result<(), String> {
        self.validate_identity()?;
        self.validate_agents()?;
        self.validate_provider_attempts()?;
        self.validate_context_handoff()?;
        self.validate_run_timings()?;
        self.validate_bindings()?;
        self.validate_run()?;
        self.validate_assistant_draft()?;
        self.validate_messages()?;
        self.validate_decisions()?;
        self.validate_plans()?;
        self.validate_usage()?;
        self.validate_activities()?;
        self.validate_timeline()
    }

    fn validate_identity(&self) -> Result<(), String> {
        if self.schema_version != SESSION_PROJECTION_VERSION || self.session_id.is_empty() {
            return Err("shared Session projection identity is invalid".to_string());
        }
        if let Some(settings) = &self.subagent_settings {
            settings.validate()?;
        }
        Ok(())
    }

    fn validate_bindings(&self) -> Result<(), String> {
        let mut workspace_ids = HashSet::new();
        if self.workspace_bindings.iter().any(|binding| {
            binding.workspace_id.is_empty()
                || binding.display_name.is_empty()
                || !workspace_ids.insert(binding.workspace_id.as_str())
        }) {
            return Err("shared Session projection workspace bindings are invalid".to_string());
        }
        let mut directory_index_ids = HashSet::new();
        if self.session_directory_indexes.iter().any(|binding| {
            binding.workspace_id.is_empty()
                || binding.display_name.is_empty()
                || !workspace_ids.contains(binding.workspace_id.as_str())
                || !directory_index_ids.insert(binding.workspace_id.as_str())
        }) {
            return Err("shared Session projection directory indexes are invalid".to_string());
        }
        Ok(())
    }

    fn validate_timeline(&self) -> Result<(), String> {
        // Consume borrowed keys once. This rejects both duplicate links and
        // incomplete projections without repeatedly scanning entire transcripts.
        let mut messages = HashMap::new();
        let mut duplicate = false;
        for message in &self.messages {
            if matches!(message.role.as_str(), "user" | "assistant") {
                duplicate |= messages
                    .insert(message.message_id.as_str(), message.role.as_str())
                    .is_some();
            }
        }
        let mut narratives: HashMap<_, _> = self
            .narratives
            .iter()
            .map(|n| (n.narrative_id.as_str(), n.provider_request_id.as_str()))
            .collect();
        duplicate |= narratives.len() != self.narratives.len();
        let mut plans: HashSet<_> = self
            .plans
            .iter()
            .map(|plan| (plan.plan_id.as_str(), plan.revision))
            .collect();
        let mut activities: HashMap<_, _> = self
            .activities
            .iter()
            .filter(|a| {
                matches!(
                    a.kind.as_str(),
                    "tool" | "providerHosted" | "approval" | "interaction" | "agent"
                )
            })
            .map(|a| (a.activity_id.as_str(), a.kind.as_str()))
            .collect();
        let mut timeline_ids = HashSet::new();
        for item in &self.timeline {
            let valid = match item {
                SessionTimelineItem::Message {
                    message_id,
                    stream_id,
                    ..
                } => match messages.remove(message_id.as_str()) {
                    Some("assistant") => stream_id.as_deref().is_some_and(|id| !id.is_empty()),
                    Some("user") => stream_id.is_none(),
                    _ => false,
                },
                SessionTimelineItem::Narrative {
                    provider_request_id,
                    narrative_id,
                    stream_id,
                    ..
                } => {
                    !provider_request_id.is_empty()
                        && !stream_id.is_empty()
                        && narratives.remove(narrative_id.as_str())
                            == Some(provider_request_id.as_str())
                }
                SessionTimelineItem::Plan {
                    provider_request_id,
                    plan_id,
                    revision,
                    ..
                } => {
                    !provider_request_id.is_empty() && plans.remove(&(plan_id.as_str(), *revision))
                }
                SessionTimelineItem::ToolGroup {
                    provider_request_id,
                    activity_ids,
                    ..
                } => {
                    !provider_request_id.as_deref().is_some_and(str::is_empty)
                        && !activity_ids.is_empty()
                        && activity_ids.iter().all(|id| {
                            activities.remove(id.as_str()).is_some_and(|kind| {
                                provider_request_id.is_some() || kind == "agent"
                            })
                        })
                }
            };
            if !valid
                || item.timeline_id().is_empty()
                || item.sequence() == 0
                || item.sequence() > self.revision
                || !timeline_ids.insert(item.timeline_id())
            {
                return Err(
                    "shared Session projection has an invalid canonical timeline".to_string(),
                );
            }
        }
        if duplicate
            || !messages.is_empty()
            || !narratives.is_empty()
            || !plans.is_empty()
            || !activities.is_empty()
        {
            return Err("shared Session projection canonical timeline is incomplete".to_string());
        }
        Ok(())
    }
}
