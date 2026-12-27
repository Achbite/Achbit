mod activity;
mod plain;
use self::activity::{activity_summary, push_activity_summary};
pub(crate) use self::activity::{failure_details, tool_details};
use self::context::{context_lines, format_number, percent_label, render_context_plain};
pub(crate) use self::decisions::decision_details;
use self::decisions::decision_lines;
use self::timeline::{
    activity_color, cache_detail_label, cache_hit_label, kind_label, last_request_cache_summary,
    picker_style, push_timeline_plan_lines, queued_input_lines, reasoning_effort_label,
    render_activity_plain, render_plan_plain, render_timeline_plan_plain, render_todo_plain,
    round_change_lines, source_references, status_label, timeline_items, todo_note, todo_run_ended,
    tool_error_lines, tool_progress_details,
};
mod context;
mod decisions;
mod pet_picker;
mod pickers;
mod timeline;
mod turn_navigation;
mod welcome;
use crate::app::TuiApp;
use crate::document::Document;
use crate::i18n::Language;
use crate::transcript::{self, Role, Transcript};
const AC_MARK: [&str; 2] = ["▄▀▀▄ ▄▀▀▀", "█▀▀█ ▀▄▄▄"];
use achbit_kernel_client::{
    ActivityProjection, AssistantDraftProjection, ContextCompositionProjection,
    ContextUsageProjection, ExecutionPlanStep, NarrativeProjection, PendingPlanProjection,
    PlanProjection, ProjectionMessage, SessionProjection, SessionTimelineItem,
    TokenUsageProjection,
};
use ratatui::{
    layout::{Constraint, Direction, Layout, Margin, Rect},
    prelude::Frame,
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{
        Block, BorderType, Borders, Clear, Padding, Paragraph, Scrollbar, ScrollbarState, Wrap,
    },
};
use std::{
    cell::RefCell,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone)]
pub struct Renderer {
    animation_started: Instant,
    transcript: RefCell<Option<TranscriptCache>>,
    pub(crate) turn_navigation: std::cell::Cell<turn_navigation::TurnNavigation>,
}

#[derive(Clone, PartialEq)]
struct TranscriptKey {
    language: Language,
    session: Option<(String, u64)>,
    draft: Option<AssistantDraftProjection>,
    live_output: Vec<(String, achbit_kernel_client::ToolOutputProjection)>,
    reasoning: bool,
    width: u16,
}

#[derive(Clone)]
struct TranscriptCache {
    key: TranscriptKey,
    document: Transcript,
}

impl Default for Renderer {
    fn default() -> Self {
        Self {
            animation_started: Instant::now(),
            transcript: RefCell::new(None),
            turn_navigation: Default::default(),
        }
    }
}

