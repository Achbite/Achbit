use super::*;

impl TuiApp {
    pub(super) async fn submit_contextual_input(&mut self, text: &str) {
        if let Err(error) = self.ensure_session().await {
            self.input_failed = true;
            self.status = error;
            return;
        }
        // Resolve the input against current facts, not the last display poll.
        if let Some(projection) = self.projection.as_ref() {
            match self
                .client
                .conversation_projection(&projection.session_id)
                .await
            {
                Ok(current) => {
                    let check = crate::conversation_input::check_reply_refresh(
                        self.host.language,
                        projection,
                        &current,
                        text,
                    );
                    self.replace_projection(Some(current));
                    if let Err(error) = check {
                        self.input_failed = true;
                        self.status = error;
                        return;
                    }
                }
                Err(error) => {
                    self.input_failed = true;
                    self.status = error.to_string();
                    return;
                }
            }
        }
        let Some(projection) = self.projection.as_ref() else {
            self.input_failed = true;
            self.status = self
                .host
                .language
                .text("tui.sessionNotInitialized")
                .to_string();
            return;
        };
        let child = match crate::conversation_input::child_reply_projection(
            self.host.language,
            &self.client,
            projection,
            text,
        )
        .await
        {
            Ok(child) => child,
            Err(error) => {
                self.input_failed = true;
                self.status = error;
                return;
            }
        };
        let target = child.as_ref().unwrap_or(projection);
        let session_id = target.session_id.clone();
        let mut command = match self.contextual_input_command(target, text) {
            Ok(command) => command,
            Err(error) => {
                self.input_failed = true;
                self.status = error;
                return;
            }
        };
        if self.viewing_agent() && command["type"] == "message.submit" {
            self.input_failed = true;
            self.status = self.host.language.text("tui.agentReadOnly").into();
            return;
        }
        let consumes_plugins = matches!(
            command["type"].as_str(),
            Some("message.submit" | "context.focus")
        );
        if consumes_plugins && self.input.draft.files().next().is_some() {
            if let Err(error) = crate::terminal_mentions::attach(
                self.host.language,
                &self.client,
                target,
                &self.input.draft,
                &mut command,
            )
            .await
            {
                self.input_failed = true;
                self.status = error;
                return;
            }
        }
        let remembered = if self.input.text() == text {
            self.input.draft.clone()
        } else {
            Draft::from_text(text.to_owned())
        };
        if self
            .submit_command(
                &session_id,
                command,
                self.host.language.text("tui.messageSubmitFailed"),
            )
            .await
            && consumes_plugins
        {
            self.input.remember(remembered);
            self.clear_plugin_selections();
        }
    }

    pub(super) fn contextual_input_command(
        &self,
        projection: &SessionProjection,
        text: &str,
    ) -> Result<serde_json::Value, String> {
        let plugins: Vec<_> = self.input.draft.plugins().cloned().collect();
        crate::conversation_input::contextual_input_command(
            self.host.language,
            projection,
            text,
            &new_id("command"),
            self.next_message_profile_id.as_deref(),
            &[],
            if crate::conversation_input::consumes_plugin_selections(text) {
                &plugins
            } else {
                &[]
            },
        )
    }

    pub async fn cancel_plan(&mut self) {
        let Some(projection) = self.projection.as_ref() else {
            self.input_failed = true;
            self.status = self
                .host
                .language
                .text("tui.sessionNotInitialized")
                .to_string();
            return;
        };
        let Some(plan) = projection.pending_plan.as_ref() else {
            self.clear_input();
            self.input_failed = true;
            self.status = self.host.language.text("tui.noPendingPlan").to_string();
            return;
        };
        let session_id = projection.session_id.clone();
        let command = plan_cancel_command(&session_id, &new_id("command"), plan);
        self.clear_input();
        self.submit_command(
            &session_id,
            command,
            self.host.language.text("tui.planCancelFailed"),
        )
        .await;
    }

    pub(super) async fn cancel_run(&mut self) {
        let Some(projection) = self.projection.as_ref() else {
            self.input_failed = true;
            self.status = self
                .host
                .language
                .text("tui.sessionNotInitialized")
                .to_string();
            return;
        };
        let Some(run) = projection.run.as_ref() else {
            self.input_failed = true;
            self.status = self.host.language.text("tui.noRun").to_string();
            return;
        };
        if !can_cancel_run(&run.status) {
            self.input_failed = true;
            self.status = self
                .host
                .language
                .format("tui.runEnded", &[format!("{}", run.run_id)]);
            return;
        }
        let session_id = projection.session_id.clone();
        let command = cancel_command(&session_id, &new_id("command"), &run.run_id);
        self.submit_command(
            &session_id,
            command,
            self.host.language.text("tui.cancelFailed"),
        )
        .await;
    }

    pub async fn interrupt(&mut self) {
        self.cancel_run().await;
    }

    async fn submit_command(
        &mut self,
        session_id: &str,
        command: serde_json::Value,
        failure_label: &str,
    ) -> bool {
        match self
            .client
            .submit_conversation_command(session_id, &command)
            .await
        {
            Ok(reply) if reply.status != "rejected" => {
                self.status = self.host.language.text("tui.commandAccepted").to_string();
                self.poll().await;
                true
            }
            Ok(reply) => {
                self.input_failed = true;
                let error = reply.error;
                let refresh_plugins = error.as_ref().is_some_and(|error| {
                    matches!(
                        error.code.as_str(),
                        "plugin_selection_stale" | "plugin_selection_unavailable"
                    )
                });
                self.status = error
                    .map(|error| self.host.language.error_detail(&error.code, &error.message))
                    .unwrap_or_else(|| self.host.language.text("tui.commandRejected").to_string());
                if refresh_plugins {
                    self.clear_plugin_selections();
                    if let Err(error) = self.refresh_plugin_catalog().await {
                        self.status = self.host.language.format(
                            "tui.pluginRefreshSecondary",
                            &[format!("{}", self.status), format!("{}", error)],
                        );
                    } else {
                        self.status
                            .push_str(self.host.language.text("tui.pluginRefreshed"));
                    }
                }
                false
            }
            Err(error) => {
                self.input_failed = true;
                self.status = self.host.language.format(
                    "shell.labelValue",
                    &[failure_label.to_owned(), error.to_string()],
                );
                false
            }
        }
    }

    pub fn action_required(&self) -> Option<String> {
        self.projection.as_ref().and_then(|projection| {
            if let Some(recovery) = projection.approval_recovery() {
                Some(crate::terminal_approval::recovery_hint(
                    self.host.language,
                    recovery,
                ))
            } else if projection.pending_plan.is_some() {
                Some(self.host.language.text("tui.actionPlan").to_string())
            } else if projection.pending_interaction.is_some() {
                Some(self.host.language.text("tui.actionReply").to_string())
            } else if projection.human_approvals().next().is_some() {
                Some(self.host.language.text("tui.actionApproval").to_string())
            } else if projection
                .pending_agent_decisions
                .iter()
                .flatten()
                .next()
                .is_some()
            {
                Some(self.host.language.text("tui.agentDecisionHint").to_string())
            } else {
                None
            }
        })
    }
}
