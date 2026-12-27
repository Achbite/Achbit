use super::*;

impl Renderer {
    pub fn render_plain(&self, app: &TuiApp) -> String {
        let language = app.language();
        let mut output = String::from("AC TUI\n");
        output.push_str("────────────────────────────────────────\n");
        if let Some(projection) = app.projection() {
            output.push_str(&language.format(
                "tui.sessionIdentity",
                &[
                    projection.session_id.clone(),
                    projection.revision.to_string(),
                ],
            ));
            for binding in &projection.session_directory_indexes {
                output.push_str(&language.format(
                    "tui.directoryIndex",
                    &[
                        format!("{}", binding.display_name),
                        format!("{}", binding.workspace_id),
                    ],
                ));
            }
            if app.context_open() {
                render_context_plain(language, &mut output, projection);
            }
            let items = timeline_items(projection);
            let last_by_run: std::collections::HashMap<_, _> = items
                .iter()
                .enumerate()
                .filter_map(|(index, item)| item.run_id().map(|run| (run.to_string(), index)))
                .collect();
            for (index, item) in items.into_iter().enumerate() {
                let last_run = item
                    .run_id()
                    .filter(|run| last_by_run.get(*run) == Some(&index))
                    .map(str::to_string);
                match item {
                    TimelineItem::Message { value: message, .. } => {
                        output.push_str(&format!(
                            "{}: {}\n",
                            kind_label(language, &message.role),
                            message.display_text()
                        ));
                        output.push_str(&source_references(
                            language,
                            message.source_references.as_ref(),
                        ));
                        if !message.filesystem_references.is_empty() {
                            output.push_str(&language.format(
                                "tui.filesystemReferences",
                                &[format!("{}", message
                                    .filesystem_references
                                    .iter()
                                    .map(|reference| reference.display_name.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", "))],
                            ));
                        }
                    }
                    TimelineItem::Narrative {
                        value: narrative, ..
                    } => {
                        output.push_str(&format!("{}\n", narrative.display_text()));
                        output.push_str(&source_references(
                            language,
                            narrative.source_references.as_ref(),
                        ));
                    }
                    TimelineItem::Plan { value: plan, .. } => {
                        render_timeline_plan_plain(language, &mut output, plan);
                    }
                    TimelineItem::ToolGroup { activities, .. } => {
                        for activity in activities {
                            render_activity_plain(language, &mut output, activity);
                        }
                    }
                }
                if let Some(run) = last_run {
                    for line in round_change_lines(language, projection, &run) {
                        output.push_str(&line);
                        output.push('\n');
                    }
                }
            }
            if let Some(draft) = projection.assistant_draft.as_ref() {
                if let Some(preview) = draft.plan_preview.as_ref() {
                    output.push_str(&language.format(
                        "tui.generatingPlan",
                        &[format!("{}", preview.title), format!("{}", preview.summary)],
                    ));
                    for (index, title) in preview.steps.iter().enumerate() {
                        output.push_str(&format!("{}. {title}\n", index + 1));
                    }
                    output.push_str(language.text("tui.confirmWhenGenerated"));
                }
                for block in &draft.blocks {
                    if let Some((_, content)) = block.text() {
                        output.push_str(content);
                        output.push_str("▋\n");
                    }
                }
            }
            for input in &projection.queued_inputs {
                for line in queued_input_lines(language, input) {
                    output.push_str(&line);
                    output.push('\n');
                }
            }
            if let Some(plan) = projection.pending_plan.as_ref() {
                render_plan_plain(language, &mut output, plan);
            }
            if let Some(interaction) = projection.pending_interaction.as_ref() {
                output.push_str(
                    &language.format("tui.replyRequired", &[format!("{}", interaction.prompt)]),
                );
                if let Some(options) = interaction.options.as_ref() {
                    for (index, option) in options.iter().enumerate() {
                        output.push_str(&format!("  {}. {}\n", index + 1, option.label));
                    }
                }
            }
            if projection.pending_approval.is_some() || projection.approval_recovery().is_some() {
                output.push_str(&decision_details(language, Some(projection)));
                output.push('\n');
            }
            if projection
                .pending_agent_decisions
                .iter()
                .flatten()
                .next()
                .is_some()
            {
                output.push_str(language.text("tui.agentDecisionHint"));
                output.push('\n');
                for decision in projection.pending_decision_children() {
                    output.push_str(&format!(
                        "{} · /agent {}\n",
                        decision.display_name, decision.agent_session_id
                    ));
                }
            }
            render_todo_plain(language, &mut output, projection);
            if !app.context_open() {
                output.push_str(&language.format(
                    "tui.cacheHitPlain",
                    &[format!("{}", cache_hit_label(projection))],
                ));
            }
            output.push_str(&format!("{}\n", run_label(language, Some(projection))));
            if projection.terminal_error.is_some() {
                output.push_str(&failure_details(language, Some(projection)));
                output.push('\n');
            }
        } else {
            output.push_str(language.text("agent.session.newTitle"));
            output.push('\n');
        }
        let selected_plugins = app.selected_plugin_labels();
        if !selected_plugins.is_empty() {
            output.push_str(&language.format(
                "tui.nextPlugins",
                &[format!("{}", selected_plugins.join(", "))],
            ));
        }
        let agent_status = app.agent_status();
        if !agent_status.is_empty() {
            output.push_str(&format!("{agent_status}\n"));
        }
        if app.agent_picker_open() {
            output.push_str(&format!("{}\n", language.text("agent.team.title")));
            for (_, label, _) in app.agent_entries() {
                output.push_str(&format!("{label}\n"));
            }
            output.push_str(language.text("tui.agentsHint"));
            output.push('\n');
        }
        if app.session_picker_open() {
            output.push_str(&format!("{}\n", app.language().text("tui.sessionsTitle")));
            let entries = app.session_picker_entries(usize::MAX);
            if entries.len() == 0 {
                output.push_str(app.language().text("tui.sessionsEmpty"));
                output.push('\n');
            }
            for (label, _) in entries {
                output.push_str(&label);
                output.push('\n');
            }
            output.push_str(app.language().text("tui.sessionsHint"));
            output.push('\n');
        }
        if app.model_picker_open() {
            output.push_str(&language.format(
                "tui.modelPickerHeading",
                &[app.model_picker_title().to_owned()],
            ));
            for (id, label, selected) in app.model_picker_entries() {
                output.push_str(&format!(
                    "{} {label} ({id})\n",
                    if selected { ">" } else { " " }
                ));
            }
        }
        if app.plugin_picker_open() {
            output.push_str(language.text("tui.pluginCandidates"));
            for entry in app.plugin_picker_entries(8) {
                output.push_str(&format!(
                    "  {} {} · {} ({})\n",
                    if entry.highlighted { ">" } else { " " },
                    entry.display_name,
                    entry.short_description,
                    entry.uri,
                ));
            }
        }
        output.push_str("────────────────────────────────────────\n");
        if let Some(detail) = app.detail_preview() {
            output.push_str(&detail);
            output.push('\n');
        }
        if let Some(resource) = app.resource_preview() {
            output.push_str(&resource.content);
            if resource.truncated {
                output.push_str(language.text("tui.partialResource"));
            }
        }
        if app.reasoning_enabled() {
            if let Some(draft) = app
                .projection()
                .and_then(|projection| projection.assistant_draft.as_ref())
            {
                output.push_str(
                    &language.format("tui.readReasoning", &[format!("{}", draft.turn_id)]),
                );
            }
        }
        if app.appearance.picker.is_some() {
            output.push_str(language.text("tui.pet.usage"));
            output.push('\n');
        }
        output.push_str(app.status());
        output.push('\n');
        output
    }
}
