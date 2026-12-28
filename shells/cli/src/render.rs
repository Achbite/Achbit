use crate::chat_style::Transcript;
mod decisions;
mod tools;

use achbit_kernel_client::{
    is_terminal_run_status, ActivityProjection, ExecutionPlanStep, PlanOperation,
    ProjectionMessage, SessionProjection, SessionTimelineItem, TodoListProjection,
};
use decisions::{render_approval, render_interaction, ApprovalAction};
use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use tools::{render_live_tool_output, render_tool_activity};

pub(super) fn recovery_hint(
    projection: &SessionProjection,
    recovery: achbit_kernel_client::ApprovalRecovery,
    interactive: bool,
) -> String {
    use crate::terminal_approval;
    let language = crate::language();
    // A slash command always targets the current chat, never a displayed child.
    let child = projection.agent_context.is_some();
    if interactive && !child {
        return terminal_approval::recovery_hint(language, recovery);
    }
    let mut lines = vec![terminal_approval::recovery_reason(language, recovery).to_owned()];
    let Some(run) = &projection.run else {
        return lines.remove(0);
    };
    let prefix = crate::RECOVERY_CLI
        .get()
        .map_or(Some("achbit-cli"), |p| p.as_deref());
    let command = prefix.filter(|_| {
        achbit_kernel_client::valid_session_path_id(&projection.session_id)
            && (run.run_id.starts_with("run:")
                || run
                    .run_id
                    .starts_with(&format!("{}:run:", projection.session_id)))
            && run
                .run_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
    });
    for (action, label) in terminal_approval::recovery_actions(language, recovery) {
        if !child {
            lines.push(format!("chat  /{action} {label}"));
        }
        if let Some(prefix) = command {
            let argument = if action == "cancel" {
                format!("cancel {}", run.run_id)
            } else {
                format!("ask /{action}")
            };
            lines.push(format!(
                "{prefix} --session {} {argument}",
                projection.session_id
            ));
        } else if action == "cancel" {
            lines.push(language.text("cli.cancelUsage").to_owned());
        }
    }
    lines.join("\n")
}

/// Output-local bookkeeping; Session remains the owner of ordering and state.
#[derive(Default)]
pub(crate) struct CliRenderState {
    interactive: bool,
    items: HashSet<String>,
    plans: HashMap<(String, u64), String>,
    activities: HashMap<String, ActivityProjection>,
    todo: Option<TodoListProjection>,
    text: HashMap<String, String>,
    active_stream: Option<String>,
    line_open: bool,
    preview_start: Option<usize>,
    history_only: bool,
    plan_preview: Option<(String, String)>,
    summarized_runs: HashSet<String>,
    queued_inputs: HashMap<String, String>,
    retry_attempt: Option<String>,
    draft_attempt: Option<DraftAttempt>,
}

struct DraftAttempt {
    run: String,
    request: String,
    id: String,
}

impl CliRenderState {
    pub(crate) fn after(projection: &SessionProjection) -> Self {
        Self {
            items: projection
                .timeline
                .iter()
                .map(|item| item.timeline_id().to_owned())
                .collect(),
            plans: projection
                .plans
                .iter()
                .map(|plan| ((plan.plan_id.clone(), plan.revision), plan.status.clone()))
                .collect(),
            activities: projection
                .activities
                .iter()
                .map(|activity| (activity.activity_id.clone(), activity.clone()))
                .collect(),
            todo: projection.todo_list.clone(),
            queued_inputs: projection
                .queued_inputs
                .iter()
                .map(|input| (input.message_id.clone(), input.status.clone()))
                .collect(),
            ..Self::default()
        }
    }

    pub(super) fn interactive(mut self, enabled: bool) -> Self {
        self.interactive = enabled;
        self
    }

