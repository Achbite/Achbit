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
mod composer;
mod context;
mod decisions;
mod pet_picker;
mod pickers;
mod timeline;
mod tool_content;
mod tools;
mod turn_navigation;
pub(crate) use tools::{ToolFolds, ToolTarget};
mod welcome;
use crate::app::TuiApp;
use crate::document::Document;
use crate::i18n::Language;
use crate::transcript::{self, Role, Transcript};
#[path = "../../shared/terminal_brand.rs"]
mod terminal_brand;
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
    widgets::{Block, Borders, Clear, Padding, Paragraph, Scrollbar, ScrollbarState, Wrap},
};
use std::{
    cell::RefCell,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use terminal_brand::{Stroke, AC_MARK};

// Some terminal themes map ANSI bright black to a near-background divider color.
fn secondary_text(app: &TuiApp) -> Style {
    Style::default().fg(app.appearance.palette.secondary())
}

// Use the same completion cue in the scrolling dock and short-session footer.
fn completion_line(app: &TuiApp, label: &str) -> Line<'static> {
    let Some(text) = label.strip_prefix('✓') else {
        return Line::styled(label.to_owned(), secondary_text(app));
    };
    Line::from(vec![
        Span::styled("✓", Color::Green),
        Span::styled(text.to_owned(), secondary_text(app)),
    ])
}

fn brand_rows(style: Style) -> [Line<'static>; 2] {
    let Some(ink) = style.fg.filter(|c| *c != Color::Reset) else {
        return AC_MARK.map(|row| Line::styled(row, style));
    };
    AC_MARK.map(|row| {
        terminal_brand::mark_cells(row)
            .map(|(cell, stroke)| {
                let paint = match stroke {
                    Stroke::Normal => style,
                    Stroke::Solid => style.bg(ink),
                    Stroke::Inverse => style.add_modifier(Modifier::REVERSED),
                };
                Span::styled(cell, paint)
            })
            .collect()
    })
}

#[cfg(test)]
pub(crate) fn expected_mark(app: &TuiApp) -> [&'static str; 2] {
    match app.appearance.palette {
        crate::mascot::Palette::Mono => ["▄▀▀▄ ▄▀▀▀", "█▀▀█ ▀▄▄▄"],
        _ => ["▄\u{332}▀▀▄\u{332} ▄\u{332}▀▀▀", "█▀▀█ ▄\u{332}▄▄▄"],
    }
}

#[test]
fn brand_rows_connect_only_the_three_vertical_strokes() {
    let mono = brand_rows(Style::default().fg(Color::Reset));
    assert_eq!(mono.map(|line| line.to_string()), AC_MARK);
    for ink in [Color::Rgb(219, 180, 156), Color::Indexed(180)] {
        for (y, row) in brand_rows(Style::default().fg(ink)).iter().enumerate() {
            let mut visible = String::new();
            assert_eq!(row.width(), 9);
            for (x, span) in row.spans.iter().enumerate() {
                assert_eq!(span.style.fg, Some(ink));
                assert_eq!(span.style.bg, (y == 1 && matches!(x, 0 | 3)).then_some(ink));
                let inverse = span.style.add_modifier.contains(Modifier::REVERSED);
                assert_eq!(inverse, (x, y) == (5, 1));
                let joined = (y == 0 && matches!(x, 0 | 3 | 5)) || inverse;
                let cell = span.content.strip_suffix('\u{332}');
                assert_eq!(cell.is_some(), joined);
                if joined {
                    assert_eq!(cell, Some("▄"));
                }
                if inverse {
                    visible.push('▀');
                } else {
                    visible.push_str(cell.unwrap_or(&span.content));
                }
            }
            assert_eq!(visible, AC_MARK[y]);
        }
    }
}

#[derive(Clone)]
pub struct Renderer {
    animation_started: Instant,
    transcript: RefCell<Option<TranscriptCache>>,
    tools: RefCell<tools::ToolView>,
    pub(crate) turn_navigation: std::cell::Cell<turn_navigation::TurnNavigation>,
}

#[derive(Clone, PartialEq)]
struct TranscriptKey {
    palette: crate::mascot::Palette,
    language: Language,
    session: Option<(String, u64)>,
    draft: Option<AssistantDraftProjection>,
    live_output: Vec<(String, achbit_kernel_client::ToolOutputProjection)>,
    reasoning: bool,
    folds: u64,
    width: u16,
}

#[derive(Clone)]
struct TranscriptCache {
    key: TranscriptKey,
    document: Transcript,
    layout: tools::ToolLayout,
}

