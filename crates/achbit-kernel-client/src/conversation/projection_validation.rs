use super::context_validation::invalid_context_composition_shape;
use super::plan_validation::{valid_pending_plan_projection, valid_plan_projection};
use super::*;
use std::collections::HashMap;

impl SessionProjection {
    pub fn validate(&self) -> Result<(), String> {
        self.validate_identity()?;
        self.validate_provider_attempts()?;
        self.validate_bindings()?;
        self.validate_run()?;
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

    fn validate_provider_attempts(&self) -> Result<(), String> {
        if self.provider_attempts.iter().any(|attempt| {
            attempt.attempt == 0
                || !matches!(
                    attempt.purpose.as_str(),
                    "agent" | "contextCompaction" | "approvalReview"
                )
                || !matches!(
                    attempt.phase.as_str(),
                    "started" | "completed" | "failed" | "retryWaiting"
                )
                || matches!(attempt.phase.as_str(), "failed" | "retryWaiting")
                    != attempt.error.is_some()
                || (attempt.phase == "retryWaiting") != attempt.retry_at.is_some()
                || attempt.timing.as_ref().is_some_and(|timing| {
                    timing.clock_domain.is_empty()
                        || timing.started_at.is_empty()
                        || invalid_durations(&[
                            timing.duration_ms,
                            timing.first_content_ms,
                            timing.first_text_ms,
                        ])
                        || timing
                            .first_content_kind
                            .as_deref()
                            .is_some_and(|kind| !matches!(kind, "text" | "tool" | "reasoning"))
                        || timing.text_segments.iter().flatten().any(|segment| {
                            segment.output_item_id.is_empty()
                                || segment.started_at.is_empty()
                                || invalid_durations(&[segment.duration_ms])
                                || segment.outcome.as_deref().is_some_and(|outcome| {
                                    !matches!(outcome, "completed" | "interrupted")
                                })
                        })
                })
        }) {
            return Err("shared Provider attempt projection is invalid".into());
        }
        if self.context_handoff.as_ref().is_some_and(|handoff| {
            handoff.run_id.is_empty()
                || handoff.history_through_sequence == 0
                || handoff.previous_profile_id.is_empty()
                || handoff.profile_id.is_empty()
                || !matches!(handoff.status.as_str(), "reading" | "ready")
        }) {
            return Err("shared model context handoff projection is invalid".into());
        }
        if self.run_timings.iter().any(|timing| {
            timing.run_id.is_empty()
                || timing.clock_domain.is_empty()
                || timing.accepted_at.is_empty()
                || !matches!(timing.coverage.as_str(), "complete" | "partial")
                || timing
                    .first_response_kind
                    .as_deref()
                    .is_some_and(|kind| !matches!(kind, "text" | "tool"))
                || invalid_durations(&[
                    timing.first_response_ms,
                    timing.first_text_ms,
                    timing.total_ms,
                    timing.response_elapsed_ms,
                ])
        }) {
            return Err("shared run timing projection is invalid".into());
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

    fn validate_run(&self) -> Result<(), String> {
        if self.run.as_ref().is_some_and(|run| {
            let mut run_workspace_ids = HashSet::new();
            run.profile_id.is_empty()
                || run
                    .reasoning_effort
                    .as_deref()
                    .is_some_and(|effort| !is_reasoning_effort(effort))
                || run
                    .thinking
                    .as_deref()
                    .is_some_and(|thinking| !matches!(thinking, "enabled" | "disabled"))
                || !is_run_status(&run.status)
                || run.workspace_bindings.iter().any(|binding| {
                    binding.workspace_id.is_empty()
                        || binding.display_name.is_empty()
                        || !run_workspace_ids.insert(binding.workspace_id.as_str())
                })
        }) {
            return Err("shared Session projection has an invalid run status".to_string());
        }
        if self
            .mode
            .as_deref()
            .is_some_and(|mode| !matches!(mode, "minimal" | "full"))
            || self
                .run
                .as_ref()
                .and_then(|run| run.mode.as_deref())
                .is_some_and(|mode| !matches!(mode, "minimal" | "full"))
        {
            return Err("shared Session projection has an invalid mode".into());
        }
        if self.model_settings.as_ref().is_some_and(|settings| {
            settings.profile_id.is_empty()
                || settings
                    .reasoning_effort_override
                    .as_deref()
                    .is_some_and(|effort| !is_reasoning_effort(effort))
        }) {
            return Err("shared Session projection has invalid model settings".to_string());
        }
        if self.run.as_ref().is_some_and(|run| {
            run.waiting_reason
                .as_deref()
                .is_some_and(|reason| !matches!(reason, "approval" | "userInput" | "plan"))
                || (run.waiting_reason.is_some() && run.status != "waiting")
        }) {
            return Err("shared Session projection has an invalid waiting reason".to_string());
        }
        if self.assistant_draft.as_ref().is_some_and(|draft| {
            draft.run_id.is_empty()
                || draft.turn_id.is_empty()
                || draft
                    .provider_attempt_id
                    .as_deref()
                    .is_some_and(str::is_empty)
                || draft.plan_preview.as_ref().is_some_and(|preview| {
                    preview.provider_call_id.is_empty()
                        || preview.title.encode_utf16().count() > 256
                        || preview.summary.encode_utf16().count() > 4096
                        || preview.steps.len() > 12
                        || preview
                            .steps
                            .iter()
                            .any(|title| title.encode_utf16().count() > 256)
                })
                || draft.activity.as_ref().is_some_and(|activity| {
                    !matches!(
                        activity.purpose.as_str(),
                        "agent" | "contextCompaction" | "approvalReview"
                    ) || !matches!(
                        activity.phase.as_str(),
                        "waitingResponse" | "reasoning" | "awaitingOutput" | "generatingOutput"
                    ) || activity.started_at.is_empty()
                        || activity
                            .last_content_at
                            .as_deref()
                            .is_some_and(str::is_empty)
                })
                || self
                    .run
                    .as_ref()
                    .is_none_or(|run| run.run_id != draft.run_id)
                || {
                    let mut stream_ids = HashSet::new();
                    draft.blocks.iter().enumerate().any(|(index, block)| {
                        block.invalid()
                            || block
                                .text()
                                .is_some_and(|(stream_id, _)| !stream_ids.insert(stream_id))
                            || block.output_index().is_none() && draft.blocks.len() != 1
                            || index > 0
                                && block.output_index() <= draft.blocks[index - 1].output_index()
                    })
                }
        }) {
            return Err("shared Session projection has an invalid assistant draft".to_string());
        }
        Ok(())
    }

    fn validate_messages(&self) -> Result<(), String> {
        if self.messages.iter().any(|message| {
            message.message_id.is_empty()
                || !matches!(
                    message.role.as_str(),
                    "user" | "assistant" | "tool" | "system"
                )
                || message.sequence == 0
                || message.sequence > self.revision
                || message
                    .feedback
                    .as_deref()
                    .is_some_and(|feedback| !matches!(feedback, "up" | "down"))
                || message.publication_kind.is_some() && message.role != "assistant"
                || message.feedback.is_some() && message.role != "assistant"
                || message
                    .command_id
                    .as_deref()
                    .is_some_and(|id| message.role != "user" || id.is_empty() || id.trim() != id)
                || message
                    .assignment_task_id
                    .as_deref()
                    .is_some_and(|id| message.role != "user" || id.is_empty() || id.trim() != id)
                || message.branch_origin.as_ref().is_some_and(|origin| {
                    origin.session_id.is_empty()
                        || origin.session_id == self.session_id
                        || origin.message_id != message.message_id
                        || origin.sequence < 2
                        || origin.tip && message.role != "assistant"
                        || origin
                            .question
                            .as_ref()
                            .is_some_and(|q| message.role != "user" || q.trim().is_empty())
                        || origin.choice.as_ref().is_some_and(|answer| {
                            origin.question.is_none() || answer.trim().is_empty()
                        })
                })
                || message.reply_to_interaction.as_ref().is_some_and(|reply| {
                    message.role != "user"
                        || reply.interaction_id.is_empty()
                        || reply.prompt.trim().is_empty()
                })
                || message.run_id.as_deref().is_some_and(str::is_empty)
                || message
                    .provider_request_id
                    .as_deref()
                    .is_some_and(str::is_empty)
                || if message.role == "assistant" {
                    message.run_id.is_none() || message.provider_request_id.is_none()
                } else {
                    message.provider_request_id.is_some()
                }
                || invalid_filesystem_references(&message.filesystem_references)
                || message.plugin_selections.iter().any(|selection| {
                    selection.selection_id.is_empty()
                        || !valid_plugin_uri(&selection.uri)
                        || selection.label.trim().is_empty()
                })
        }) {
            return Err("shared Session projection has invalid messages".to_string());
        }
        if self.queued_inputs.iter().any(|input| {
            input.command_id.is_empty()
                || input.message_id.is_empty()
                || input.run_id.is_empty()
                || input.sequence == 0
                || input.sequence > self.revision
                || input.created_at.is_empty()
                || !matches!(input.status.as_str(), "queued" | "notApplied")
                || invalid_filesystem_references(&input.filesystem_references)
                || input.plugin_selections.iter().any(|selection| {
                    selection.selection_id.is_empty()
                        || !valid_plugin_uri(&selection.uri)
                        || selection.label.trim().is_empty()
                })
        }) {
            return Err("shared Session projection has invalid queued inputs".to_string());
        }
        if self.narratives.iter().any(|narrative| {
            narrative.narrative_id.is_empty()
                || narrative.run_id.is_empty()
                || narrative.provider_request_id.is_empty()
                || narrative.sequence == 0
                || narrative.sequence > self.revision
                || narrative.created_at.is_empty()
        }) {
            return Err("shared Session projection has invalid narratives".to_string());
        }
        Ok(())
    }

    fn validate_decisions(&self) -> Result<(), String> {
        if self
            .interactions
            .iter()
            .chain(self.pending_interaction.iter())
            .any(|interaction| {
                !matches!(interaction.kind.as_str(), "question" | "confirmation")
                    || !matches!(
                        interaction.status.as_str(),
                        "pending" | "answered" | "closed"
                    )
                    || interaction
                        .mode
                        .as_deref()
                        .is_some_and(|mode| !matches!(mode, "wait" | "continue"))
                    || interaction.interaction_id.is_empty()
                    || interaction.run_id.is_empty()
                    || interaction.call_id.is_empty()
            })
        {
            return Err("shared Session projection has an invalid interaction".to_string());
        }
        if self
            .pending_approval
            .iter()
            .chain(self.pending_approvals.iter().flatten())
            .any(|approval| {
                approval.approval_id.is_empty()
                    || approval.call_id.is_empty()
                    || approval.run_id.is_empty()
                    || approval.preview.summary.is_empty()
                    || approval
                        .preview
                        .authorization_scope
                        .as_deref()
                        .is_some_and(|scope| {
                            scope != "sessionBrowser"
                                && !AUTHORIZATION_OPTIONS
                                    .iter()
                                    .any(|(candidate, _)| *candidate == scope)
                        })
            })
        {
            return Err("shared Session projection has an invalid approval".to_string());
        }
        Ok(())
    }

    fn validate_plans(&self) -> Result<(), String> {
        let mut plan_revisions = HashSet::new();
        if self.plans.iter().any(|plan| {
            !valid_plan_projection(plan)
                || !plan_revisions.insert((plan.plan_id.as_str(), plan.revision))
        }) {
            return Err("shared Session projection has an invalid plan".to_string());
        }
        if self.active_plan_ref.as_ref().is_some_and(|active| {
            active.plan_id.is_empty()
                || active.revision == 0
                || self.plans.iter().all(|plan| {
                    plan.plan_id != active.plan_id
                        || plan.revision != active.revision
                        || plan.status != "confirmed"
                })
        }) {
            return Err("shared Session projection has an invalid active plan".to_string());
        }
        if self.pending_plan.as_ref().is_some_and(|plan| {
            !valid_pending_plan_projection(plan)
                || self.plans.iter().all(|published| {
                    published.plan_id != plan.plan_id
                        || published.revision != plan.revision
                        || published.status != "published"
                })
        }) {
            return Err("shared Session projection has an invalid pending plan".to_string());
        }
        if self.todo_list.as_ref().is_some_and(|todo_list| {
            todo_list.run_id.is_empty()
                || todo_list.revision == 0
                || todo_list.sequence == 0
                || todo_list.sequence > self.revision
                || todo_list.updated_at.is_empty()
                || todo_list.items.iter().any(|item| {
                    item.text.trim().is_empty()
                        || !matches!(
                            item.status.as_str(),
                            "pending" | "inProgress" | "completed" | "blocked"
                        )
                })
        }) {
            return Err("shared Session projection has an invalid todo list".to_string());
        }
        Ok(())
    }

    fn validate_usage(&self) -> Result<(), String> {
        if self.context_usage.as_ref().is_some_and(|usage| {
            usage.provider_request_id.is_empty()
                || usage.provider_runtime_ref.is_empty()
                || usage.run_id.is_empty()
                || usage.sequence == 0
                || usage.sequence > self.revision
                || usage.updated_at.is_empty()
                || usage.context_window_tokens == 0
                || usage
                    .reasoning_output_tokens
                    .is_some_and(|tokens| tokens > usage.output_tokens)
                || usage
                    .input_tokens
                    .checked_add(usage.output_tokens)
                    .is_none_or(|total| total > usage.context_window_tokens)
                || usage.cache_read_input_tokens.is_some()
                    != usage.cache_miss_input_tokens.is_some()
                || usage
                    .cache_read_input_tokens
                    .zip(usage.cache_miss_input_tokens)
                    .is_some_and(|(read, miss)| {
                        read.checked_add(miss)
                            .is_none_or(|sum| sum != usage.input_tokens)
                    })
        }) {
            return Err("shared Session projection has invalid context usage".to_string());
        }
        let mut provider_request_ids = HashSet::new();
        if self.context_compositions.iter().any(|receipt| {
            receipt.provider_request_id.is_empty()
                || receipt.run_id.is_empty()
                || !matches!(
                    receipt.purpose.as_str(),
                    "agent" | "contextCompaction" | "approvalReview"
                )
                || receipt.sequence == 0
                || receipt.sequence > self.revision
                || receipt.created_at.is_empty()
                || !provider_request_ids.insert(receipt.provider_request_id.as_str())
                || !matches!(
                    receipt.response_constraint.as_str(),
                    "normal" | "answerOnly"
                )
                || invalid_context_composition_shape(receipt)
        }) || self
            .context_compositions
            .windows(2)
            .any(|pair| pair[0].sequence >= pair[1].sequence)
        {
            return Err(
                "shared Session projection has invalid context composition receipts".to_string(),
            );
        }
        if self.context_usage.as_ref().is_some_and(|usage| {
            !self.context_compositions.iter().any(|receipt| {
                receipt.provider_request_id == usage.provider_request_id
                    && receipt.run_id == usage.run_id
                    && receipt.sequence < usage.sequence
            })
        }) {
            return Err(
                "shared Session projection context usage has no exact request receipt".to_string(),
            );
        }
        if [&self.token_usage, &self.total_token_usage]
            .iter()
            .any(|usage| {
                !valid_token_usage_fields(
                    usage.provider_call_count,
                    usage.reported_call_count,
                    usage.input_tokens,
                    usage.output_tokens,
                    usage.cache_read_input_tokens,
                    usage.cache_miss_input_tokens,
                    usage.cache_available,
                    usage.cache_complete,
                    usage.cache_hit_ratio,
                    usage.reasoning_usage.as_ref(),
                )
            })
        {
            return Err("shared Session projection has invalid cumulative token usage".to_string());
        }
        let mut usage_run_ids = HashSet::new();
        if self.token_usage_history.iter().any(|round| {
            round.run_id.is_empty()
                || round.input_message_id.is_empty()
                || round.title.is_empty()
                || round.sequence == 0
                || round.sequence > self.revision
                || round.started_at.is_empty()
                || !usage_run_ids.insert(round.run_id.as_str())
                || round.completed_at.is_some() != round.outcome.is_some()
                || round.outcome.as_deref().is_some_and(|outcome| {
                    !matches!(
                        outcome,
                        "completed" | "failed" | "cancelled" | "indeterminate"
                    )
                })
                || !valid_token_usage_fields(
                    round.provider_call_count,
                    round.reported_call_count,
                    round.input_tokens,
                    round.output_tokens,
                    round.cache_read_input_tokens,
                    round.cache_miss_input_tokens,
                    round.cache_available,
                    round.cache_complete,
                    round.cache_hit_ratio,
                    round.reasoning_usage.as_ref(),
                )
        }) || self
            .token_usage_history
            .windows(2)
            .any(|pair| pair[0].sequence < pair[1].sequence)
        {
            return Err("shared Session projection has invalid per-run token usage".to_string());
        }
        Ok(())
    }

    fn validate_activities(&self) -> Result<(), String> {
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
                || activity.agent.as_ref().is_some_and(|agent| {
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
                                    || task.parent_run_id != activity.run_id
                            })
                    }
                })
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
                || activity.kind == "tool" && activity.call_id.as_deref().is_none_or(str::is_empty)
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
                                activity.status != "cancelled"
                                    || disposition.predecessor_call_id.is_some()
                            }
                            "approvalRequired" => {
                                activity.status != "rejected"
                                    || disposition.predecessor_call_id.is_some()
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
                            issue.path.is_empty()
                                || issue.rule.is_empty()
                                || issue.message.is_empty()
                        })
                })
                || activity.kind != "providerHosted" && activity.provider_hosted.is_some()
                || activity.kind == "providerHosted"
                    && activity.provider_hosted.as_ref().is_none_or(|hosted| {
                        hosted.provider_tool_type != "web_search"
                            || hosted.provider_call_id.is_empty()
                    })
                || activity.tool.as_ref().is_some_and(|tool| {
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
                                        || result.environment.execution_scope
                                            != shell.execution_scope
                                        || result.environment.terminal != shell.terminal
                                        || result.success
                                            && (result.timed_out || result.exit_code != Some(0))
                                })
                        })
                        || tool.process.as_ref().is_some_and(|process| {
                            process.job_id.is_empty()
                                || process.command.is_empty()
                                || tool.shell.is_some()
                        })
                        || tool.process.is_none()
                            && matches!(tool.operation.as_str(), "bash" | "powershell")
                            && (tool.shell.is_none() && tool.projection_error.is_none()
                                || tool.shell.as_ref().is_some_and(|shell| {
                                    match activity.status.as_str() {
                                        "completed" => shell.result.is_none(),
                                        "failed" | "indeterminate" => false,
                                        _ => shell.result.is_some(),
                                    }
                                }))
                        || tool.resources.iter().any(|resource| {
                            resource.label.is_empty()
                                || match resource.kind.as_str() {
                                    "workspacePath" => {
                                        resource
                                            .workspace_id
                                            .as_deref()
                                            .is_none_or(|workspace_id| workspace_id.is_empty())
                                            || resource.logical_path.as_deref().is_none_or(|path| {
                                                !is_normalized_logical_path(path)
                                            })
                                            || resource.uri.is_some()
                                    }
                                    "url" => {
                                        resource.workspace_id.is_some()
                                            || resource.logical_path.is_some()
                                            || resource.uri.as_deref().is_none_or(|uri| {
                                                !uri.starts_with("http://")
                                                    && !uri.starts_with("https://")
                                            })
                                    }
                                    "logicalTarget" => {
                                        resource.workspace_id.is_some()
                                            || resource.logical_path.is_some()
                                            || resource.uri.is_some()
                                    }
                                    _ => true,
                                }
                        })
                })
        }) {
            return Err("shared Session projection has invalid canonical activities".to_string());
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