    pub(crate) fn render(
        &mut self,
        out: &mut impl Transcript,
        projection: &SessionProjection,
    ) -> io::Result<()> {
        if let Some(previous) = &self.draft_attempt {
            let current = projection
                .assistant_draft
                .as_ref()
                .filter(|draft| draft.run_id == previous.run && draft.turn_id == previous.request)
                .and_then(|draft| draft.provider_attempt_id.as_deref())
                .or_else(|| {
                    projection
                        .provider_attempts
                        .iter()
                        .filter(|attempt| {
                            attempt.run_id == previous.run
                                && attempt.provider_request_id == previous.request
                        })
                        .max_by_key(|attempt| attempt.attempt)
                        .map(|attempt| attempt.provider_attempt_id.as_str())
                });
            if current.is_some_and(|id| id != previous.id) {
                // The logical output slot is reused after retry, its old prefix is not.
                self.finish_text(out)?;
                self.text.clear();
                self.plan_preview = None;
                self.draft_attempt = None;
            }
        }
        if let Some(attempt) = projection
            .provider_attempts
            .last()
            .filter(|attempt| attempt.phase == "retryWaiting")
        {
            if self.retry_attempt.as_ref() != Some(&attempt.provider_attempt_id) {
                self.finish_text(out)?;
                writeln!(
                    out,
                    "{}",
                    crate::language()
                        .format("cli.retryAttempt", &[(attempt.attempt + 1).to_string()])
                )?;
                self.retry_attempt = Some(attempt.provider_attempt_id.clone());
            }
        }
        for input in &projection.queued_inputs {
            if self.queued_inputs.get(&input.message_id) != Some(&input.status) {
                self.finish_text(out)?;
                let status = if input.status == "queued" {
                    crate::language().text("cli.queued")
                } else {
                    crate::language().text("cli.notApplied")
                };
                writeln!(out, "{status}: {}", input.text)?;
                for reference in &input.filesystem_references {
                    writeln!(
                        out,
                        "{}",
                        crate::language()
                            .format("cli.attachment", &[reference.display_name.to_string()])
                    )?;
                }
                self.queued_inputs
                    .insert(input.message_id.clone(), input.status.clone());
            }
        }
        // Finish a streamed block before any newly observed status can interrupt it.
        if let Some(active) = self.active_stream.clone() {
            let committed = projection.timeline.iter().find_map(|item| {
                let (stream, content) = committed_text(projection, item)?;
                (stream == Some(active.as_str())).then_some(content)
            });
            if let Some(content) = committed {
                self.write_text(out, &active, content)?;
                self.finish_text(out)?;
            } else if projection.assistant_draft.as_ref().is_some_and(|draft| {
                draft
                    .blocks
                    .iter()
                    .any(|block| block.text().is_some_and(|(id, _)| id == active))
            }) {
                self.render_draft(out, projection)?;
                let boundary = projection.run.as_ref().is_some_and(|run| {
                    run.status == "waiting" || is_terminal_run_status(&run.status)
                });
                if self.active_stream.is_some() && !boundary {
                    return out.flush();
                }
                self.finish_text(out)?;
            } else {
                self.finish_text(out)?;
            }
        }

        // timelineId is stable; sequence is a fact version, not a display cursor.
        for item in &projection.timeline {
            match item {
                SessionTimelineItem::Message {
                    message_id,
                    stream_id,
                    ..
                } => {
                    if self.items.contains(item.timeline_id()) {
                        continue;
                    }
                    let message = projection
                        .messages
                        .iter()
                        .find(|message| message.message_id == *message_id)
                        .expect("validated Session timeline message reference");
                    if self.interactive && message.role == "user" {
                        if let Some(screen) = out.screen() {
                            screen.user(message, &projection.interactions)?;
                        } else {
                            writeln!(out, "achbit> {}\n", message.display_text())?;
                        }
                    } else if let Some(stream) = stream_id {
                        self.write_text(out, stream, message.display_text())?;
                        self.finish_text(out)?;
                    } else if let ("assistant", Some(screen)) =
                        (message.role.as_str(), out.screen())
                    {
                        screen.assistant(message.display_text())?;
                    } else {
                        writeln!(out, "{}: {}", message.role, message.display_text())?;
                    }
                    render_attachments(out, message)?;
                    render_source_references(out, message.source_references.as_ref())?;
                }
                SessionTimelineItem::Narrative {
                    narrative_id,
                    stream_id,
                    ..
                } => {
                    if self.items.contains(item.timeline_id()) {
                        continue;
                    }
                    let narrative = projection
                        .narratives
                        .iter()
                        .find(|value| value.narrative_id == *narrative_id)
                        .expect("validated Session timeline narrative reference");
                    self.write_text(out, stream_id, narrative.display_text())?;
                    self.finish_text(out)?;
                    render_source_references(out, narrative.source_references.as_ref())?;
                }
                SessionTimelineItem::Plan {
                    plan_id, revision, ..
                } => {
                    let plan = projection
                        .plans
                        .iter()
                        .find(|plan| plan.plan_id == *plan_id && plan.revision == *revision)
                        .expect("validated Session timeline plan reference");
                    let key = (plan.plan_id.clone(), plan.revision);
                    match self.plans.get(&key) {
                        None => render_plan_document(
                            out,
                            plan.revision,
                            &plan.status,
                            &plan.title,
                            &plan.summary,
                            &plan.steps,
                            &plan.mutation_manifest,
                        )?,
                        Some(status) if status != &plan.status => writeln!(
                            out,
                            "{}",
                            crate::language().format(
                                "cli.planStatus",
                                &[plan.revision.to_string(), plan.status.to_string()]
                            )
                        )?,
                        Some(_) => {}
                    }
                    self.plans.insert(key, plan.status.clone());
                }
                SessionTimelineItem::ToolGroup { activity_ids, .. } => {
                    for id in activity_ids {
                        let activity = projection
                            .activities
                            .iter()
                            .find(|activity| activity.activity_id == *id)
                            .expect("validated Session timeline activity reference");
                        if self.activities.get(id) != Some(activity) {
                            if self.interactive
                                && out.screen().is_some()
                                && question_in_chat(projection, activity)
                            {
                                self.activities.insert(id.clone(), activity.clone());
                                continue;
                            }
                            let previous = self.activities.get(id);
                            if let Some(previous) = previous.filter(|previous| {
                                activity.kind == "tool"
                                    && activity.status == "active"
                                    && previous.status == "active"
                                    && previous.started_at == activity.started_at
                                    && previous.sequence == activity.sequence
                                    && previous.tool == activity.tool
                                    && previous.label == activity.label
                            }) {
                                if let Some(output) = activity.live_output.as_ref() {
                                    render_live_tool_output(
                                        out,
                                        output,
                                        previous.live_output.as_ref(),
                                    )?;
                                }
                            } else {
                                render_tool_activity(out, projection, activity)?;
                            }
                            self.activities.insert(id.clone(), activity.clone());
                        }
                    }
                }
            }
            self.items.insert(item.timeline_id().to_owned());
        }
        if self.todo.as_ref() != projection.todo_list.as_ref() {
            render_todo(out, projection)?;
            self.todo = projection.todo_list.clone();
        }
        if !self.history_only {
            self.render_draft(out, projection)?;
        }
        // Only a live draft can receive more deltas. Committed items are
        // deduplicated by their timeline IDs, so their text can be released.
        self.text.retain(|stream, _| {
            projection.assistant_draft.as_ref().is_some_and(|draft| {
                draft
                    .blocks
                    .iter()
                    .any(|block| block.text().is_some_and(|(id, _)| id == stream))
            })
        });
        out.flush()
    }