pub(crate) fn working_indicator(app: &TuiApp, tick: usize) -> Option<String> {
    let language = app.language();
    if app.connection_error().is_some() {
        return None;
    }
    let projection = app.projection()?;
    let run = projection.run.as_ref()?;
    if !app.is_run_pending() {
        return None;
    }
    let frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    let mut label = run_label(language, Some(projection));
    if run.status == "running" {
        let mut active = 0;
        let mut queued = 0;
        let mut awaiting_approval = 0;
        let mut latest = None;
        for activity in projection.activities.iter().rev() {
            if activity.run_id != run.run_id
                || activity.kind != "tool"
                || activity.not_executed.is_some()
            {
                continue;
            }
            match activity.status.as_str() {
                "active" => {
                    active += 1;
                    latest.get_or_insert(activity);
                }
                "requested" | "waiting" => {
                    if projection.current_approvals().any(|approval| {
                        activity.call_id.as_deref() == Some(approval.call_id.as_str())
                    }) {
                        awaiting_approval += 1;
                    } else if activity.status == "requested" {
                        queued += 1;
                    }
                }
                _ => {}
            }
        }
        if active > 1 {
            label.push_str(" · ");
            label.push_str(&language.format("tui.activeTools", &[active.to_string()]));
        }
        if awaiting_approval > 0 {
            label.push_str(" · ");
            label.push_str(
                &language.format("tui.awaitingApproval", &[awaiting_approval.to_string()]),
            );
        }
        if queued > 0 {
            label.push_str(" · ");
            label.push_str(&language.format("tui.queuedTools", &[queued.to_string()]));
        }
        if let Some(activity) = latest {
            label.push_str(&format!(
                " · {}",
                activity
                    .tool
                    .as_ref()
                    .map(|tool| tool.operation.as_str())
                    .unwrap_or(&activity.label)
            ));
            // The status line is redrawn even when a quiet command publishes no
            // output or journal event; do not rebuild the entire transcript to tick.
            if let Some(elapsed) = tool_progress_details(language, activity).first() {
                label.push_str(&format!(" · {elapsed}"));
            }
        }
    }
    if run.status == "running" && label == language.text("tui.running") {
        if let Some(draft) = projection
            .assistant_draft
            .as_ref()
            .filter(|d| d.run_id == run.run_id)
        {
            let key = match draft.activity.as_ref() {
                Some(a) if a.purpose == "contextCompaction" => "agent.activity.compacting",
                Some(a) if a.purpose == "approvalReview" => "agent.activity.reviewing",
                Some(a) if a.phase == "reasoning" => "agent.activity.reasoning",
                Some(a) if a.phase == "waitingResponse" => "agent.activity.waitingResponse",
                Some(a) if a.phase == "awaitingOutput" => "agent.activity.awaitingOutput",
                Some(a) if a.phase == "generatingOutput" => "tui.answering",
                _ if draft.blocks.iter().any(|block| block.text().is_some()) => "tui.answering",
                _ => "tui.running",
            };
            label = language.text(key).into();
        }
    }
    Some(
        language.format(
            "tui.working",
            &[
                if app.appearance.motion {
                    frames[tick % frames.len()]
                } else {
                    "•"
                }
                .into(),
                label,
            ],
        ),
    )
}

// Optional shortcuts may disappear, but a partial key combination is misleading.
fn append_shortcuts(line: &mut String, hints: &str, width: u16) {
    let mut available = usize::from(width).saturating_sub(Span::raw(line.as_str()).width());
    for hint in hints
        .split('·')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let separator = if line.is_empty() { "" } else { " · " };
        let needed = Span::raw(separator).width() + Span::raw(hint).width();
        if needed > available {
            break;
        }
        line.push_str(separator);
        line.push_str(hint);
        available -= needed;
    }
}

fn clipped(text: &str, width: u16) -> String {
    let text = text.replace(['\n', '\r', '\t'], " ");
    let source = Line::from(text.as_str());
    let limit = usize::from(width);
    if source.width() <= limit {
        return text;
    }
    if limit == 0 {
        return String::new();
    }
    let mut result = String::new();
    let mut used = 0;
    for grapheme in source.styled_graphemes(Style::default()) {
        let cells = Span::raw(grapheme.symbol).width();
        if used + cells >= limit {
            break;
        }
        result.push_str(grapheme.symbol);
        used += cells;
    }
    result.push('…');
    result
}

fn run_label(language: Language, projection: Option<&SessionProjection>) -> String {
    let Some(projection) = projection else {
        return language.text("tui.initializing").into();
    };
    let Some(run) = &projection.run else {
        return language.text("tui.ready").into();
    };
    if run.approval_recovery.is_some() && matches!(run.status.as_str(), "running" | "waiting") {
        return language.text("tui.waiting").into();
    }
    if projection.human_approvals().next().is_none()
        && projection.current_approvals().next().is_some()
        && projection.pending_plan.is_none()
        && projection.pending_interaction.is_none()
        && projection.pending_decision_children().next().is_none()
    {
        return language.text("agent.permission.reviewing").into();
    }
    if run.status == "running" {
        if let Some(attempt) = projection
            .provider_attempts
            .last()
            .filter(|item| item.run_id == run.run_id)
        {
            if attempt.phase == "retryWaiting" {
                return language.format("tui.retryWaiting", &[format!("{}", attempt.attempt + 1)]);
            }
            if attempt.phase == "started" && attempt.attempt > 1 {
                return language.format("tui.retryConnecting", &[format!("{}", attempt.attempt)]);
            }
        }
    }
    match run.status.as_str() {
        "running" => language.text("tui.running"),
        "waiting" => match run.waiting_reason.as_deref() {
            Some("approval") => language.text("tui.waitingApproval"),
            Some("plan") => language.text("tui.waitingPlan"),
            Some("userInput") => language.text("tui.waitingReply"),
            _ => language.text("tui.waiting"),
        },
        "releasing" => language.text("tui.releasing"),
        "releaseFailed" => language.text("tui.releaseFailed"),
        "completed" => language.text("tui.completed"),
        "failed" => language.text("tui.failedHint"),
        "cancelled" => language.text("tui.cancelled"),
        "indeterminate" => language.text("tui.indeterminateHint"),
        other => other,
    }
    .into()
}

