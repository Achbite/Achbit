use super::*;

fn displayed_approvals(
    projection: &SessionProjection,
) -> Vec<&achbit_kernel_client::ApprovalProjection> {
    let human: Vec<_> = projection.human_approvals().collect();
    if human.is_empty()
        && projection.pending_plan.is_none()
        && projection.pending_interaction.is_none()
        && projection.pending_decision_children().next().is_none()
    {
        projection.current_approvals().collect()
    } else {
        human
    }
}

fn approval_actions(
    language: Language,
    approval: &achbit_kernel_client::ApprovalProjection,
    multiple: bool,
) -> String {
    let prefix = crate::conversation_input::approval_reply_prefix(approval, multiple);
    let mut actions = language.format("tui.authorizationActions", std::slice::from_ref(&prefix));
    for (scope, input) in achbit_kernel_client::AUTHORIZATION_OPTIONS {
        if approval
            .preview
            .authorization_scopes
            .as_ref()
            .is_some_and(|scopes| scopes.iter().any(|value| value == scope))
        {
            actions.push_str(&format!(
                "\n{prefix} {input} {}",
                language.text(&format!("agent.permission.scope.{scope}"))
            ));
        }
    }
    actions
}

pub(super) fn decision_lines(
    language: Language,
    projection: Option<&SessionProjection>,
) -> Vec<Line<'static>> {
    let Some(projection) = projection else {
        return vec![];
    };
    let approvals = displayed_approvals(projection);
    if approvals.len() > 1 {
        let mut lines = Vec::new();
        for approval in approvals {
            let reviewing = approval.is_model_reviewing(projection.run.as_ref());
            lines.push(Line::from(format!(
                "{} · {}",
                if reviewing {
                    language.text("agent.permission.reviewing")
                } else {
                    &approval.approval_id
                },
                approval.preview.summary
            )));
            if !reviewing {
                lines.extend(
                    approval_actions(language, approval, true)
                        .lines()
                        .map(|s| Line::from(s.to_owned())),
                );
            }
        }
        return lines;
    }
    let (title, actions, summary) = if let Some(approval) = approvals.first() {
        let reviewing = approval.is_model_reviewing(projection.run.as_ref());
        (
            language.text(if reviewing {
                "agent.permission.reviewing"
            } else {
                "tui.authorizationDetailsHint"
            }),
            if reviewing {
                String::new()
            } else {
                approval_actions(language, approval, false)
            },
            approval.preview.summary.clone(),
        )
    } else if let Some(interaction) = &projection.pending_interaction {
        (
            language.text("tui.replyDetailsHint"),
            language.text("tui.replyActions").to_owned(),
            interaction.prompt.clone(),
        )
    } else if let Some(plan) = &projection.pending_plan {
        let reviewing = plan.is_model_reviewing(projection.run.as_ref());
        (
            language.text(if reviewing {
                "agent.plan.reviewing"
            } else {
                "tui.planDetailsHint"
            }),
            if reviewing {
                String::new()
            } else {
                language.text("tui.planActions").to_owned()
            },
            plan.title.clone(),
        )
    } else {
        return projection
            .pending_decision_children()
            .map(|decision| {
                Line::from(Span::styled(
                    format!(
                        "{} · {} · /agent {}",
                        decision.display_name,
                        language.text("agent.team.needsInput"),
                        decision.agent_session_id
                    ),
                    Style::default().fg(Color::Yellow),
                ))
            })
            .collect();
    };
    let mut lines = vec![Line::from(Span::styled(
        title,
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
    ))];
    lines.extend(actions.lines().map(|line| Line::from(line.to_owned())));
    lines.push(Line::from(summary));
    lines.push(Line::from(Span::styled(
        language.text("tui.inputQueuedHint"),
        Style::default().fg(Color::DarkGray),
    )));
    lines
}

pub(crate) fn decision_details(
    language: Language,
    projection: Option<&SessionProjection>,
) -> String {
    let Some(projection) = projection else {
        return language.text("tui.sessionNotInitialized").into();
    };
    let approvals = displayed_approvals(projection);
    if !approvals.is_empty() {
        let multiple = approvals.len() > 1;
        return approvals
            .into_iter()
            .map(|approval| {
                approval_details(
                    language,
                    approval,
                    approval.is_model_reviewing(projection.run.as_ref()),
                    multiple,
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");
    }
    non_approval_details(language, projection)
}

fn approval_details(
    language: Language,
    approval: &achbit_kernel_client::ApprovalProjection,
    reviewing: bool,
    multiple: bool,
) -> String {
    let mut text = language.format(
        if reviewing {
            "tui.authorizationReviewingDetails"
        } else {
            "tui.authorizationDetails"
        },
        &[format!("{}", approval.preview.summary)],
    );
    if let Some(operation) = &approval.preview.operation {
        text.push_str(&format!(
            "\n{}: {}",
            language.text("agent.tool.detail.operation"),
            operation.tool_name
        ));
        if let Some(root) = &operation.workspace_root {
            text.push_str(&format!(
                "\n{}: {root}",
                language.text("agent.tool.shell.cwd")
            ));
        }
        if let Some(scope) = &operation.execution_scope {
            text.push_str(&format!(
                "\n{}: {scope}",
                language.text("agent.approval.executionScope")
            ));
        }
        text.push_str(&format!(
            "\n{}: {}",
            language.text("agent.approval.arguments"),
            serde_json::to_string_pretty(&operation.arguments)
                .expect("operation arguments serialize")
        ));
    }
    if let Some(reason) = approval
        .preview
        .review
        .as_ref()
        .and_then(|review| review["reason"].as_str())
    {
        text.push_str(&format!("\n{reason}"));
    }
    if let Some(files) = &approval.preview.file_access {
        for access in ["read", "write"] {
            for path in files[access].as_array().into_iter().flatten() {
                text.push_str(&format!("\n{access}: {}", path.as_str().unwrap_or("")));
            }
        }
    }
    for target in &approval.preview.logical_targets {
        text.push_str(&format!("\n{target}"));
    }
    if approval.preview.authorization_scope.as_deref() == Some("sessionBrowser") {
        text.push_str(language.text("tui.browserAuthorizationScope"));
    }
    text.push('\n');
    if !reviewing {
        text.push_str(&format!(
            "{} · {} · {}\n",
            approval.run_id, approval.call_id, approval.approval_id
        ));
        text.push_str(&approval_actions(language, approval, multiple));
    }
    text
}

fn non_approval_details(language: Language, projection: &SessionProjection) -> String {
    if let Some(plan) = &projection.pending_plan {
        let mut text = String::new();
        render_plan_plain(language, &mut text, plan);
        return text;
    }
    if let Some(interaction) = &projection.pending_interaction {
        let mut text = language.format("tui.replyDetails", &[format!("{}", interaction.prompt)]);
        for (index, option) in interaction.options.iter().flatten().enumerate() {
            text.push_str(&format!("\n{}. {}", index + 1, option.label));
        }
        return text;
    }
    if projection
        .pending_agent_decisions
        .iter()
        .flatten()
        .next()
        .is_some()
    {
        return projection
            .pending_decision_children()
            .map(|decision| {
                format!(
                    "{} · {}\n/agent {}",
                    decision.display_name,
                    language.text("agent.team.needsInput"),
                    decision.agent_session_id
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");
    }
    language.text("tui.noPendingDecision").into()
}