    fn write_text(
        &mut self,
        out: &mut impl Transcript,
        stream: &str,
        content: &str,
    ) -> io::Result<()> {
        let previous = self.text.get(stream).map(String::as_str).unwrap_or("");
        let start = previous.len();
        let delta = content.strip_prefix(previous).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                crate::language().text("cli.streamMismatch"),
            )
        })?;
        if delta.is_empty() {
            return Ok(());
        }
        if self.active_stream.as_deref() != Some(stream) {
            self.finish_text(out)?;
        }
        // The inline editor owns the changing preview until the block settles.
        // Raw output clients continue to receive untouched deltas immediately.
        if out.screen().is_some() {
            self.preview_start.get_or_insert(start);
        } else {
            out.write_all(delta.as_bytes())?;
            self.line_open = !content.ends_with('\n');
        }
        self.active_stream = Some(stream.to_owned());
        self.text
            .entry(stream.to_owned())
            .or_default()
            .push_str(delta);
        Ok(())
    }

    fn render_draft(
        &mut self,
        out: &mut impl Transcript,
        projection: &SessionProjection,
    ) -> io::Result<()> {
        let Some(draft) = projection.assistant_draft.as_ref() else {
            return Ok(());
        };
        if let Some(id) = &draft.provider_attempt_id {
            if self
                .draft_attempt
                .as_ref()
                .is_none_or(|previous| &previous.id != id)
            {
                self.draft_attempt = Some(DraftAttempt {
                    run: draft.run_id.clone(),
                    request: draft.turn_id.clone(),
                    id: id.clone(),
                });
            }
        }
        for block in &draft.blocks {
            if let Some((stream, content)) = block.text() {
                // A committed block supersedes its draft even if both are visible
                // in the projection delivered during the handoff.
                if projection.timeline.iter().any(|item| {
                    committed_text(projection, item).is_some_and(|(id, _)| id == Some(stream))
                }) {
                    continue;
                }
                self.write_text(out, stream, content)?;
            }
        }
        if let Some(preview) = draft.plan_preview.as_ref() {
            let key = format!("{}:{}", draft.turn_id, preview.provider_call_id);
            let status = crate::language().format(
                "cli.planDraft",
                &[preview.title.to_string(), (preview.steps.len()).to_string()],
            );
            if self.plan_preview.as_ref() != Some(&(key.clone(), status.clone())) {
                self.finish_text(out)?;
                writeln!(out, "{status}")?;
                self.plan_preview = Some((key, status));
            }
        }
        Ok(())
    }

    pub(crate) fn preview(&self) -> &str {
        match (&self.active_stream, self.preview_start) {
            (Some(id), Some(offset)) => &self.text[id][offset..],
            _ => "",
        }
    }

    pub(crate) fn finish_text(&mut self, out: &mut impl Transcript) -> io::Result<()> {
        if self.preview_start.is_some() {
            if let Some(screen) = out.screen() {
                screen.assistant(self.preview())?;
            } else {
                writeln!(
                    out,
                    "{}",
                    self.preview()
                        .replace(|c: char| c.is_control() && !matches!(c, '\n' | '\t'), "")
                )?;
            }
            self.preview_start = None;
        }
        if self.line_open {
            writeln!(out)?;
        }
        self.line_open = false;
        self.active_stream = None;
        out.flush()
    }

    pub(crate) fn render_action_required(
        &mut self,
        out: &mut impl Transcript,
        projection: &SessionProjection,
    ) -> io::Result<()> {
        if out.screen().is_some()
            && projection.approval_recovery().is_none()
            && projection.pending_plan.is_none()
            && projection.pending_interaction.is_none()
            && projection.current_approvals().next().is_none()
        {
            return Ok(());
        }
        self.render_human_decisions(out, projection)?;
        if !crate::approval_action_required(projection) {
            for approval in projection.current_approvals() {
                render_approval(out, approval, ApprovalAction::Reviewing)?;
            }
        }
        out.flush()
    }

    pub(crate) fn render_human_decisions(
        &mut self,
        out: &mut impl Transcript,
        projection: &SessionProjection,
    ) -> io::Result<()> {
        self.finish_text(out)?;
        if let Some(recovery) = projection.approval_recovery() {
            for approval in projection.current_approvals() {
                render_approval(out, approval, ApprovalAction::History)?;
            }
            writeln!(
                out,
                "{}",
                recovery_hint(projection, recovery, self.interactive)
            )?;
            return out.flush();
        }
        if let Some(plan) = projection.pending_plan.as_ref() {
            let key = (plan.plan_id.clone(), plan.revision);
            if !self.plans.contains_key(&key) {
                render_plan_document(
                    out,
                    plan.revision,
                    &plan.status,
                    &plan.title,
                    &plan.summary,
                    &plan.steps,
                    &plan.mutation_manifest,
                )?;
                self.plans.insert(key, plan.status.clone());
            }
            if plan.is_model_reviewing(projection.run.as_ref()) {
                writeln!(out, "{}", crate::language().text("cli.planReviewing"))?;
            } else {
                if let Some(reason) = plan
                    .review
                    .as_ref()
                    .and_then(|review| review.reason.as_deref())
                {
                    writeln!(
                        out,
                        "{}",
                        crate::language().format("cli.planReview", &[reason.to_string()])
                    )?;
                }
                if !plan.workspace_requests.is_empty() {
                    writeln!(out, "{}", crate::language().text("cli.planWorkspace"))?;
                    for request in &plan.workspace_requests {
                        writeln!(out, "  {}", request.root_path)?;
                    }
                }
                writeln!(
                    out,
                    "{}",
                    crate::language().format("cli.planReply", &[projection.session_id.to_string()])
                )?;
            }
        }
        if let Some(interaction) = projection.pending_interaction.as_ref() {
            render_interaction(out, interaction)?;
            if self.interactive && out.screen().is_some() {
                writeln!(out, "  {}\n", crate::language().text("cli.answerHint"))?;
            } else {
                writeln!(
                    out,
                    "{}",
                    crate::language()
                        .format("cli.continueReply", &[projection.session_id.to_string()])
                )?;
            }
        }
        let multiple = projection.human_approvals().nth(1).is_some();
        for approval in projection.human_approvals() {
            let prefix = crate::conversation_input::approval_reply_prefix(approval, multiple);
            let action = if self.interactive {
                ApprovalAction::Chat(&prefix)
            } else {
                ApprovalAction::Reply(&prefix)
            };
            render_approval(out, approval, action)?;
        }
        out.flush()
    }

    pub(crate) fn finish_run(
        &mut self,
        out: &mut impl Transcript,
        projection: &SessionProjection,
    ) -> io::Result<()> {
        self.finish_text(out)?;
        if let Some(run) = projection
            .run
            .as_ref()
            .filter(|run| is_terminal_run_status(&run.status))
        {
            self.render_file_changes(out, projection, &run.run_id)?;
        }
        out.flush()
    }

    fn render_file_changes(
        &mut self,
        out: &mut impl Write,
        projection: &SessionProjection,
        run_id: &str,
    ) -> io::Result<()> {
        if !self.summarized_runs.insert(run_id.to_owned()) {
            return Ok(());
        }
        let mut members = HashSet::new();
        for task in projection
            .agent_tasks
            .iter()
            .flatten()
            .filter(|task| task.parent_run_id == run_id)
        {
            if members.insert(&task.agent_session_id) {
                writeln!(
                    out,
                    "{}",
                    crate::language().format(
                        "cli.childShow",
                        &[
                            task.display_name.to_string(),
                            task.agent_session_id.to_string()
                        ]
                    )
                )?;
            }
        }
        let changes = projection.file_changes_for_run(run_id);
        if !changes.is_empty() {
            writeln!(
                out,
                "{}",
                crate::language().format("cli.runChanges", &[run_id.to_string()])
            )?;
            for (record, index, change) in changes {
                writeln!(
                    out,
                    "  {} {} · achbit-cli diff --session {} {} {}",
                    change.kind, change.path, projection.session_id, record, index
                )?;
            }
        }
        Ok(())
    }
}

