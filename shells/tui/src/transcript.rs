//! Wrap content at its own width; decorate visible visual rows afterwards. A view preference
//! never enters the Session projection, reflows a message or resets a detached scroll offset.
use crate::{
    document::Document,
    i18n::Language,
    mascot::{Appearance, Palette, STAMP_COLS, STAMP_ROWS},
};
use ratatui::{
    layout::Rect,
    prelude::Frame,
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Paragraph},
};

pub fn gutter(width: u16) -> u16 {
    let n = STAMP_COLS + 2;
    if width >= n + 2 {
        n
    } else {
        0
    }
}
pub fn text_width(width: u16) -> u16 {
    width - gutter(width)
}
// The composer has a two-cell prompt, independent of the transcript's mascot.
pub fn editor_gutter(available: u16) -> u16 {
    if available >= 4 {
        2
    } else {
        0
    }
}

// One outer margin at either edge, one column of right padding.
pub fn editor_width(terminal_width: u16) -> u16 {
    let available = terminal_width.saturating_sub(3);
    available - editor_gutter(available)
}

#[derive(Clone, Copy)]
pub enum Role {
    User,
    Assistant,
    Tool(&'static str, Color),
    Output(u16),
    Body,
}
#[derive(Clone)]
struct Mark {
    first: usize,
    end: usize,
    role: Role,
}
#[derive(Clone, Copy)]
struct ReadingPosition {
    line: usize,
    row_in_line: usize,
    line_height: usize,
}

#[derive(Clone, Default)]
pub struct Transcript {
    line_starts: Vec<usize>,
    blocks: Vec<std::ops::Range<usize>>,
    anchor: Option<(usize, ReadingPosition)>,
    body: Document<'static>,
    marks: Vec<Mark>,
    pub(crate) turns: Vec<(usize, String)>,
    width: u16,
}
impl Transcript {
    pub fn new(width: u16) -> Self {
        Self {
            width: text_width(width),
            ..Default::default()
        }
    }
    pub fn markdown(
        &mut self,
        lines: &mut Vec<Line<'static>>,
        language: Language,
        input: &str,
        style: crate::markdown::MarkdownStyle,
    ) {
        let base = lines.len();
        lines.extend(crate::markdown::render_blocks(
            language,
            input,
            self.width,
            style,
            |range| {
                self.blocks.push(base + range.start..base + range.end);
            },
        ));
        // The Markdown writer trims trailing blank lines before returning.
        if let Some(block) = self.blocks.last_mut() {
            block.end = block.end.min(lines.len());
        }
    }
    pub fn blank(&mut self) {
        self.line_starts.push(self.body.len());
        self.body.blank()
    }

    fn line_height(&self, line: usize) -> usize {
        self.line_starts
            .get(line + 1)
            .copied()
            .unwrap_or(self.body.len())
            - self.line_starts[line]
    }

