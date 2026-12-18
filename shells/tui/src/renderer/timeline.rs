use super::*;

pub(super) fn round_change_lines(
    language: Language,
    projection: &SessionProjection,
    run_id: &str,
) -> Vec<String> {
    let changes = projection.file_changes_for_run(run_id);
    if changes.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![language.format("tui.roundChanges", &[format!("{}", run_id)])];
    lines.extend(changes.into_iter().map(|(record, index, change)| {
        format!(
            "  {} {} · /diff {} {}",
            change_kind_label(language, &change.kind),
            change.path,
            record,
            index
        )
    }));
    lines
}

pub(super) fn timeline_items(projection: &SessionProjection) -> Vec<TimelineItem<'_>> {
    let messages: std::collections::HashMap<_, _> = projection
        .messages
        .iter()
        .map(|message| (message.message_id.as_str(), message))
        .collect();
    let narratives: std::collections::HashMap<_, _> = projection
        .narratives
        .iter()
        .map(|narrative| (narrative.narrative_id.as_str(), narrative))
        .collect();
    let plans: std::collections::HashMap<_, _> = projection
        .plans
        .iter()
        .map(|plan| ((plan.plan_id.as_str(), plan.revision), plan))
        .collect();
    let activities: std::collections::HashMap<_, _> = projection
        .activities
        .iter()
        .map(|activity| (activity.activity_id.as_str(), activity))
        .collect();
    projection
        .timeline
        .iter()
        .map(|item| match item {
            SessionTimelineItem::Message { message_id, .. } => TimelineItem::Message {
                value: messages
                    .get(message_id.as_str())
                    .copied()
                    .expect("validated Session timeline message reference"),
            },
            SessionTimelineItem::Narrative { narrative_id, .. } => TimelineItem::Narrative {
                value: narratives
                    .get(narrative_id.as_str())
                    .copied()
                    .expect("validated Session timeline narrative reference"),
            },
            SessionTimelineItem::Plan {
                plan_id, revision, ..
            } => TimelineItem::Plan {
                value: plans
                    .get(&(plan_id.as_str(), *revision))
                    .copied()
                    .expect("validated Session timeline plan reference"),
            },
            SessionTimelineItem::ToolGroup { activity_ids, .. } => TimelineItem::ToolGroup {
                activities: activity_ids
                    .iter()
                    .map(|activity_id| {
                        activities
                            .get(activity_id.as_str())
                            .copied()
                            .expect("validated Session timeline activity reference")
                    })
                    .collect(),
            },
        })
        .collect()
}

pub(super) fn queued_input_lines(
    language: Language,
    input: &achbit_kernel_client::QueuedInputProjection,
) -> Vec<String> {
    let status = if input.status == "queued" {
        language.text("tui.queued")
    } else {
        language.text("tui.notApplied")
    };
    let mut lines = vec![format!("{status}: {}", input.text)];
    lines.extend(input.filesystem_references.iter().map(|reference| {
        language.format("tui.attachment", &[format!("{}", reference.display_name)])
    }));
    lines
}

pub(super) fn tool_error_lines(
    activity: &ActivityProjection,
    format_error: impl Fn(&str, &str) -> String,
) -> Vec<String> {
    let mut lines = Vec::new();
    for error in activity
        .interruption
        .iter()
        .chain(activity.tool.as_ref().and_then(|tool| tool.error.as_ref()))
        .chain(
            activity
                .tool
                .as_ref()
                .and_then(|tool| tool.projection_error.as_ref()),
        )
    {
        lines.push(format!("  {}", format_error(&error.code, &error.message)));
    }
    if let Some(error) = &activity.input_rejection {
        lines.push(format!("  {}", format_error(&error.code, &error.message)));
        lines.extend(
            error
                .issues
                .iter()
                .map(|issue| format!("  {}: {}", issue.path, issue.message)),
        );
    }
    lines
}