fn committed_text<'a>(
    projection: &'a SessionProjection,
    item: &'a SessionTimelineItem,
) -> Option<(Option<&'a str>, &'a str)> {
    match item {
        SessionTimelineItem::Message {
            message_id,
            stream_id,
            ..
        } => projection
            .messages
            .iter()
            .find(|message| message.message_id == *message_id)
            .map(|message| (stream_id.as_deref(), message.display_text())),
        SessionTimelineItem::Narrative {
            narrative_id,
            stream_id,
            ..
        } => projection
            .narratives
            .iter()
            .find(|narrative| narrative.narrative_id == *narrative_id)
            .map(|narrative| (Some(stream_id.as_str()), narrative.display_text())),
        _ => None,
    }
}

fn render_plan_document(
    out: &mut impl Write,
    revision: u64,
    status: &str,
    title: &str,
    summary: &str,
    steps: &[ExecutionPlanStep],
    operations: &[PlanOperation],
) -> io::Result<()> {
    writeln!(
        out,
        "Plan · revision {revision} · {status}\n{title}\n{summary}"
    )?;
    for (index, step) in steps.iter().enumerate() {
        writeln!(out, "{}. {}", index + 1, step.title)?;
        for line in step.details.lines() {
            writeln!(out, "   {line}")?;
        }
        if let Some(verification) = step.verification.as_ref() {
            for item in verification {
                writeln!(
                    out,
                    "{}",
                    crate::language().format("cli.verification", &[item.to_string()])
                )?;
            }
        }
    }
    if !operations.is_empty() {
        writeln!(out, "{}", crate::language().text("cli.changeScope"))?;
        for operation in operations {
            write!(
                out,
                "  [{}] {}",
                operation.workspace_id, operation.operation
            )?;
            if let Some(target) = &operation.target {
                write!(out, " {target}")?;
            }
            if let Some(paths) = &operation.writable_paths {
                if paths.is_empty() {
                    write!(out, "{}", crate::language().text("cli.noProjectWrites"))?;
                }
                for target in paths {
                    write!(
                        out,
                        " · {}{}",
                        target.path,
                        if target.kind == "directory" { "/" } else { "" }
                    )?;
                }
            }
            writeln!(out)?;
        }
    }
    Ok(())
}

