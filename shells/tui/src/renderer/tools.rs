//! Folds affect only the transcript. No filesystem reads or new Host requests.
use super::*;
use std::{cell::Cell, collections::HashSet, ops::Range};

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum ToolTarget {
    Group(String),
    Call(String),
    More(String),
}

#[derive(Clone, Default)]
pub(crate) struct ToolFolds {
    all: bool,
    exceptions: HashSet<ToolTarget>,
    pub(super) revision: u64,
    seen: Cell<Option<u64>>,
}

impl ToolFolds {
    fn open(&self, id: &ToolTarget) -> bool {
        self.all != self.exceptions.contains(id)
    }
    pub(crate) fn toggle(&mut self, id: Option<ToolTarget>) {
        if let Some(id) = id {
            if !self.exceptions.remove(&id) {
                self.exceptions.insert(id);
            }
        } else {
            self.all = !self.all_expanded();
            self.exceptions.clear();
        }
        self.revision += 1;
    }
    fn all_expanded(&self) -> bool {
        self.all && self.exceptions.is_empty()
    }
    fn unread(&self, app: &TuiApp, detached: bool) -> usize {
        let Some(p) = app.projection() else {
            return 0;
        };
        if !detached || self.seen.get().is_none() {
            self.seen
                .set(Some(p.messages.last().map_or(0, |m| m.sequence)));
            return 0;
        }
        let seen = self.seen.get().unwrap();
        p.messages
            .iter()
            .rev()
            .take_while(|m| m.sequence > seen)
            .filter(|m| matches!(m.role.as_str(), "assistant" | "user"))
            .count()
    }
}

#[derive(Clone, Default)]
pub(super) struct ToolLayout {
    headers: Vec<(usize, ToolTarget)>,
    groups: Vec<Range<usize>>,
}
impl ToolLayout {
    // Keep the same text on screen when a global fold changes heights above it.
    pub(super) fn remap(&self, before: &Self, row: usize) -> usize {
        let n = before.groups.partition_point(|g| g.end <= row);
        if let Some(g) = before.groups.get(n).filter(|g| row >= g.start) {
            if let Some(after) = self.groups.get(n) {
                return (after.start + row - g.start).min(after.end.saturating_sub(1));
            }
        }
        if n > 0 && n <= self.groups.len() {
            return self.groups[n - 1].end + (row - before.groups[n - 1].end);
        }
        row
    }

    pub(super) fn group(
        &mut self,
        doc: &mut Transcript,
        app: &TuiApp,
        items: &[&ActivityProjection],
        width: u16,
    ) {
        let start = doc.maximum(0);
        let nest = items.len() > 1
            && items.iter().all(|a| {
                a.kind == "tool"
                    && a.status == "completed"
                    && a.interruption.is_none()
                    && a.input_rejection.is_none()
                    && a.not_executed.is_none()
                    && a.tool
                        .as_ref()
                        .is_some_and(|t| t.error.is_none() && t.projection_error.is_none())
            });
        let mut writer = ToolWriter {
            doc,
            app,
            width,
            headers: &mut self.headers,
        };
        let lang = app.language();
        let show = !nest || {
            let summary = tool_content::group_summary(lang, items);
            let mut spans = vec![Span::styled(
                summary.clone(),
                Style::default()
                    .fg(app.appearance.palette.accent())
                    .add_modifier(Modifier::BOLD),
            )];
            let paths = items
                .iter()
                .filter_map(|a| a.tool.as_ref())
                .filter(|t| t.operation == "fs.read")
                .flat_map(|t| &t.resources)
                .filter_map(|r| r.logical_path.as_deref())
                .filter_map(|path| path.rsplit(['/', '\\']).next());
            let mut names = paths;
            if let Some(name) = names
                .next()
                .filter(|n| !n.is_empty() && names.all(|x| x == *n))
            {
                let display = format!("  {name}").replace(char::is_control, " ");
                if Span::raw(&summary).width() + Span::raw(&display).width() <= usize::from(width) {
                    spans.push(Span::styled(display, app.appearance.palette.secondary()));
                }
            }
            writer.header(ToolTarget::Group(items[0].activity_id.clone()), 0, spans)
        };
        if show {
            for a in items {
                if a.kind == "tool"
                    && a.not_executed.is_none()
                    && (a.tool.is_some() || a.live_output.is_some())
                {
                    writer.call(a, if nest { 2 } else { 0 });
                } else {
                    let mut lines = Vec::new();
                    let role = push_activity_summary(lang, &mut lines, a);
                    writer.doc.push(role, multiline_text(lines));
                }
            }
        }
        self.groups.push(start..doc.maximum(0));
    }
}