pub(super) fn push_timeline_plan_lines(
    language: Language,
    lines: &mut Vec<Line<'_>>,
    plan: &PlanProjection,
) {
    lines.push(Line::from(Span::styled(
        language.format(
            "tui.planTitle",
            &[
                format!("{}", plan.revision),
                status_label(language, &plan.status).to_string(),
            ],
        ),
        Style::default().fg(Color::DarkGray),
    )));
    lines.push(Line::from(Span::styled(
        plan.title.clone(),
        Style::default().add_modifier(Modifier::BOLD),
    )));
    lines.extend(Text::raw(plan.summary.clone()).lines);
    for (index, step) in plan.steps.iter().enumerate() {
        lines.push(Line::from(format!("{}. {}", index + 1, step.title)));
        lines.push(Line::from(format!("   {}", step.details)));
    }
}

pub(super) fn render_activity_plain(
    language: Language,
    output: &mut String,
    activity: &ActivityProjection,
) {
    output.push_str(&activity_summary(language, activity));
    output.push('\n');
    for error in tool_error_lines(activity, |code, message| {
        language.error_detail(code, message)
    }) {
        output.push_str(&error);
        output.push('\n');
    }
    for detail in tool_progress_details(language, activity) {
        output.push_str(&detail);
        output.push('\n');
    }
    if let Some(live) = activity.live_output.as_ref() {
        push_tool_stream_plain(output, "stdout", &live.stdout);
        push_tool_stream_plain(output, "stderr", &live.stderr);
    }
    if let Some(tool) = activity.tool.as_ref() {
        if let Some(process) = &tool.process {
            output.push_str(&format!("  $ {}\n", process.command));
            if activity.status != "active" {
                push_tool_stream_plain(output, "stdout", &process.output.stdout);
                push_tool_stream_plain(output, "stderr", &process.output.stderr);
            }
            if let Some(result) = &process.result {
                output.push_str(&format!(
                    "  exit={:?} · {} ms · timedOut={}\n",
                    result.exit_code, result.duration_ms, result.timed_out
                ));
            }
        }
        if let Some(shell) = tool.shell.as_ref() {
            output.push_str(&format!("  $ {}\n", shell.command));
            output.push_str(&language.format("tui.cwd", &[format!("{}", shell.cwd)]));
            if let Some(result) = shell.result.as_ref() {
                output.push_str(&language.format(
                    "tui.shellEnvironment",
                    &[
                        format!("{}", result.environment.shell),
                        format!("{}", result.environment.interactive),
                        format!("{}", result.environment.path_source),
                        format!("{}", result.environment.write_scope),
                        format!("{}", result.environment.home_writable),
                    ],
                ));
                let exit = result.exit_code.map_or_else(
                    || language.text("tui.signalTimeout").to_string(),
                    |code| code.to_string(),
                );
                output.push_str(&language.format(
                    "tui.shellExit",
                    &[
                        format!("{}", exit),
                        format!("{}", result.duration_ms),
                        format!("{}", result.captured_bytes),
                        format!(
                            "{}",
                            if result.timed_out {
                                language.text("tui.timedOut")
                            } else {
                                ""
                            }
                        ),
                        format!(
                            "{}",
                            if result.truncated {
                                language.text("tui.truncated")
                            } else {
                                ""
                            }
                        ),
                    ],
                ));
                push_tool_stream_plain(output, "stdout", &result.stdout);
                push_tool_stream_plain(output, "stderr", &result.stderr);
            }
        }
        for (index, change) in tool.file_changes.iter().enumerate() {
            if let Some(record) = &tool.record_id {
                output.push_str(&format!(
                    "  {} {} · /diff {} {}\n",
                    change_kind_label(language, &change.kind),
                    change.path,
                    record,
                    index
                ));
            }
        }
        for resource in &tool.resources {
            match (
                resource.kind.as_str(),
                resource.workspace_id.as_deref(),
                resource.logical_path.as_deref(),
                resource.uri.as_deref(),
            ) {
                ("workspacePath", Some(workspace_id), Some(logical_path), _) => {
                    output.push_str(&format!(
                        "  {} · /open {} {}\n",
                        resource.label, workspace_id, logical_path
                    ))
                }
                ("url", _, _, Some(uri)) => {
                    output.push_str(&format!("  {} · {uri}\n", resource.label));
                }
                _ => output.push_str(&format!("  {}\n", resource.label)),
            }
        }
    }
}