pub(crate) fn render_action_required_if_any(
    out: &mut impl Transcript,
    projection: &SessionProjection,
) -> io::Result<()> {
    CliRenderState::default().render_action_required(out, projection)
}

pub(crate) fn render_projection(
    out: &mut impl Transcript,
    projection: &SessionProjection,
) -> io::Result<()> {
    writeln!(
        out,
        "session={} revision={} run={}",
        projection.session_id,
        projection.revision,
        projection.run.as_ref().map_or_else(
            || "-".to_owned(),
            |run| format!("{}:{}", run.run_id, run.status)
        )
    )?;
    projection_contents(out, projection, false)
}

/// Interactive chat uses the compact turn summary.
/// Keep /show and redirected output complete, even for an unused session.
pub(super) fn render_chat_projection(
    out: &mut impl Transcript,
    projection: &SessionProjection,
) -> io::Result<()> {
    projection_contents(out, projection, true)
}

// Pending questions have their own prompt. Answered ones are quoted by the
// user message. Keep orphaned and cancelled activities in the transcript.
fn question_in_chat(projection: &SessionProjection, activity: &ActivityProjection) -> bool {
    if activity.kind != "interaction" {
        return false;
    }
    let Some(question) = projection.interactions.iter().find(|q| {
        q.run_id == activity.run_id && activity.call_id.as_deref() == Some(q.call_id.as_str())
    }) else {
        return false;
    };
    projection
        .pending_interaction
        .as_ref()
        .is_some_and(|q| q.interaction_id == question.interaction_id)
        || projection.messages.iter().any(|m| {
            m.reply_to_interaction
                .as_ref()
                .is_some_and(|r| r.interaction_id == question.interaction_id)
        })
}

