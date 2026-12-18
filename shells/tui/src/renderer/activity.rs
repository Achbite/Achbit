use super::*;

pub(crate) fn failure_details(
    language: Language,
    projection: Option<&SessionProjection>,
) -> String {
    let Some(projection) = projection else {
        return language.text("tui.sessionNotInitialized").into();
    };
    let error = projection.terminal_error.as_ref().or_else(|| {
        projection
            .failure_snapshot
            .as_ref()
            .map(|snapshot| &snapshot.error)
    });
    let Some(error) = error else {
        return language.text("tui.noFailure").into();
    };
    let mut text = format!("{}: {}\n", error.code, error.message);
    if let Some(details) = &error.diagnostics {
        text.push_str(&language.format(
            "tui.diagnosticOrigin",
            &[
                format!("{}", details.source),
                format!("{}", details.phase),
                format!("{}", details.category),
            ],
        ));
        for cause in &details.causes {
            text.push_str(&format!(
                "\n{}{}",
                cause.message,
                cause
                    .os_code
                    .map(|code| format!(" [OS {code}]"))
                    .unwrap_or_default()
            ));
        }
        if let Some(path) = &details.archive_path {
            text.push_str(&language.format("tui.requestArchive", &[format!("{}", path)]));
        }
        for secondary in &details.secondary {
            text.push_str(&language.format(
                "tui.secondaryError",
                &[
                    format!("{}", secondary.code),
                    format!("{}", secondary.message),
                ],
            ));
        }
    }
    if let Some(snapshot) = &projection.failure_snapshot {
        text.push_str(&language.format(
            "tui.failureSnapshot",
            &[
                format!("{}", snapshot.revision),
                format!("{}", snapshot.phase),
                format!("{}", snapshot.provider_attempt_ids.len()),
                format!("{}", snapshot.tool_record_ids.len()),
                format!("{}", snapshot.pending_call_ids.len()),
            ],
        ));
        if let Some(request) = &snapshot.provider_request_id {
            text.push_str(&language.format("tui.requestId", &[format!("{}", request)]));
        }
    }
    text
}

pub(super) fn activity_summary(language: Language, activity: &ActivityProjection) -> String {
    if let Some(agent) = &activity.agent {
        return format!(
            "{} · {} · /agent {}",
            activity.label,
            if agent.phase == "started" {
                language.text("agent.team.started")
            } else if agent.phase == "updated" {
                language.text("agent.team.status.updated")
            } else {
                status_label(language, &activity.status)
            },
            agent.agent_session_id
        );
    }
    if activity.kind == "tool" {
        let operation = activity
            .tool
            .as_ref()
            .map(|tool| tool.operation.as_str())
            .unwrap_or(&activity.label);
        language.format(
            "tui.toolSummary",
            &[
                operation.to_owned(),
                activity
                    .not_executed
                    .as_ref()
                    .map_or_else(
                        || status_label(language, &activity.status),
                        |result| {
                            language.text(match result.reason.as_str() {
                                "approvalRequired" => "tui.status.notExecutedApprovalRequired",
                                "dependencyFailed" => "tui.status.notExecutedDependencyFailed",
                                "dependencyPending" => "tui.status.notExecutedDependencyPending",
                                _ => "tui.status.notExecutedCancelled",
                            })
                        },
                    )
                    .to_owned(),
            ],
        )
    } else {
        format!(
            "{} {} [{}]",
            kind_label(language, &activity.kind),
            activity.label,
            status_label(language, &activity.status),
        )
    }
}

pub(super) fn push_activity_summary(
    language: Language,
    lines: &mut Vec<Line<'_>>,
    activity: &ActivityProjection,
) -> Role {
    let marker = match activity.status.as_str() {
        "completed" => "✓",
        "active" => "●",
        "failed" | "denied" | "indeterminate" => "!",
        _ => "○",
    };
    lines.push(Line::from(Span::styled(
        activity_summary(language, activity),
        Style::default().fg(Color::DarkGray),
    )));
    for error in tool_error_lines(activity, |code, message| {
        language.error_summary(code, message)
    }) {
        lines.push(Line::from(Span::styled(
            error,
            Style::default().fg(Color::Red),
        )));
    }
    if matches!(activity.status.as_str(), "requested" | "active" | "waiting") {
        if let Some(command) = activity.tool.as_ref().and_then(|tool| {
            tool.shell
                .as_ref()
                .map(|shell| shell.command.as_str())
                .or_else(|| {
                    tool.process
                        .as_ref()
                        .map(|process| process.command.as_str())
                })
        }) {
            lines.push(Line::from(format!(
                "  $ {}",
                clipped(command.lines().next().unwrap_or(""), 120)
            )));
        }
        let output = activity.live_output.as_ref().or_else(|| {
            activity
                .tool
                .as_ref()
                .and_then(|tool| tool.process.as_ref())
                .map(|process| &process.output)
        });
        if let Some(output) = output {
            for (label, text, color) in [
                ("stdout", &output.stdout, Color::DarkGray),
                ("stderr", &output.stderr, Color::Yellow),
            ] {
                let tail = text
                    .split(['\r', '\n'])
                    .filter(|line| !line.is_empty())
                    .rev()
                    .take(3)
                    .collect::<Vec<_>>();
                if !tail.is_empty() {
                    lines.push(Line::from(format!("  {label}:")));
                    for line in tail.into_iter().rev() {
                        lines.push(Line::from(Span::styled(
                            format!("    {}", clipped(line, 120)),
                            Style::default().fg(color),
                        )));
                    }
                }
            }
        }
        if activity.status == "active"
            && output.is_none_or(|output| output.stdout.is_empty() && output.stderr.is_empty())
        {
            lines.push(Line::from(format!(
                "  {}",
                language.text("agent.tool.shell.noOutputYet")
            )));
        }
    }
    lines.push(Line::from(Span::styled(
        language.format(
            "tui.toolDetailsHint",
            &[format!("{}", activity.activity_id)],
        ),
        Style::default().fg(Color::DarkGray),
    )));
    Role::Tool(marker, activity_color(&activity.status))
}

pub(crate) fn tool_details(
    language: Language,
    projection: Option<&SessionProjection>,
    activity_id: &str,
) -> String {
    let Some(activity) = projection.and_then(|p| {
        p.activities
            .iter()
            .find(|activity| activity.activity_id == activity_id)
    }) else {
        return language.format("tui.toolMissing", &[format!("{}", activity_id)]);
    };
    let mut text = String::new();
    render_activity_plain(language, &mut text, activity);
    text
}