fn push_tool_stream_plain(output: &mut String, label: &str, stream: &str) {
    if stream.is_empty() {
        return;
    }
    output.push_str(&format!("  {label}:\n"));
    for line in stream.lines() {
        output.push_str(&format!("    {line}\n"));
    }
}

pub(super) fn tool_progress_details(
    language: Language,
    activity: &ActivityProjection,
) -> Vec<String> {
    let mut lines = Vec::new();
    if activity.status == "active" {
        if let Some(elapsed) = activity.started_at.as_ref().and_then(|started| {
            let started = started.parse::<u128>().ok()?;
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_millis()
                .checked_sub(started)
        }) {
            lines.push(
                language.format("tui.elapsed", &[format!("{:.1}", elapsed as f64 / 1_000.0)]),
            );
        }
        if let Some(output) = activity.live_output.as_ref() {
            lines.push(language.format(
                "tui.liveOutput",
                &[
                    format!("{}", output.stdout_bytes),
                    format!("{}", output.stderr_bytes),
                    format!(
                        "{}",
                        if output.truncated {
                            language.text("tui.latestOutputOnly")
                        } else {
                            ""
                        }
                    ),
                ],
            ));
        }
    }
    lines
}

pub(super) fn todo_run_ended(projection: &SessionProjection) -> bool {
    let Some(todo) = projection.todo_list.as_ref() else {
        return false;
    };
    projection
        .token_usage_history
        .iter()
        .any(|run| run.run_id == todo.run_id && run.outcome.is_some())
}

pub(super) fn todo_note(language: Language, projection: &SessionProjection) -> Option<String> {
    let todo = projection.todo_list.as_ref()?;
    if todo.items.is_empty() {
        return None;
    }
    let remaining = todo
        .items
        .iter()
        .filter(|item| item.status != "completed")
        .count();
    let ended = todo_run_ended(projection);
    (ended && remaining > 0)
        .then(|| language.format("tui.todoEndedRemaining", &[remaining.to_string()]))
}

pub(super) fn render_todo_plain(
    language: Language,
    output: &mut String,
    projection: &SessionProjection,
) {
    let Some(todo) = projection.todo_list.as_ref() else {
        return;
    };
    output.push_str(language.text("tui.todoTitle"));
    if let Some(note) = todo_note(language, projection) {
        output.push_str(&format!("{note}\n"));
    }
    if todo.items.is_empty() {
        output.push_str(language.text("tui.empty"));
        return;
    }
    let ended = todo_run_ended(projection);
    for item in &todo.items {
        let marker = match item.status.as_str() {
            "completed" => "[x]",
            "inProgress" if ended => "[ ]",
            "inProgress" => "[>]",
            "blocked" => "[!]",
            _ => "[ ]",
        };
        output.push_str(&format!(
            "  {marker} {} · {}\n",
            item.text,
            language.text(match item.status.as_str() {
                "completed" => "achbitGui.tasks.status.completed",
                "inProgress" if ended => "achbitGui.tasks.lastInProgress",
                "inProgress" => "achbitGui.tasks.status.inProgress",
                "blocked" => "achbitGui.tasks.status.blocked",
                _ => "achbitGui.tasks.status.pending",
            })
        ));
    }
}

pub(super) fn picker_style(selected: bool) -> Style {
    if selected {
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Reset)
    }
}