fn projection_contents(
    out: &mut impl Transcript,
    projection: &SessionProjection,
    interactive: bool,
) -> io::Result<()> {
    if !projection.session_directory_indexes.is_empty()
        && (!interactive || projection.session_directory_indexes.len() > 1)
    {
        writeln!(out, "{}", crate::language().text("cli.directoryIndex"))?;
        for binding in &projection.session_directory_indexes {
            if interactive {
                writeln!(out, "  {}", binding.display_name)?;
            } else {
                writeln!(out, "  {} ({})", binding.display_name, binding.workspace_id)?;
            }
        }
    }
    let mut state = CliRenderState::default().interactive(interactive);
    // The first live poll draws any unfinished block in the editable region.
    state.history_only = out.screen().is_some();
    state.render(out, projection)?;
    state.finish_text(out)?;
    for activity in projection
        .activities
        .iter()
        .filter(|activity| activity.kind != "tool")
    {
        if state.history_only
            && (question_in_chat(projection, activity)
                || (activity.kind == "run" && activity.status == "completed"))
        {
            continue;
        }
        writeln!(
            out,
            "{} [{}]: {}",
            activity.kind, activity.status, activity.label
        )?;
    }
    for round in &projection.file_change_rounds {
        if projection
            .run
            .as_ref()
            .is_some_and(|run| run.run_id == round.run_id && !is_terminal_run_status(&run.status))
        {
            continue;
        }
        state.render_file_changes(out, projection, &round.run_id)?;
    }
    if !interactive {
        render_usage(out, projection)?;
    } else if projection
        .run
        .as_ref()
        .is_some_and(|run| is_terminal_run_status(&run.status))
    {
        crate::chat_style::summary(out, projection)?;
    }
    state.render_action_required(out, projection)?;
    render_terminal_error(out, projection)
}

