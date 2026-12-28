use super::*;

impl TuiApp {
    pub fn agent_picker_open(&self) -> bool {
        self.agent_picker.is_some()
    }

    pub fn close_agent_picker(&mut self) {
        self.agent_picker = None;
    }

    pub fn viewing_agent(&self) -> bool {
        !self.agent_return_views.is_empty()
    }

    pub fn agent_entries(&self) -> Vec<(String, String, bool)> {
        let Some(projection) = &self.projection else {
            return Vec::new();
        };
        let mut members = Vec::new();
        for child in projection.agent_children.iter().flatten() {
            members.push((
                child.agent_session_id.clone(),
                child.display_name.clone(),
                child.closed,
            ));
        }
        for task in projection.agent_tasks.iter().flatten() {
            if !members
                .iter()
                .any(|(id, _, _)| *id == task.agent_session_id)
            {
                members.push((
                    task.agent_session_id.clone(),
                    task.display_name.clone(),
                    false,
                ));
            }
        }
        for decision in projection.pending_agent_decisions.iter().flatten() {
            if !members
                .iter()
                .any(|(id, _, _)| *id == decision.agent_session_id)
            {
                members.push((
                    decision.agent_session_id.clone(),
                    decision.display_name.clone(),
                    false,
                ));
            }
        }
        members
            .into_iter()
            .enumerate()
            .map(|(index, (id, name, closed))| {
                let task = projection
                    .agent_tasks
                    .iter()
                    .flatten()
                    .rev()
                    .find(|task| task.agent_session_id == id);
                let status = if projection
                    .pending_agent_decisions
                    .iter()
                    .flatten()
                    .any(|decision| decision.agent_session_id == id)
                {
                    "agent.team.needsInput"
                } else if task.is_some_and(|t| t.status == AgentTaskStatus::Indeterminate) {
                    "agent.team.status.indeterminate"
                } else if closed {
                    "agent.team.closed"
                } else {
                    match task {
                        Some(task) if task.status == AgentTaskStatus::Failed => {
                            if task.capabilities.continuation {
                                "agent.team.status.idle"
                            } else {
                                "agent.team.status.ended"
                            }
                        }
                        Some(task) => agent_status_key(task.status),
                        None => "agent.team.status.idle",
                    }
                };
                let label = format!(
                    "{}. {} · {}",
                    index + 1,
                    name,
                    self.host.language.text(status)
                );
                (id, label, self.agent_picker == Some(index))
            })
            .collect()
    }

    pub fn agent_picker_move(&mut self, delta: isize) {
        let count = self.agent_entries().len();
        if let Some(selected) = self.agent_picker.as_mut().filter(|_| count > 0) {
            *selected = (*selected as isize + delta).rem_euclid(count as isize) as usize;
        }
    }

    pub async fn select_agent(&mut self) {
        let Some((id, label, _)) = self
            .agent_picker
            .and_then(|index| self.agent_entries().get(index).cloned())
        else {
            return;
        };
        match self.client.conversation_projection(&id).await {
            Ok(child) => self.enter_agent(child, &label),
            Err(error) => {
                self.input_failed = true;
                self.status = error.to_string();
            }
        }
    }

    pub(super) fn enter_agent(&mut self, child: SessionProjection, label: &str) {
        if let Some(projection) = self.projection.take() {
            self.agent_return_views.push(AgentReturnView {
                projection,
                input: std::mem::take(&mut self.input),
                next_message_profile_id: self.next_message_profile_id.take(),
                transcript_scroll: self.transcript_scroll.get(),
                tool_folds: std::mem::take(&mut self.tool_folds),
            });
        }
        self.replace_projection(Some(child));
        self.model_picker = None;
        self.interrupt_key = Interrupt::default();
        self.mentions.close();
        self.approval_menu.close();
        self.agent_picker = None;
        self.command_picker = None;
        self.transcript_scroll.set(None);
        self.detail_preview = None;
        self.resource_preview = None;
        self.context_open = false;
        self.tasks_open = false;
        self.status = format!(
            "{} · {}",
            label,
            self.host.language.text("tui.agentBackHint")
        );
    }

    pub fn back_from_agent(&mut self) {
        if let Some(parent) = self.agent_return_views.pop() {
            self.replace_projection(Some(parent.projection));
            self.input = parent.input;
            self.next_message_profile_id = parent.next_message_profile_id;
            self.model_picker = None;
            self.mentions.close();
            self.approval_menu.close();
            self.interrupt_key = Interrupt::default();
            self.command_picker = None;
            self.transcript_scroll.set(parent.transcript_scroll);
            self.tool_folds = parent.tool_folds;
            self.detail_preview = None;
            self.resource_preview = None;
            self.context_open = false;
            self.tasks_open = false;
            self.status = self.projection_label();
        }
    }

    pub fn agent_status(&self) -> String {
        let Some(projection) = &self.projection else {
            return String::new();
        };
        let mut counts = std::collections::BTreeMap::new();
        let mut seen = HashSet::new();
        for task in projection.agent_tasks.iter().flatten().rev() {
            if seen.insert(&task.agent_session_id)
                && task.status == achbit_kernel_client::AgentTaskStatus::Running
            {
                *counts
                    .entry(agent_status_key(task.status))
                    .or_insert(0usize) += 1;
            }
        }
        if counts.is_empty() {
            return String::new();
        }
        format!(
            "{} · {} · /agents",
            self.host.language.text("agent.team.title"),
            counts
                .into_iter()
                .map(|(status, count)| format!("{} {}", count, self.host.language.text(status)))
                .collect::<Vec<_>>()
                .join(" · ")
        )
    }
}