pub(super) fn activity_color(status: &str) -> Color {
    if status == "completed" {
        Color::Green
    } else if status == "active" {
        Color::Reset
    } else if matches!(status, "failed" | "denied" | "indeterminate") {
        Color::Red
    } else {
        Color::Yellow
    }
}

pub(super) fn cache_hit_label(projection: &SessionProjection) -> String {
    let usage = &projection.token_usage;
    if !usage.cache_available {
        return "--%".to_string();
    }
    usage
        .cache_hit_ratio
        .map(format_cache_percent)
        .unwrap_or_else(|| "--%".to_string())
}

fn format_cache_percent(ratio: f64) -> String {
    let rounded = (ratio * 100.0 * 10.0).round() / 10.0;
    if rounded.fract() == 0.0 {
        format!("{rounded:.0}%")
    } else {
        format!("{rounded:.1}%")
    }
}

pub(super) fn last_request_cache_summary(
    language: Language,
    usage: Option<&ContextUsageProjection>,
) -> (String, Option<f64>) {
    let Some(usage) = usage else {
        return ("N/A".into(), None);
    };
    let (Some(hit), Some(miss)) = (usage.cache_read_input_tokens, usage.cache_miss_input_tokens)
    else {
        return (
            language.format(
                "tui.cacheNotReported",
                &[format!("{}", format_number(usage.input_tokens))],
            ),
            None,
        );
    };
    let ratio = (usage.input_tokens > 0).then(|| hit as f64 / usage.input_tokens as f64);
    (
        language.format(
            "tui.cacheSummary",
            &[
                format!(
                    "{}",
                    ratio
                        .map(format_cache_percent)
                        .unwrap_or_else(|| "N/A".into())
                ),
                format!("{}", format_number(usage.input_tokens)),
                format!("{}", format_number(hit)),
                format!("{}", format_number(miss)),
            ],
        ),
        ratio,
    )
}

pub(super) fn cache_detail_label(language: Language, usage: &TokenUsageProjection) -> String {
    if !usage.cache_available {
        return language.format(
            "tui.cacheReportsUnavailable",
            &[
                format!("{}", usage.reported_call_count),
                format!("{}", usage.provider_call_count),
                format!("{}", cache_coverage_label(language, usage)),
            ],
        );
    }
    language.format(
        "tui.cacheReports",
        &[
            format!(
                "{}",
                usage
                    .cache_hit_ratio
                    .map(format_cache_percent)
                    .unwrap_or_else(|| "N/A".to_string())
            ),
            format!("{}", format_number(usage.cache_read_input_tokens)),
            format!("{}", format_number(usage.cache_miss_input_tokens)),
            format!("{}", usage.reported_call_count),
            format!("{}", usage.provider_call_count),
            format!("{}", cache_coverage_label(language, usage)),
        ],
    )
}

fn cache_coverage_label(language: Language, usage: &TokenUsageProjection) -> &'static str {
    if usage.cache_complete {
        language.text("tui.cacheComplete")
    } else if usage.cache_available {
        language.text("tui.cachePartial")
    } else {
        language.text("tui.cacheUnavailable")
    }
}

pub(super) fn render_plan_plain(
    language: Language,
    output: &mut String,
    plan: &PendingPlanProjection,
) {
    output.push_str(&language.format("tui.pendingPlanTitle", &[format!("{}", plan.revision)]));
    render_plan_body_plain(language, output, &plan.title, &plan.summary, &plan.steps);
    if plan
        .review
        .as_ref()
        .is_some_and(|review| review.status == "reviewing")
    {
        output.push_str(language.text("agent.plan.reviewing"));
        return;
    }
    if let Some(reason) = plan
        .review
        .as_ref()
        .and_then(|review| review.reason.as_deref())
    {
        output.push_str(&format!("{reason}\n"));
    }
    if !plan.workspace_requests.is_empty() {
        output.push_str(language.text("agent.plan.workspaceRequest"));
        for request in &plan.workspace_requests {
            output.push_str(&format!("\n{}", request.root_path));
        }
        output.push_str(&format!(
            "\n{}\n",
            language.text("agent.plan.confirmWorkspace")
        ));
    }
    output.push_str(language.text("tui.planResponseHint"));
}