pub(crate) fn render_todo(out: &mut impl Write, projection: &SessionProjection) -> io::Result<()> {
    let Some(todo) = projection.todo_list.as_ref() else {
        return Ok(());
    };
    writeln!(out, "{}", crate::language().text("cli.tasks"))?;
    if todo.items.is_empty() {
        writeln!(out, "{}", crate::language().text("cli.emptyList"))?;
        return Ok(());
    }
    for item in &todo.items {
        let marker = match item.status.as_str() {
            "completed" => "[x]",
            "inProgress" => "[>]",
            "blocked" => "[!]",
            _ => "[ ]",
        };
        writeln!(
            out,
            "  {marker} {} · {}",
            item.text,
            crate::language().text(match item.status.as_str() {
                "completed" => "achbitGui.tasks.status.completed",
                "inProgress" => "achbitGui.tasks.status.inProgress",
                "blocked" => "achbitGui.tasks.status.blocked",
                _ => "achbitGui.tasks.status.pending",
            })
        )?;
    }
    Ok(())
}

pub(crate) fn render_usage(out: &mut impl Write, projection: &SessionProjection) -> io::Result<()> {
    let usage = &projection.token_usage;
    let cache = match (usage.cache_available, usage.cache_hit_ratio) {
        (true, Some(ratio)) => format!("{:.0}%", ratio * 100.0),
        _ => "--%".to_string(),
    };
    let coverage = if usage.cache_complete {
        "complete"
    } else if usage.cache_available {
        "partial"
    } else {
        "unavailable"
    };
    writeln!(
        out,
        "{}",
        crate::language().format(
            "cli.tokenUsage",
            &[
                usage.provider_call_count.to_string(),
                usage.input_tokens.to_string(),
                usage.output_tokens.to_string(),
                cache.to_string(),
                usage.cache_read_input_tokens.to_string(),
                usage.cache_miss_input_tokens.to_string(),
                usage.reported_call_count.to_string(),
                usage.provider_call_count.to_string(),
                coverage.to_string()
            ]
        )
    )?;
    Ok(())
}