fn multiline_text(lines: Vec<Line<'static>>) -> Text<'static> {
    let has_newline = |line: &Line<'_>| line.spans.iter().any(|span| span.content.contains('\n'));
    if !lines.iter().any(has_newline) {
        return Text::from(lines);
    }
    let mut result = Vec::with_capacity(lines.len());
    for line in lines {
        if !has_newline(&line) {
            result.push(line);
            continue;
        }
        let mut current = Line::default().style(line.style);
        for span in line.spans {
            for (index, part) in span.content.split('\n').enumerate() {
                if index > 0 {
                    result.push(current);
                    current = Line::default().style(line.style);
                }
                current
                    .spans
                    .push(Span::styled(part.to_string(), span.style));
            }
        }
        result.push(current);
    }
    Text::from(result)
}

#[cfg(test)]
mod layout_tests;

impl Renderer {
    pub fn draw(&self, frame: &mut Frame<'_>, app: &TuiApp) {
        let language = app.language();
        let area = frame.area().inner(Margin::new(1, 0));
        let input_layout = app.input_layout(transcript::editor_width(frame.area().width));
        let input_height = input_layout.rows.len().clamp(1, 4) as u16 + 2;
        let decision = decision_lines(language, app.projection());
        let working = working_indicator(
            app,
            (self.animation_started.elapsed().as_millis() / 150) as usize,
        );
        let decision_height = if decision.is_empty() {
            0
        } else {
            (decision.len() as u16 + 2).min(if area.height < 20 { 4 } else { 6 })
        };
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(if area.height < 9 { 1 } else { 2 }),
                Constraint::Min(1),
                Constraint::Length(decision_height),
                Constraint::Length(1),
                Constraint::Length(input_height),
                Constraint::Length(1),
            ])
            .split(area);
        let detail = app.resource_preview().is_some() || app.detail_preview().is_some();
        let opening = app.welcome_draft()
            && app.startup_message.is_none()
            && !detail
            && !app.context_open()
            && !app.tasks_open();
        if opening {
            app.set_viewport_height(rows[1].height);
            app.transcript_offset(0);
            welcome::draw(self, frame, rows[0].union(rows[1]), app);
        } else {
            self.draw_header(frame, rows[0], app);
        }
        let mut transcript_visible = false;
        if let Some(message) = app.startup_message.as_deref() {
            frame.render_widget(Paragraph::new(message).wrap(Wrap { trim: false }), rows[1]);
        } else if app.context_open() {
            self.draw_context(frame, rows[1], app);
        } else if detail {
            self.draw_resource(frame, rows[1], app);
        } else if app.tasks_open() {
            self.draw_todo(frame, rows[1], app);
        } else if !opening {
            self.draw_projection(frame, rows[1], app);
            transcript_visible = rows[1].width > 1 && rows[1].height > 0;
        }
        if !decision.is_empty() {
            frame.render_widget(
                Paragraph::new(multiline_text(decision))
                    .block(
                        Block::default()
                            .borders(Borders::LEFT)
                            .border_style(Style::default().fg(Color::Yellow)),
                    )
                    .wrap(Wrap { trim: false }),
                rows[2],
            );
        }
        let run = app.projection().and_then(|p| p.run.as_ref());
        let dock = working.or_else(|| {
            if app.connection_error().is_some() {
                return None;
            }
            run.map(|r| {
                if r.status == "completed" {
                    format!("✓ {}", language.text("tui.turnComplete"))
                } else {
                    run_label(language, app.projection())
                }
            })
        });
        let mut controls = rows[3];
        if let Some(label) = dock {
            let used = Span::raw(label.as_str())
                .width()
                .saturating_add(2)
                .min(usize::from(controls.width)) as u16;
            controls.x += used;
            controls.width -= used;
            frame.render_widget(
                Paragraph::new(clipped(&label, rows[3].width)).style(Style::default().fg(
                    match run.map(|r| r.status.as_str()) {
                        Some("failed" | "releaseFailed") => Color::Red,
                        Some("waiting" | "indeterminate") => Color::Yellow,
                        Some("completed") => Color::Green,
                        _ => Color::Reset,
                    },
                )),
                rows[3],
            );
        }
        self.draw_input(frame, rows[4], app, input_layout, opening);
        if app.initialized() && app.command_picker_open() {
            self.draw_command_picker(frame, rows[1], app);
        }
        if app.plugin_picker_open() {
            self.draw_plugin_picker(frame, rows[1], app);
        }
        if app.model_picker_open() {
            self.draw_model_picker(frame, rows[1], app);
        }
        if app.agent_picker_open() {
            self.draw_agent_picker(frame, rows[1], app);
        }
        if app.session_picker_open() {
            self.draw_session_picker(frame, rows[1], app);
        }
        if let Some(index) = app.appearance.picker {
            pet_picker::draw(frame, rows[1], app, index);
        }
        if app.approval_menu.open() {
            // Decisions take the reading area and decision dock; leave the live draft visible.
            let area = rows[1].union(rows[2]);
            frame.render_widget(Clear, area);
            let lines = app.approval_menu.rows(
                language,
                usize::from(area.height.saturating_sub(2)),
                area.width.saturating_sub(2),
            );
            frame.render_widget(
                Paragraph::new(lines.join("\n")).block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(language.text("terminal.decisions")),
                ),
                area,
            );
        }
        self.turn_navigation.set(Default::default());
        if transcript_visible
            && app.initialized()
            && !app.command_picker_open()
            && !app.plugin_picker_open()
            && !app.model_picker_open()
            && !app.agent_picker_open()
            && !app.session_picker_open()
            && app.appearance.picker.is_none()
            && !app.approval_menu.open()
            && app.search_query().is_none()
        {
            self.draw_navigation(frame, rows[1], controls, app);
        }
        if self.turn_navigation.get().count == 0 {
            app.turn_selection.set(None);
        }
        self.draw_footer(frame, rows[5], app, opening);
    }

    fn draw_header(&self, frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
        let language = app.language();
        let projection = app.projection();
        let model = projection
            .and_then(|p| {
                p.run
                    .as_ref()
                    .map(|run| run.profile_id.as_str())
                    .or_else(|| {
                        p.model_settings
                            .as_ref()
                            .map(|settings| settings.profile_id.as_str())
                    })
            })
            .unwrap_or("");
        let effort = projection.and_then(|p| {
            p.run
                .as_ref()
                .and_then(|run| run.reasoning_effort.as_deref())
                .or_else(|| {
                    p.model_settings
                        .as_ref()
                        .and_then(|settings| settings.reasoning_effort_override.as_deref())
                })
        });
        let model = format!(
            "{model}{}",
            effort
                .map(|value| format!(" · {}", reasoning_effort_label(language, value)))
                .unwrap_or_default()
        );
        let compact = area.height < 2 || area.width < 16;
        let [top, bottom] = if compact { ["AC", ""] } else { AC_MARK };
        let brand = Style::default()
            .fg(app.appearance.palette.color([219, 180, 156]))
            .add_modifier(Modifier::BOLD);
        let side = Line::from(top).width() as u16 + 2;
        frame.render_widget(
            Paragraph::new(vec![Line::from(top), Line::from(bottom)]).style(brand),
            area,
        );
        let meta = Rect::new(
            area.x + side.min(area.width),
            area.y,
            area.width.saturating_sub(side),
            area.height,
        );
        let minimal =
            projection.map_or(app.start_minimal, |p| p.mode.as_deref() == Some("minimal"));
        let mut left = if projection.is_none() && app.initialized() {
            language.text("tui.ready").to_owned()
        } else if projection.and_then(|p| p.run.as_ref()).is_none() {
            run_label(language, projection)
        } else {
            String::new()
        };
        if minimal {
            if !left.is_empty() {
                left.push_str(" · ");
            }
            left.push_str("minimal");
        }
        let left = clipped(&left, meta.width);
        let lw = Line::from(left.as_str()).width();
        let right = clipped(
            &model,
            meta.width.saturating_sub(lw as u16 + u16::from(lw > 0)),
        );
        let gap = usize::from(meta.width).saturating_sub(lw + Line::from(right.as_str()).width());
        let workspace = projection
            .map(|p| {
                p.session_directory_indexes
                    .iter()
                    .map(|binding| binding.display_name.as_str())
                    .collect::<Vec<_>>()
                    .join(" · ")
            })
            .unwrap_or_default();
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(format!("{left}{}{right}", " ".repeat(gap))),
                Line::from(clipped(&workspace, meta.width)),
            ])
            .style(Style::default().fg(Color::DarkGray)),
            meta,
        );
    }

    fn draw_footer(&self, frame: &mut Frame<'_>, area: Rect, app: &TuiApp, opening: bool) {
        let language = app.language();
        let mut metrics = Vec::new();
        if let Some(projection) = app.projection() {
            if let Some(usage) = projection.context_usage.as_ref() {
                metrics.push(language.format("tui.contextMetric", &[percent_label(usage)]));
            }
            metrics.push(language.format(
                "tui.tokenMetrics",
                &[
                    format!("{}", format_number(projection.token_usage.input_tokens)),
                    format!("{}", format_number(projection.token_usage.output_tokens)),
                ],
            ));
            if projection.token_usage.cache_available {
                metrics.push(language.format(
                    "tui.cacheHit",
                    &[format!("{}", cache_hit_label(projection))],
                ));
            }
        }
        let agents = app.agent_status();
        if !agents.is_empty() {
            metrics.insert(0, agents);
        }
        let hint = if area.width >= 84 && !opening {
            language.text("tui.footerHint").trim()
        } else {
            "/help"
        };
        // Keep the current status (including errors) visible before optional metrics.
        metrics.insert(0, app.status().to_string());
        let mut footer = metrics
            .iter()
            .filter(|part| !part.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" · ");
        append_shortcuts(&mut footer, hint, area.width);
        frame.render_widget(
            Paragraph::new(clipped(&footer, area.width))
                .style(Style::default().fg(Color::DarkGray)),
            area,
        );
    }

    fn draw_todo(&self, frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
        let language = app.language();
        let mut lines = Vec::new();
        if let Some(todo) = app
            .projection()
            .and_then(|projection| projection.todo_list.as_ref())
        {
            if todo.items.is_empty() {
                lines.push(Line::from(Span::styled(
                    language.text("tui.noTasks"),
                    Style::default().fg(Color::DarkGray),
                )));
            } else {
                let ended = app.projection().is_some_and(todo_run_ended);
                for item in &todo.items {
                    let (marker, color) = match item.status.as_str() {
                        "completed" => ("✓", Color::Green),
                        "inProgress" if ended => ("○", Color::DarkGray),
                        "inProgress" => ("●", Color::Reset),
                        "blocked" => ("!", Color::Yellow),
                        _ => ("○", Color::DarkGray),
                    };
                    lines.push(Line::from(vec![
                        Span::styled(format!("{marker} "), Style::default().fg(color)),
                        Span::raw(item.text.clone()),
                        Span::styled(
                            format!(
                                " · {}",
                                language.text(match item.status.as_str() {
                                    "completed" => "achbitGui.tasks.status.completed",
                                    "inProgress" if ended => "achbitGui.tasks.lastInProgress",
                                    "inProgress" => "achbitGui.tasks.status.inProgress",
                                    "blocked" => "achbitGui.tasks.status.blocked",
                                    _ => "achbitGui.tasks.status.pending",
                                })
                            ),
                            Style::default().fg(Color::DarkGray),
                        ),
                    ]));
                }
            }
        } else {
            lines.push(Line::from(Span::styled(
                language.text("tui.noConversationTasks"),
                Style::default().fg(Color::DarkGray),
            )));
        }
        if let Some(projection) = app.projection() {
            if let Some(note) = todo_note(language, projection) {
                lines.push(Line::from(note));
            }
        }
        self.draw_detail(
            frame,
            area,
            app,
            Text::from(lines),
            language.text("tui.tasksTitle").into(),
        );
    }

    // All document views measure the same wrapped body that they render. Borders
    // and padding are outside the viewport, and resizing clamps its local offset.
    fn draw_detail(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        app: &TuiApp,
        text: Text<'_>,
        title: String,
    ) {
        let block = Block::default()
            .borders(Borders::TOP)
            .padding(Padding::new(1, 1, 0, 0))
            .border_style(Style::default().fg(Color::DarkGray))
            .title_style(Style::default())
            .title(title);
        let body = block.inner(area);
        let document = Document::new(text, body.width);
        let maximum = document.maximum(body.height);
        let offset = app.detail_offset(maximum, body.height);
        frame.render_widget(block, area);
        document.draw(frame, body, offset);
        if maximum > 0 && body.height > 0 && area.width > 0 {
            draw_scrollbar(
                frame,
                Rect::new(area.right() - 1, body.y, 1, body.height),
                maximum,
                offset,
            );
        }
    }

    fn draw_resource(&self, frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
        let language = app.language();
        if let Some(detail) = app.detail_preview() {
            self.draw_detail(
                frame,
                area,
                app,
                Text::raw(detail),
                language.text("tui.detailsTitle").into(),
            );
        } else if let Some(resource) = app.resource_preview() {
            let mut content = resource.content.clone();
            if resource.truncated {
                content.push_str(language.text("tui.partialResource"));
            }
            self.draw_detail(
                frame,
                area,
                app,
                Text::raw(content),
                language.format("tui.readOnlyTitle", &[resource.logical_path.clone()]),
            );
        }
    }

    fn draw_context(&self, frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
        let width = usize::from(area.width.saturating_sub(2)).max(1);
        self.draw_detail(
            frame,
            area,
            app,
            Text::from(context_lines(app.language(), app.projection(), width)),
            app.language().text("tui.contextTitle").into(),
        );
    }

    fn draw_projection(&self, frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
        // Leave the reading position intact when no text cell can be drawn.
        if area.width <= 1 || area.height == 0 {
            return;
        }
        let body = Rect {
            width: area.width.saturating_sub(1),
            ..area
        };
        let key = TranscriptKey {
            language: app.language(),
            session: app
                .projection()
                .map(|projection| (projection.session_id.clone(), projection.revision)),
            // Drafts and tool output are live overlays; they need not advance journal revision.
            draft: app
                .projection()
                .and_then(|projection| projection.assistant_draft.clone()),
            live_output: app
                .projection()
                .into_iter()
                .flat_map(|projection| &projection.activities)
                .filter_map(|activity| {
                    activity
                        .live_output
                        .clone()
                        .map(|output| (activity.activity_id.clone(), output))
                })
                .collect(),
            reasoning: app.reasoning_enabled(),
            width: body.width,
        };
        let mut cache = self.transcript.borrow_mut();
        if cache.as_ref().is_none_or(|cache| cache.key != key) {
            let mut document = self.transcript(body, app);
            if let Some(previous) = cache.as_ref().filter(|previous| {
                previous.key.width != key.width
                    && previous.key.session.as_ref().map(|s| &s.0)
                        == key.session.as_ref().map(|s| &s.0)
            }) {
                app.reflow_transcript(|row| document.reflow_from(&previous.document, row));
            }
            *cache = Some(TranscriptCache { key, document });
        }
        let document = &cache.as_ref().unwrap().document;
        let maximum = document.maximum(body.height);
        app.set_viewport_height(body.height);
        let offset = app.transcript_offset(maximum);
        document.draw(frame, body, offset, app.language(), app.appearance);
        if maximum > 0 {
            draw_scrollbar(frame, area, maximum, offset);
        }
    }

    fn transcript(&self, area: Rect, app: &TuiApp) -> Transcript {
        let language = app.language();
        let mut doc = Transcript::new(area.width);
        let mut lines = Vec::new();
        if let Some(projection) = app.projection() {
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
                        let role = match message.role.as_str() {
                            "assistant" => Role::Assistant,
                            "user" => Role::User,
                            other => {
                                lines.push(Line::from(Span::styled(
                                    kind_label(language, other).to_owned(),
                                    Color::DarkGray,
                                )));
                                Role::Body
                            }
                        };
                        if message.role == "assistant" {
                            doc.markdown(
                                &mut lines,
                                language,
                                message.display_text(),
                                Style::default(),
                            );
                        } else {
                            lines.extend(Text::raw(message.display_text().to_owned()).lines);
                        }
                        doc.markdown(
                            &mut lines,
                            language,
                            &source_references(language, message.source_references.as_ref()),
                            Style::default().fg(Color::DarkGray),
                        );
                        if !message.filesystem_references.is_empty() {
                            lines.push(Line::from(Span::styled(
                                language.format(
                                    "tui.filesystemReferencesInline",
                                    &[format!(
                                        "{}",
                                        message
                                            .filesystem_references
                                            .iter()
                                            .map(|reference| reference.display_name.as_str())
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    )],
                                ),
                                Style::default().fg(Color::DarkGray),
                            )));
                        }
                        doc.push(role, multiline_text(std::mem::take(&mut lines)));
                    }
                    TimelineItem::Narrative {
                        value: narrative, ..
                    } => {
                        doc.markdown(
                            &mut lines,
                            language,
                            narrative.display_text(),
                            Style::default(),
                        );
                        doc.markdown(
                            &mut lines,
                            language,
                            &source_references(language, narrative.source_references.as_ref()),
                            Style::default().fg(Color::DarkGray),
                        );
                        doc.push(Role::Assistant, multiline_text(std::mem::take(&mut lines)));
                    }
                    TimelineItem::Plan { value: plan, .. } => {
                        push_timeline_plan_lines(language, &mut lines, plan);
                    }
                    TimelineItem::ToolGroup { activities, .. } => {
                        for activity in activities {
                            let role = push_activity_summary(language, &mut lines, activity);
                            doc.push(role, multiline_text(std::mem::take(&mut lines)));
                        }
                    }
                }
                if let Some(run) = last_run {
                    lines.extend(
                        round_change_lines(language, projection, &run)
                            .into_iter()
                            .map(Line::from),
                    );
                }
                doc.push(Role::Body, multiline_text(std::mem::take(&mut lines)));
                doc.blank();
            }
            for input in &projection.queued_inputs {
                lines.extend(
                    queued_input_lines(language, input)
                        .into_iter()
                        .flat_map(|line| Text::raw(line).lines),
                );
            }
            if app.reasoning_enabled() {
                if let Some(draft) = projection.assistant_draft.as_ref() {
                    lines.push(Line::from(
                        language.format("tui.reasoningDetails", &[format!("{}", draft.turn_id)]),
                    ));
                }
            }
            if let Some(draft) = projection.assistant_draft.as_ref() {
                if let Some(preview) = draft.plan_preview.as_ref() {
                    lines.push(Line::from(language.format(
                        "tui.generatingPlanInline",
                        &[format!("{}", preview.title)],
                    )));
                    lines.extend(Text::raw(preview.summary.clone()).lines);
                    for (index, title) in preview.steps.iter().enumerate() {
                        lines.push(Line::from(format!("{}. {title}", index + 1)));
                    }
                    lines.push(Line::from(language.text("tui.confirmWhenGeneratedInline")));
                }
                doc.push(Role::Body, multiline_text(std::mem::take(&mut lines)));
                for block in &draft.blocks {
                    if let Some((_, content)) = block.text() {
                        doc.markdown(&mut lines, language, content, Style::default());
                        lines.push(Line::from(Span::styled(
                            "▋",
                            Style::default().fg(Color::Cyan),
                        )));
                        doc.push(Role::Assistant, multiline_text(std::mem::take(&mut lines)));
                        doc.blank();
                    }
                }
            }
        }
        if let Some(error) = app.projection().and_then(|p| p.terminal_error.as_ref()) {
            lines.push(Line::from(Span::styled(
                language.error_summary(&error.code, &error.message),
                Style::default().fg(Color::Red),
            )));
            lines.push(Line::from(Span::styled(
                language.text("tui.failureDetailsHint"),
                Style::default().fg(Color::DarkGray),
            )));
        }
        doc.push(Role::Body, multiline_text(lines));
        doc
    }

    fn draw_input(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        app: &TuiApp,
        layout: crate::terminal_editor::Layout,
        opening: bool,
    ) {
        let language = app.language();
        let selected_plugins = app.selected_plugin_labels();
        let mut title = app
            .search_query()
            .map(|q| format!("Ctrl+R: {q}"))
            .unwrap_or_else(|| language.text("tui.inputTitle").to_string());
        if let Some(profile) = app.next_message_profile() {
            title.push_str(&language.format("tui.nextProfile", &[format!("{}", profile)]));
        }
        if selected_plugins.is_empty() {
            if opening {
                let shortcuts = language.text("tui.welcome.shortcuts");
                // Optional hints disappear as a group; never show half a shortcut in a narrow draft.
                if Line::raw(title.as_str()).width() + Line::raw(shortcuts).width() + 4
                    <= usize::from(area.width.saturating_sub(2))
                {
                    title.push_str(" · ");
                    title.push_str(shortcuts);
                }
                title.push(' ');
            } else {
                append_shortcuts(
                    &mut title,
                    language.text("tui.inputPluginHint"),
                    area.width.saturating_sub(3),
                );
                title.push(' ');
            }
        } else {
            title.push_str(&language.format(
                "tui.inputSelectedPlugins",
                &[format!("{}", selected_plugins.join(", "))],
            ));
        }
        let title = if app.initialized() {
            clipped(&title, area.width.saturating_sub(2))
        } else {
            clipped(
                language.text("tui.startupDraft"),
                area.width.saturating_sub(2),
            )
        };
        let block = Block::default()
            .borders(Borders::TOP)
            // Preserve the editor's wrap width and cursor geometry without an enclosing box.
            .padding(Padding::new(
                transcript::gutter(area.width.saturating_sub(1)),
                1,
                0,
                1,
            ))
            .title(title)
            .title_style(Style::default().fg(Color::DarkGray))
            .border_style(Style::default().fg(Color::DarkGray));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        frame.render_widget(
            Paragraph::new("›").style(Style::default().fg(Color::Cyan)),
            Rect::new(inner.x.saturating_sub(2).max(area.x), inner.y, 1, 1),
        );
        let (row, column) = layout.cursor;
        let start = (row + 1).saturating_sub(usize::from(inner.height));
        frame.render_widget(
            Paragraph::new(
                layout
                    .rows
                    .into_iter()
                    .skip(start)
                    .map(Line::from)
                    .collect::<Vec<_>>(),
            ),
            inner,
        );
        if !app.approval_menu.open()
            && app.appearance.picker.is_none()
            && app.turn_selection.get().is_none()
        {
            frame.set_cursor_position((
                inner.x + (column as u16).min(inner.width - 1),
                inner.y + (row - start) as u16,
            ));
        }
    }
}

