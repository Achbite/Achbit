use super::*;
use ratatui::layout::Position;

/// Hit regions belong to one rendered frame. The picker reuses the same row
/// indices for mouse, arrow keys and Enter, including after a resize.
#[derive(Clone, Copy, Default)]
pub(crate) struct TurnNavigation {
    pub count: usize,
    pub detached: bool,
    pub current: usize,
    pub menu: Rect,
    first: usize,
    toggle: Rect,
    latest: Rect,
}

impl TurnNavigation {
    pub fn click(&self, column: u16, row: u16) -> Option<crossterm::event::KeyCode> {
        use crossterm::event::KeyCode;
        let pos = Position::new(column, row);
        if self.toggle.contains(pos) {
            Some(KeyCode::F(3))
        } else if self.latest.contains(pos) {
            Some(KeyCode::F(6))
        } else {
            None
        }
    }

    pub fn item(&self, column: u16, row: u16) -> Option<usize> {
        self.menu
            .contains(Position::new(column, row))
            .then(|| self.first + usize::from(row - self.menu.y))
    }

    fn draw_controls(&mut self, frame: &mut Frame<'_>, area: Rect, lang: Language, open: bool) {
        if area.is_empty() {
            return;
        }
        let direction = if open { "▴" } else { "▾" };
        let label = format!("F3 {direction} {}", lang.text("tui.turnNavigation"));
        let short = format!("F3 {direction}");
        let latest = format!("↓ {} F6", lang.text("tui.latestTurn"));
        let count = format!("{} / {}  ", self.current + 1, self.count);
        let width = |s: &str| Span::raw(s).width() as u16;
        let mut right = area.right();
        // Prefer complete key names to clipped hints. The run label always owns the left side.
        if self.detached {
            let text = if width(&latest) + 5 <= area.width {
                &latest
            } else if area.width >= 10 {
                "↓ F6"
            } else {
                "F6"
            };
            if area.width < width(text) {
                return;
            }
            right -= width(text);
            self.latest = Rect::new(right, area.y, width(text), 1);
            frame.render_widget(
                Paragraph::new(text).style(Style::default().fg(Color::Cyan)),
                self.latest,
            );
            right = right.saturating_sub(2);
        }
        if self.count == 0 {
            return;
        }
        let room = right.saturating_sub(area.x);
        let text = if room >= width(&label) {
            &label
        } else if room >= width(&short) {
            &short
        } else {
            "F3"
        };
        if room < width(text) {
            return;
        }
        right -= width(text);
        self.toggle = Rect::new(right, area.y, width(text), 1);
        frame.render_widget(
            Paragraph::new(text).style(Style::default().fg(Color::Cyan)),
            self.toggle,
        );
        if right - area.x >= width(&count) {
            frame.render_widget(
                Paragraph::new(count.as_str()).style(Style::default().fg(Color::DarkGray)),
                Rect::new(right - width(&count), area.y, width(&count), 1),
            );
        }
    }

    fn draw_menu(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        lang: Language,
        selected: usize,
        turns: &[(usize, String)],
    ) {
        // Clear complete rows so a wide glyph underneath cannot swallow the selection marker.
        let w = area.width;
        let hint = lang.text("tui.turnNavigationHint");
        let show_hint = area.height >= 4 && Span::raw(hint).width() <= usize::from(w);
        let border = area.height >= 3;
        let rows = usize::from(area.height - u16::from(show_hint) - u16::from(border))
            .min(10)
            .min(turns.len());
        let height = rows as u16 + u16::from(show_hint) + u16::from(border);
        let panel = Rect::new(area.right() - w, area.bottom() - height, w, height);
        frame.render_widget(Clear, panel);
        if border {
            let block = Block::default()
                .borders(Borders::TOP)
                .border_style(Style::default().fg(Color::DarkGray))
                .title(lang.text("tui.turnNavigation"));
            frame.render_widget(block, panel);
        }
        self.menu = Rect::new(panel.x, panel.y + u16::from(border), w, rows as u16);
        self.first = selected.saturating_sub(rows / 2).min(turns.len() - rows);
        for (i, (_, title)) in turns.iter().enumerate().skip(self.first).take(rows) {
            let line = format!(
                "{} {}. {title}",
                if i == selected { "›" } else { " " },
                i + 1
            );
            let style = if i == selected {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            frame.render_widget(
                Paragraph::new(clipped(&line, w)).style(style),
                Rect::new(panel.x, self.menu.y + (i - self.first) as u16, w, 1),
            );
        }
        if show_hint {
            frame.render_widget(
                Paragraph::new(hint).style(Style::default().fg(Color::DarkGray)),
                Rect::new(panel.x, panel.bottom() - 1, w, 1),
            );
        }
    }
}

impl Renderer {
    pub(crate) fn turn_row(&self, index: usize) -> Option<usize> {
        self.transcript
            .borrow()
            .as_ref()?
            .document
            .turns
            .get(index)
            .map(|t| t.0)
    }

    pub(super) fn draw_navigation(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        controls: Rect,
        app: &TuiApp,
    ) {
        let cache = self.transcript.borrow();
        let Some(doc) = cache.as_ref().map(|cache| &cache.document) else {
            return;
        };
        let maximum = doc.maximum(area.height);
        if maximum == 0 {
            return;
        }
        let offset = app.transcript_offset(maximum);
        let detached = offset < maximum;
        let count = doc.turns.len();
        let current = if detached {
            doc.turns
                .partition_point(|(row, _)| *row <= offset)
                .saturating_sub(1)
        } else {
            count.saturating_sub(1)
        };
        let mut view = TurnNavigation {
            current,
            count,
            detached,
            ..Default::default()
        };
        let selected = app
            .turn_selection
            .get()
            .zip(count.checked_sub(1))
            .map(|(index, last)| index.min(last));
        app.turn_selection.set(selected);
        view.draw_controls(frame, controls, app.language(), selected.is_some());
        if let Some(index) = selected {
            view.draw_menu(frame, area, app.language(), index, &doc.turns);
        }
        self.turn_navigation.set(view);
    }
}