pub(crate) fn render_attachments(
    out: &mut impl Write,
    message: &ProjectionMessage,
) -> io::Result<()> {
    if !message.filesystem_references.is_empty() {
        writeln!(
            out,
            "{}",
            crate::language().format(
                "cli.fileReference",
                &[(message
                    .filesystem_references
                    .iter()
                    .map(|reference| reference.display_name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "))
                .to_string()]
            )
        )?;
    }
    Ok(())
}

pub(crate) fn render_final_message(
    out: &mut impl Write,
    projection: &SessionProjection,
    after_message_count: usize,
) -> io::Result<()> {
    if let Some(message) = projection.last_assistant_message(after_message_count) {
        writeln!(out, "{}", message.display_text())?;
        render_source_references(out, message.source_references.as_ref())?;
    }
    Ok(())
}

fn render_source_references(
    out: &mut impl Write,
    references: Option<&achbit_kernel_client::SourceReferences>,
) -> io::Result<()> {
    if let Some(references) = references {
        for citation in &references.citations {
            writeln!(
                out,
                "- [{}](<{}>)",
                citation.title.replace('[', "\\[").replace(']', "\\]"),
                citation.url
            )?;
        }
        if references.unresolved {
            writeln!(out, "{}", crate::language().text("cli.missingSources"))?;
        }
    }
    Ok(())
}

pub(crate) fn render_run_state(
    out: &mut impl Write,
    projection: &SessionProjection,
) -> io::Result<()> {
    if let Some(run) = projection.run.as_ref() {
        writeln!(out, "run {}: {}", run.run_id, run.status)?;
        render_remaining(out, projection)?;
        render_usage(out, projection)?;
    }
    Ok(())
}

pub(super) fn render_remaining(
    out: &mut impl Write,
    projection: &SessionProjection,
) -> io::Result<()> {
    if let Some(run) = &projection.run {
        if achbit_kernel_client::is_terminal_run_status(&run.status) {
            if let Some(todo) = projection
                .todo_list
                .as_ref()
                .filter(|todo| todo.run_id == run.run_id)
            {
                let remaining = todo
                    .items
                    .iter()
                    .filter(|item| item.status != "completed")
                    .count();
                if remaining > 0 {
                    writeln!(
                        out,
                        "{}",
                        crate::language()
                            .format("tui.todoEndedRemaining", &[remaining.to_string()])
                    )?;
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn render_terminal_error(
    out: &mut impl Write,
    projection: &SessionProjection,
) -> io::Result<()> {
    if let Some(error) = projection.terminal_error.as_ref() {
        writeln!(out, "{}: {}", error.code, error.message)?;
        if let Some(details) = &error.diagnostics {
            writeln!(
                out,
                "  {} · {} · {}",
                details.source, details.phase, details.category
            )?;
            for cause in &details.causes {
                writeln!(
                    out,
                    "  {}{}",
                    cause.message,
                    cause
                        .os_code
                        .map(|code| format!(" [OS {code}]"))
                        .unwrap_or_default()
                )?;
            }
            for secondary in &details.secondary {
                writeln!(
                    out,
                    "{}",
                    crate::language().format(
                        "cli.secondaryError",
                        &[secondary.code.to_string(), secondary.message.to_string()]
                    )
                )?;
            }
        }
        if let Some(snapshot) = &projection.failure_snapshot {
            writeln!(
                out,
                "{}",
                crate::language().format(
                    "cli.failureState",
                    &[
                        snapshot.revision.to_string(),
                        (snapshot.provider_attempt_ids.len()).to_string()
                    ]
                )
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