struct ToolWriter<'a> {
    app: &'a TuiApp,
    doc: &'a mut Transcript,
    headers: &'a mut Vec<(usize, ToolTarget)>,
    width: u16,
}

impl ToolWriter<'_> {
    fn color(&self, rgb: [u8; 3]) -> Color {
        self.app.appearance.palette.color(rgb)
    }
    fn header(&mut self, id: ToolTarget, indent: usize, mut spans: Vec<Span<'static>>) -> bool {
        let opened = self.app.tool_folds.open(&id);
        self.headers.push((self.doc.maximum(0), id));
        let arrow = if opened { "▾" } else { "▸" };
        let accent = self.app.appearance.palette.accent();
        let role = if indent == 0 {
            Role::Tool(arrow, accent)
        } else {
            spans.insert(0, Span::styled(format!("{:indent$}{arrow} ", ""), accent));
            Role::Body
        };
        self.doc.push(role, Text::from(Line::from(spans)));
        opened
    }
    fn call(&mut self, a: &ActivityProjection, indent: usize) {
        let lang = self.app.language();
        let quiet = self.app.appearance.palette.secondary();
        let warning = self.app.appearance.palette.diagnostic();
        let errors = tool_error_lines(a, |code, msg| lang.error_summary(code, msg));
        let failed = !errors.is_empty()
            || matches!(a.status.as_str(), "failed" | "denied" | "indeterminate");
        let live = matches!(a.status.as_str(), "requested" | "waiting" | "active");
        let (action, target, meta) = tool_content::summary(lang, a);
        let mut line = Vec::new();
        if failed {
            line.push(Span::styled("! ", warning));
        }
        line.push(Span::styled(
            action,
            Style::default()
                .fg(self.app.appearance.palette.accent())
                .add_modifier(Modifier::BOLD),
        ));
        let mut tail = Vec::new();
        if a.status != "completed" {
            tail.push(Span::styled(
                format!("  {}", status_label(lang, &a.status)),
                if failed {
                    warning
                } else {
                    self.color([222, 183, 114])
                },
            ));
        }
        if !meta.is_empty() {
            tail.push(Span::styled(format!("  {meta}"), quiet));
        }
        let used = indent
            + if indent > 0 { 2 } else { 0 }
            + 2
            + line.iter().chain(&tail).map(Span::width).sum::<usize>();
        let available = usize::from(self.width).saturating_sub(used);
        if !target.is_empty() {
            let limit = available.clamp(8, 56) as u16;
            let preview = if a
                .tool
                .as_ref()
                .is_some_and(|t| t.shell.is_none() && t.process.is_none())
                && Span::raw(&target).width() > usize::from(limit)
            {
                let leaf = target.rsplit(['/', '\\']).next().unwrap_or_default();
                if leaf.is_empty() || leaf == target {
                    clipped(&target, limit)
                } else {
                    clipped(&format!("…/{leaf}"), limit)
                }
            } else {
                clipped(&target, limit)
            };
            line.push(Span::styled(
                format!("  {preview}"),
                self.color([193, 201, 212]),
            ));
        }
        line.extend(tail);
        let open = self.header(ToolTarget::Call(a.activity_id.clone()), indent, line);
        if !open {
            let last = if failed {
                tool_content::last_diagnostic(a)
            } else {
                None
            };
            for error in last.iter().chain(errors.iter().filter(|_| last.is_none())) {
                let text = error.trim().replace(char::is_control, " ");
                self.detail(
                    indent,
                    clipped(&text, self.width.saturating_sub(indent as u16 + 3)),
                    warning,
                );
            }
            if live {
                let mut lines = Vec::new();
                activity::push_live_preview(lang, &mut lines, a);
                self.doc.push(Role::Body, multiline_text(lines));
            }
            return;
        }
        let details = tool_content::details(lang, a);
        if details.is_empty() {
            self.detail(indent, activity_summary(lang, a), quiet);
        }
        // Keep a stream label with its first line and avoid filling the entire
        // window with a single wide result. All original lines remain available.
        let mut preview = details.len().min(6);
        if preview < details.len() && matches!(details[preview - 1].as_str(), "stdout:" | "stderr:")
        {
            preview -= 1;
        }
        let id = ToolTarget::More(a.activity_id.clone());
        let wide = usize::from(self.width.saturating_sub(indent as u16 + 2)).max(12) * 2;
        let split = details
            .iter()
            .take(preview)
            .position(|text| Span::raw(text).width() > wide)
            .unwrap_or(preview);
        let hidden = details.len() - split;
        let diagnostic = if failed {
            tool_content::last_diagnostic(a)
        } else {
            None
        };
        for (i, text) in details.into_iter().enumerate() {
            if i == split {
                let label = if self.app.tool_folds.open(&id) {
                    lang.text("tui.toolFold.less").to_owned()
                } else {
                    lang.format("tui.toolFold.more", &[hidden.to_string()])
                };
                if !self.header(
                    id.clone(),
                    indent + 1,
                    vec![Span::styled(label, self.app.appearance.palette.accent())],
                ) {
                    break;
                }
            }
            let highlight = diagnostic
                .as_ref()
                .map_or(i < errors.len(), |last| text.trim() == last);
            let color = if highlight {
                warning
            } else if matches!(text.as_str(), "stdout:" | "stderr:") {
                self.color([193, 201, 212])
            } else {
                self.color([172, 183, 198])
            };
            self.detail(indent, text, color);
        }
    }

    fn detail(&mut self, indent: usize, text: String, color: Color) {
        self.doc.detail(
            Span::styled(format!("{:indent$}│ ", ""), self.color([119, 139, 160])),
            Span::styled(text, color),
        );
    }
}