pub(super) fn render_timeline_plan_plain(
    language: Language,
    output: &mut String,
    plan: &PlanProjection,
) {
    output.push_str(&language.format(
        "tui.planTitlePlain",
        &[
            format!("{}", plan.revision),
            status_label(language, &plan.status).to_string(),
        ],
    ));
    render_plan_body_plain(language, output, &plan.title, &plan.summary, &plan.steps);
}

fn render_plan_body_plain(
    language: Language,
    output: &mut String,
    title: &str,
    summary: &str,
    steps: &[ExecutionPlanStep],
) {
    output.push_str(&format!("{title}\n{summary}\n"));
    for (index, step) in steps.iter().enumerate() {
        output.push_str(&format!("{}. {}\n", index + 1, step.title));
        output.push_str(&format!("   {}\n", step.details));
        if let Some(verification) = step.verification.as_ref() {
            for item in verification {
                output.push_str(&language.format("tui.verification", &[format!("{}", item)]));
            }
        }
    }
}

pub(super) fn status_label<'a>(language: Language, status: &'a str) -> &'a str {
    let key = match status {
        "active" => "tui.status.active",
        "requested" => "tui.status.requested",
        "waiting" => "tui.status.waiting",
        "completed" => "tui.status.completed",
        "denied" => "tui.status.denied",
        "rejected" => "tui.status.rejected",
        "failed" => "tui.status.failed",
        "cancelled" => "tui.status.cancelled",
        "indeterminate" => "tui.status.indeterminate",
        "published" => "tui.status.published",
        "revisionRequested" => "tui.status.revisionRequested",
        "confirmed" => "tui.status.confirmed",
        "superseded" => "tui.status.superseded",
        "invalidated" => "tui.status.invalidated",
        _ => return status,
    };
    language.text(key)
}

pub(super) fn kind_label<'a>(language: Language, kind: &'a str) -> &'a str {
    let key = match kind {
        "run" => "tui.kind.run",
        "tool" => "tui.kind.tool",
        "providerHosted" => "tui.kind.providerHosted",
        "approval" => "tui.kind.approval",
        "plan" => "tui.kind.plan",
        "interaction" => "tui.kind.interaction",
        "user" => "tui.kind.user",
        "assistant" => "tui.kind.assistant",
        "system" => "tui.kind.system",
        _ => return kind,
    };
    language.text(key)
}

fn change_kind_label<'a>(language: Language, kind: &'a str) -> &'a str {
    let key = match kind {
        "create" => "tui.change.created",
        "modify" => "tui.change.modified",
        "delete" => "tui.change.deleted",
        _ => return kind,
    };
    language.text(key)
}

pub(super) fn reasoning_effort_label<'a>(language: Language, value: &'a str) -> &'a str {
    let key = match value {
        "low" => "tui.reasoning.low",
        "medium" => "tui.reasoning.medium",
        "high" => "tui.reasoning.high",
        "xhigh" => "tui.reasoning.xhigh",
        "max" => "tui.reasoning.max",
        _ => return value,
    };
    language.text(key)
}

pub(super) fn source_references(
    language: Language,
    references: Option<&achbit_kernel_client::SourceReferences>,
) -> String {
    let mut text = String::new();
    if let Some(references) = references {
        for citation in &references.citations {
            text.push_str(&format!(
                "- [{}](<{}>)\n",
                citation.title.replace('[', "\\[").replace(']', "\\]"),
                citation.url
            ));
        }
        if references.unresolved {
            text.push_str(language.text("agent.sources.unresolved"));
            text.push('\n');
        }
    }
    text
}