    // Keep the original fraction through repeated resizes to avoid rounding drift.
    // Normal draws and scrolling never search the transcript.
    pub fn reflow_from(&mut self, previous: &Self, row: usize) -> usize {
        if previous.line_starts.is_empty() {
            return row;
        }
        let position = match previous.anchor {
            Some((top, position)) if top == row => position,
            _ => {
                let row = row.min(previous.body.len() - 1);
                let line = previous.line_starts.partition_point(|&start| start <= row) - 1;
                ReadingPosition {
                    line,
                    row_in_line: row - previous.line_starts[line],
                    line_height: previous.line_height(line),
                }
            }
        };
        let Some(start) = self.line_starts.get(position.line) else {
            return row;
        };
        let top =
            *start + position.row_in_line * self.line_height(position.line) / position.line_height;
        self.anchor = Some((top, position));
        top
    }
    pub fn detail(&mut self, guide: Span<'static>, text: Span<'static>) {
        // Wrapped continuations are still one logical line for resize anchoring.
        let first = self.body.len();
        self.line_starts.push(first);
        let indent = guide.width().saturating_sub(2) as u16;
        self.body
            .append_prefixed(guide, Line::from(text), self.width);
        self.marks.push(Mark {
            first,
            end: self.body.len(),
            role: Role::Output(indent),
        });
    }
    pub fn maximum(&self, height: u16) -> usize {
        self.body.maximum(height)
    }
    pub fn push(&mut self, role: Role, text: Text<'static>) {
        let first = self.body.len();
        if matches!(role, Role::User) {
            // Keep only a short label and the actual wrapped row in the transcript cache.
            let title = text
                .lines
                .iter()
                .find(|line| line.spans.iter().any(|span| !span.content.is_empty()))
                .map(|line| {
                    line.spans
                        .iter()
                        .flat_map(|s| s.content.chars())
                        .take(80)
                        .collect()
                })
                .unwrap_or_default();
            self.turns.push((first, title));
        }
        // Tables and math can expand to different numbers of lines as the width changes.
        let mut line = 0;
        let mut blocks = self.blocks.iter();
        let mut block = blocks.next();
        self.body.append(text, self.width, |row| {
            if block.as_ref().is_some_and(|t| line >= t.end) {
                block = blocks.next();
            }
            if block.as_ref().is_none_or(|t| line <= t.start) {
                self.line_starts.push(row);
            }
            line += 1;
        });
        self.blocks.clear();
        if !matches!(role, Role::Body) {
            let height = if matches!(role, Role::Assistant) {
                usize::from(STAMP_ROWS)
            } else {
                1
            };
            if self.body.len() == first {
                self.blank();
            }
            // Padding for the avatar is visual only and must not shift later logical lines.
            while self.body.len() - first < height {
                self.body.blank();
            }
            self.marks.push(Mark {
                first,
                end: self.body.len(),
                role,
            });
        }
    }
    pub fn draw(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        offset: usize,
        lang: Language,
        look: Appearance,
    ) {
        let lane = gutter(area.width);
        let start = self.marks.partition_point(|mark| mark.end <= offset);
        let end = offset + usize::from(area.height);
        let stop = if lang == Language::ZhCn { "：" } else { ": " };
        for mark in self.marks[start..]
            .iter()
            .take_while(|mark| mark.first < end)
        {
            let first = mark.first.max(offset);
            let y = area.y + (first - offset) as u16;
            let height = (mark.end.min(end) - first) as u16;
            if let Role::Output(indent) = mark.role {
                let inset = (lane + indent).min(area.width);
                if look.palette != Palette::Mono && inset < area.width {
                    frame.render_widget(
                        Block::default()
                            .style(Style::default().bg(look.palette.color([52, 59, 72]))),
                        Rect::new(area.x + inset, y, area.width - inset, height),
                    );
                }
                continue;
            }
            if matches!(mark.role, Role::User) && look.palette != Palette::Mono {
                let band = Style::default()
                    .bg(look.palette.color([67, 71, 81]))
                    .fg(look.palette.color([238, 240, 245]));
                frame.render_widget(
                    Block::default().style(band),
                    Rect::new(area.x, y, area.width, height),
                );
            }
            if lane == 0 {
                continue;
            }
            let role_style = Style::default().fg(look.palette.color([217, 182, 159]));
            if matches!(mark.role, Role::Assistant) {
                if let Some(raster) = look.art(look.pet, false) {
                    for row in first..mark.end.min(mark.first + usize::from(STAMP_ROWS)).min(end) {
                        let mut line = raster.row(row - mark.first, look.palette);
                        if row == mark.first {
                            line.push_span(ratatui::text::Span::styled(stop, role_style));
                        }
                        frame.render_widget(
                            Paragraph::new(line),
                            Rect::new(area.x, area.y + (row - offset) as u16, lane, 1),
                        );
                    }
                    continue;
                }
            }
            if first != mark.first {
                continue;
            }
            let label_style = role_style.add_modifier(Modifier::BOLD);
            let (label, style) = match mark.role {
                Role::User => (format!("{}{stop}", lang.text("tui.kind.user")), label_style),
                Role::Assistant => (format!("{}{stop}", lang.text("tui.replyRole")), label_style),
                Role::Tool(marker, color) => (format!("{marker} "), Style::default().fg(color)),
                Role::Body | Role::Output(_) => continue,
            };
            frame.render_widget(
                Paragraph::new(Line::from(label).right_aligned()).style(style),
                Rect::new(area.x, y, lane, 1),
            );
        }
        self.body.draw(
            frame,
            Rect::new(area.x + lane, area.y, area.width - lane, area.height),
            offset,
        );
    }
}