#[derive(Clone, Default)]
pub(super) struct ToolView {
    active: bool,
    area: Rect,
    rows: Vec<(u16, ToolTarget)>,
    focused: Option<ToolTarget>,
}
impl Renderer {
    pub(super) fn tool_controls(
        &self,
        frame: &mut Frame<'_>,
        app: &TuiApp,
        area: Rect,
        enabled: bool,
    ) -> (usize, Option<bool>) {
        let mut view = self.tools.borrow_mut();
        let cache = self.transcript.borrow();
        let Some(cache) = cache
            .as_ref()
            .filter(|_| enabled && area.width > 1 && area.height > 0)
        else {
            *view = ToolView::default();
            return (0, None);
        };
        let max = cache.document.maximum(area.height);
        let top = app.transcript_offset(max);
        let unread = app.tool_folds.unread(app, top < max);
        let headers = &cache.layout.headers;
        view.active = !headers.is_empty() && app.turn_selection.get().is_none();
        view.rows.clear();
        view.area = Rect::new(area.x, area.y, area.width - 1, area.height);
        if view.active {
            let first = headers.partition_point(|h| h.0 < top);
            for (row, id) in &headers[first..] {
                if row - top >= usize::from(area.height) {
                    break;
                }
                view.rows.push((area.y + (row - top) as u16, id.clone()));
            }
        }
        if let Some((y, _)) = view
            .rows
            .iter()
            .find(|(_, id)| Some(id) == view.focused.as_ref())
        {
            let style = match app.appearance.palette.color([45, 66, 82]) {
                Color::Reset => Style::default().add_modifier(Modifier::REVERSED),
                // Focus must not cover the failure marker or action colors.
                bg => Style::default().bg(bg),
            };
            frame
                .buffer_mut()
                .set_style(Rect::new(area.x, *y, area.width - 1, 1), style);
        } else {
            view.focused = None;
        }
        (unread, view.active.then(|| app.tool_folds.all_expanded()))
    }
    pub(crate) fn has_tools(&self) -> bool {
        self.tools.borrow().active
    }
    pub(crate) fn tool_at(&self, x: u16, y: u16) -> Option<ToolTarget> {
        let v = self.tools.borrow();
        if !v.area.contains(ratatui::layout::Position::new(x, y)) {
            return None;
        }
        v.rows
            .iter()
            .find(|(row, _)| *row == y)
            .map(|(_, id)| id.clone())
    }
    pub(crate) fn tool_focus(&self) -> Option<ToolTarget> {
        self.tools.borrow().focused.clone()
    }
    pub(crate) fn blur_tools(&self) {
        self.tools.borrow_mut().focused = None;
    }
    pub(crate) fn select_tool(&self, reverse: bool) -> bool {
        let mut v = self.tools.borrow_mut();
        let count = v.rows.len();
        if count == 0 {
            return false;
        }
        let at = v
            .rows
            .iter()
            .position(|(_, id)| Some(id) == v.focused.as_ref());
        let next = if reverse {
            (at.unwrap_or(0) + count - 1) % count
        } else {
            at.map_or(0, |n| (n + 1) % count)
        };
        v.focused = Some(v.rows[next].1.clone());
        true
    }
}