impl Default for Renderer {
    fn default() -> Self {
        Self {
            animation_started: Instant::now(),
            transcript: RefCell::new(None),
            tools: Default::default(),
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
        let detail = app.resource_preview().is_some() || app.detail_preview().is_some();
        let decision = if app.approval_menu.open() || (detail && area.height < 12) {
            // Leave the full /decision or /tool text scrollable in a short terminal.
            Vec::new()
        } else {
            decision_lines(language, app.projection(), area.width.saturating_sub(1))
        };
        let working = working_indicator(
            app,
            (self.animation_started.elapsed().as_millis() / 150) as usize,
        );
        let decision_height = if app.approval_menu.open() {
            // The approval menu spans this dock and the reading row. Reserve
            // space for its selected action even over an existing detail view.
            4
        } else if decision.is_empty() {
            0
        } else {
            (decision.len() as u16 + 2).min(if area.height < 20 { 4 } else { 6 })
        };
        let header_height = if area.height < 9 { 1 } else { 2 };
        let picker = (app.initialized() && app.command_picker_open())
            || app.plugin_picker_open()
            || app.model_picker_open()
            || app.agent_picker_open()
            || app.session_picker_open()
            || app.appearance.picker.is_some()
            || app.approval_menu.open();
        let run = app.projection().and_then(|p| p.run.as_ref());
        // A picker with no active run needs no status row. Give the draft the
        // extra line at 32×10, while leaving at least one visible choice.
        let dock_height = u16::from(
            area.height >= 11
                || (decision_height == 0
                    && !(picker && run.is_none_or(|r| r.status == "completed"))),
        );
        // Keep one reading row, the footer and a live editable line. A long draft
        // scrolls inside the remaining rows before it can displace the actions.
        let available = area.height.saturating_sub(header_height + dock_height + 2);
        let decision_height = decision_height.min(available.saturating_sub(2));
        let input_height = input_height.min(available.saturating_sub(decision_height).max(2));
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(header_height),
                Constraint::Min(1),
                Constraint::Length(decision_height),
                Constraint::Length(dock_height),
                Constraint::Length(input_height),
                Constraint::Length(1),
            ])
            .split(area);
        let opening = app.welcome_draft()
            && app.startup_message.is_none()
            && !detail
            && !app.context_open()
            && !app.tasks_open();
        if opening {
            app.set_viewport_height(rows[1].height);
            app.transcript_offset(0);
        }
        // A picker owns the reading area. Keep the complete AC mark in the header.
        if opening && !picker {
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
        let navigation =
            transcript_visible && app.initialized() && !picker && app.search_query().is_none();
        let completed = run.is_some_and(|r| r.status == "completed");
        // With scrollback, keep completion beside the turn controls. In a short
        // conversation the footer can carry completion and usage in one row.
        let completion_in_footer = completed
            && navigation
            && !self
                .transcript
                .borrow()
                .as_ref()
                .is_some_and(|c| c.document.maximum(rows[1].height) > 0)
            && composer::ordinary_status(app);
        let dock = working.or_else(|| {
            if app.connection_error().is_some() || completion_in_footer || (completed && picker) {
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
        let (unread, tools_expanded) = self.tool_controls(frame, app, rows[1], navigation);
        let mut controls = rows[3];
        let reserve = if navigation
            && self.transcript.borrow().as_ref().is_some_and(|c| {
                let max = c.document.maximum(rows[1].height);
                app.transcript_offset(max) < max
            }) {
            6
        } else {
            0
        };
        if let Some(label) = dock {
            let used = Span::raw(label.as_str())
                .width()
                .saturating_add(2)
                .min(usize::from(controls.width.saturating_sub(reserve)))
                as u16;
            controls.x += used;
            controls.width -= used;
            let label = clipped(&label, used.saturating_sub(1));
            let line = match run.map(|r| r.status.as_str()) {
                Some("completed") => completion_line(app, &label),
                Some("failed" | "releaseFailed") => {
                    Line::styled(label, app.appearance.palette.diagnostic())
                }
                Some("waiting" | "indeterminate") => Line::styled(label, Color::Yellow),
                _ => Line::from(label),
            };
            frame.render_widget(Paragraph::new(line), rows[3]);
        }
        if app.approval_menu.open() {
            // Decisions take the reading area and decision dock; leave the live draft visible.
            let area = rows[1].union(rows[2]);
            frame.render_widget(Clear, area);
            let block = if area.height >= 7 {
                Block::default().borders(Borders::ALL)
            } else {
                Block::default()
            };
            let body = block.inner(area);
            let lines = app
                .approval_menu
                .rows(language, usize::from(body.height), body.width);
            frame.render_widget(Paragraph::new(lines.join("\n")).block(block), area);
        } else if let Some(index) = app.appearance.picker {
            pet_picker::draw(frame, rows[1], app, index);
        } else if app.session_picker_open() {
            self.draw_session_picker(frame, rows[1], app);
        } else if app.agent_picker_open() {
            self.draw_agent_picker(frame, rows[1], app);
        } else if app.model_picker_open() {
            self.draw_model_picker(frame, rows[1], app);
        } else if app.plugin_picker_open() {
            self.draw_plugin_picker(frame, rows[1], app);
        } else if app.initialized() && app.command_picker_open() {
            self.draw_command_picker(frame, rows[1], app);
        }
        self.turn_navigation.set(Default::default());
        if navigation {
            self.draw_navigation(frame, rows[1], controls, app, unread, tools_expanded);
        }
        if self.turn_navigation.get().count == 0 {
            app.turn_selection.set(None);
        }
        composer::draw_input(frame, rows[4], app, input_layout);
        composer::draw_footer(frame, rows[5], app, completion_in_footer);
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
        let brand = Style::default()
            .fg(app.appearance.palette.color([219, 180, 156]))
            .add_modifier(Modifier::BOLD);
        let [top, bottom] = if compact {
            [Line::styled("AC", brand), Line::default()]
        } else {
            brand_rows(brand)
        };
        let side = top.width() as u16 + 2;
        frame.render_widget(Paragraph::new(vec![top, bottom]), area);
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
        // In a short window this header also stands in for the welcome card.
        if app.welcome_draft() && !compact {
            let title = format!("Achbit  {left}");
            if Line::from(title.as_str()).width() + Line::from(model.as_str()).width() + 1
                <= usize::from(meta.width)
            {
                left = title;
            }
        }
        let left = clipped(&left, meta.width);
        let lw = Line::from(left.as_str()).width();
        let right = clipped(
            &model,
            meta.width.saturating_sub(lw as u16 + u16::from(lw > 0)),
        );
        let gap = usize::from(meta.width).saturating_sub(lw + Line::from(right.as_str()).width());
        let workspace = app.welcome_directory().unwrap_or_default();
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(format!("{left}{}{right}", " ".repeat(gap))),
                Line::from(clipped(&workspace, meta.width)),
            ])
            .style(secondary_text(app)),
            meta,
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
        let block = if area.height > 1 {
            Block::default()
                .borders(Borders::TOP)
                .padding(Padding::new(1, 1, 0, 0))
                .border_style(Style::default().fg(Color::DarkGray))
                .title_style(Style::default())
                .title(title)
        } else {
            Block::default()
        };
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
            palette: app.appearance.palette,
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
            folds: app.tool_folds.revision,
            width: body.width,
        };
        let mut cache = self.transcript.borrow_mut();
        if cache.as_ref().is_none_or(|cache| cache.key != key) {
            let mut layout = tools::ToolLayout::default();
            let mut document = self.transcript(body, app, &mut layout);
            if let Some(previous) = cache.as_ref().filter(|previous| {
                previous.key.width != key.width
                    && previous.key.session.as_ref().map(|s| &s.0)
                        == key.session.as_ref().map(|s| &s.0)
            }) {
                app.reflow_transcript(|row| document.reflow_from(&previous.document, row));
            }
            if let Some(previous) = cache.as_ref().filter(|previous| {
                previous.key.folds != key.folds
                    && previous.key.width == key.width
                    && previous.key.session.as_ref().map(|s| &s.0)
                        == key.session.as_ref().map(|s| &s.0)
            }) {
                app.reflow_transcript(|row| layout.remap(&previous.layout, row));
                app.finish_fold(document.maximum(body.height));
            }
            *cache = Some(TranscriptCache {
                key,
                document,
                layout,
            });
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

    fn transcript(&self, area: Rect, app: &TuiApp, layout: &mut tools::ToolLayout) -> Transcript {
        let language = app.language();
        let palette = app.appearance.palette;
        let body = crate::markdown::MarkdownStyle {
            base: Style::default(),
            palette,
        };
        let note = crate::markdown::MarkdownStyle {
            base: secondary_text(app),
            palette,
        };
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
                                    palette.secondary(),
                                )));
                                Role::Body
                            }
                        };
                        if message.role == "assistant" {
                            doc.markdown(&mut lines, language, message.display_text(), body);
                        } else {
                            lines.extend(Text::raw(message.display_text().to_owned()).lines);
                        }
                        doc.markdown(
                            &mut lines,
                            language,
                            &source_references(language, message.source_references.as_ref()),
                            note,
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
                                secondary_text(app),
                            )));
                        }
                        doc.push(role, multiline_text(std::mem::take(&mut lines)));
                    }
                    TimelineItem::Narrative {
                        value: narrative, ..
                    } => {
                        doc.markdown(&mut lines, language, narrative.display_text(), body);
                        doc.markdown(
                            &mut lines,
                            language,
                            &source_references(language, narrative.source_references.as_ref()),
                            note,
                        );
                        doc.push(Role::Assistant, multiline_text(std::mem::take(&mut lines)));
                    }
                    TimelineItem::Plan { value: plan, .. } => {
                        push_timeline_plan_lines(language, &mut lines, plan);
                    }
                    TimelineItem::ToolGroup { activities, .. } => {
                        layout.group(
                            &mut doc,
                            app,
                            &activities,
                            transcript::text_width(area.width),
                        );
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
                        doc.markdown(&mut lines, language, content, body);
                        lines.push(Line::from(Span::styled(
                            "▋",
                            Style::default().fg(palette.accent()),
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
                Style::default().fg(palette.diagnostic()),
            )));
            lines.push(Line::from(Span::styled(
                language.text("tui.failureDetailsHint"),
                secondary_text(app),
            )));
        }
        doc.push(Role::Body, multiline_text(lines));
        doc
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