fn draw_scrollbar(frame: &mut Frame<'_>, area: Rect, maximum: usize, offset: usize) {
    frame.render_stateful_widget(
        Scrollbar::default()
            .begin_symbol(None)
            .end_symbol(None)
            .track_symbol(Some("│"))
            .thumb_symbol("┃")
            .track_style(Style::default().fg(Color::DarkGray))
            .thumb_style(Style::default().fg(Color::Gray)),
        area,
        &mut ScrollbarState::new(maximum + 1).position(offset),
    );
}

const CONTEXT_PARTITIONS: [(&str, &str); 7] = [
    ("instructions", "tui.partition.instructions"),
    ("sessionControls", "tui.partition.sessionControls"),
    ("tools", "tui.partition.tools"),
    ("workspaceBindings", "tui.partition.workspaceBindings"),
    ("contextProviders", "tui.partition.contextProviders"),
    ("journalMessages", "tui.partition.journalMessages"),
    ("filesystemReferences", "tui.partition.filesystemReferences"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ContextPartitionMetric {
    item_count: u64,
    estimated_input_tokens: Option<u64>,
}

enum TimelineItem<'a> {
    Message {
        value: &'a ProjectionMessage,
    },
    Narrative {
        value: &'a NarrativeProjection,
    },
    Plan {
        value: &'a PlanProjection,
    },
    ToolGroup {
        activities: Vec<&'a ActivityProjection>,
    },
}

impl TimelineItem<'_> {
    fn run_id(&self) -> Option<&str> {
        match self {
            Self::Message { value } => value.run_id.as_deref(),
            Self::Narrative { value } => Some(&value.run_id),
            Self::Plan { value } => Some(&value.run_id),
            Self::ToolGroup { activities } => {
                activities.first().map(|activity| activity.run_id.as_str())
            }
        }
    }
}

#[cfg(test)]
mod approval_presentation_tests;
