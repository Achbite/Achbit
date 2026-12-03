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
    text::{Line, Text},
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
// One outer margin at either edge, one column reserved for the reading scrollbar.
pub fn editor_width(terminal_width: u16) -> u16 {
    text_width(terminal_width.saturating_sub(3))
}

#[derive(Clone, Copy)]
pub enum Role {
    User,
    Assistant,
    Tool(&'static str, Color),
    Body,
}
#[derive(Clone)]
struct Mark {
    first: usize,
    end: usize,
    role: Role,
}
#[derive(Clone, Default)]
pub struct Transcript {
    body: Document<'static>,
    marks: Vec<Mark>,
    width: u16,
}
impl Transcript {
    pub fn new(width: u16) -> Self {
        Self {
            width: text_width(width),
            ..Default::default()
        }
    }
    pub fn width(&self) -> u16 {
        self.width
    }
    pub fn blank(&mut self) {
        self.body.blank()
    }
    pub fn maximum(&self, height: u16) -> usize {
        self.body.maximum(height)
    }
    pub fn push(&mut self, role: Role, text: Text<'static>) {
        let first = self.body.len();
        self.body.append(text, self.width);
        if !matches!(role, Role::Body) {
            let height = if matches!(role, Role::Assistant) {
                usize::from(STAMP_ROWS)
            } else {
                1
            };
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
            if matches!(mark.role, Role::User) && look.palette != Palette::Mono {
                let band = Style::default()
                    .bg(look.palette.color([48, 46, 43]))
                    .fg(look.palette.color([241, 235, 226]));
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
            let (label, style) = match mark.role {
                Role::User => (
                    format!("{}{stop}", lang.text("tui.kind.user")),
                    role_style.add_modifier(Modifier::BOLD),
                ),
                Role::Assistant => (format!("{}{stop}", lang.text("tui.replyRole")), role_style),
                Role::Tool(marker, color) => (format!("{marker} "), Style::default().fg(color)),
                Role::Body => continue,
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
