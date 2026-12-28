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
    tools: Rect,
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

    pub fn tool_toggle_at(&self, column: u16, row: u16) -> bool {
        self.tools.contains(Position::new(column, row))
    }

    pub fn item(&self, column: u16, row: u16) -> Option<usize> {
        self.menu
            .contains(Position::new(column, row))
            .then(|| self.first + usize::from(row - self.menu.y))
    }

    fn draw_controls(
        &mut self,
        frame: &mut Frame<'_>,
        mut area: Rect,
        lang: Language,
        palette: crate::mascot::Palette,
        open: bool,
        unread: usize,
        tools_expanded: Option<bool>,
    ) {
        if area.is_empty() {
            return;
        }
        let reserve = if self.count > 0 && area.width >= 6 {
            4
        } else {
            0
        };
        // Each action owns exactly its visible cells. Keep full shortcut names
        // when the status on the left leaves only a few columns.
        let mut place = |choices: &[&str], style: Style, reserve: u16| {
            let available = area.width.saturating_sub(reserve);
            for &text in choices {
                let width = Span::raw(text).width() as u16;
                if width <= available {
                    let target = Rect::new(area.right() - width, area.y, width, 1);
                    frame.render_widget(Paragraph::new(text).style(style), target);
                    area.width = area.width.saturating_sub(width + 2);
                    return target;
                }
            }
            Rect::default()
        };
        if self.detached {
            let label = if unread == 0 {
                lang.text("tui.latestTurn").to_owned()
            } else {
                lang.format("tui.newMessages", &[unread.to_string()])
            };
            let latest = format!("↓ {label} F6");
            let compact = if unread == 0 {
                "↓ F6".to_owned()
            } else {
                format!("+{unread} F6")
            };
            let style = Style::default()
                .fg(palette.accent())
                .add_modifier(Modifier::BOLD);
            let style = if unread > 0 {
                style.add_modifier(Modifier::REVERSED)
            } else {
                style
            };
            self.latest = place(&[&latest, &compact, "↓ F6", "F6"], style, reserve);
        }
        let shortcut = Style::default().fg(palette.color([192, 201, 213]));
        if self.count > 0 {
            let direction = if open { "▴" } else { "▾" };
            let label = format!("F3 {direction} {}", lang.text("tui.turnNavigation"));
            let short = format!("F3 {direction}");
            self.toggle = place(&[&label, &short, "F3"], shortcut, 0);
            let count = format!("{} / {}", self.current + 1, self.count);
            place(&[&count], Style::default().fg(palette.secondary()), 0);
        }
        if let Some(expanded) = tools_expanded.filter(|_| !open) {
            let label = lang.text(if expanded {
                "tui.collapseTools"
            } else {
                "tui.expandTools"
            });
            self.tools = place(&[&format!("Ctrl+O {label}"), "Ctrl+O"], shortcut, 0);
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
        unread: usize,
        tools_expanded: Option<bool>,
    ) {
        let cache = self.transcript.borrow();
        let Some(doc) = cache.as_ref().map(|cache| &cache.document) else {
            return;
        };
        let maximum = doc.maximum(area.height);
        if maximum == 0 && tools_expanded.is_none() {
            return;
        }
        let offset = app.transcript_offset(maximum);
        let detached = offset < maximum;
        let count = if maximum > 0 { doc.turns.len() } else { 0 };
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
        view.draw_controls(
            frame,
            controls,
            app.language(),
            app.appearance.palette,
            selected.is_some(),
            unread,
            tools_expanded,
        );
        if let Some(index) = selected {
            view.draw_menu(frame, area, app.language(), index, &doc.turns);
        }
        self.turn_navigation.set(view);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyCode;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn unread_and_fold_controls_keep_distinct_hits_as_space_shrinks() {
        for lang in [Language::ZhCn, Language::EnUs] {
            for width in [2, 6, 9, 11, 24, 48, 80] {
                let mut view = TurnNavigation {
                    count: 7,
                    detached: true,
                    ..Default::default()
                };
                let mut terminal = Terminal::new(TestBackend::new(width, 1)).unwrap();
                terminal
                    .draw(|frame| {
                        view.draw_controls(
                            frame,
                            frame.area(),
                            lang,
                            crate::mascot::Palette::Rgb,
                            false,
                            2,
                            Some(false),
                        )
                    })
                    .unwrap();
                let cells = terminal.backend().buffer();
                let dock = (0..width)
                    .map(|x| cells[(x, 0)].symbol())
                    .collect::<String>();
                assert!(dock.ends_with("F6"), "{dock}");
                for x in view.latest.left()..view.latest.right() {
                    assert_eq!(view.click(x, 0), Some(KeyCode::F(6)));
                    assert!(!view.tool_toggle_at(x, 0));
                }
                if width >= 6 {
                    assert_eq!(view.click(view.toggle.x, 0), Some(KeyCode::F(3)));
                }
                if width == 9 {
                    assert!(dock.ends_with("+2 F6"), "{dock}");
                }
                if width == 80 {
                    assert!(dock.contains("Ctrl+O"), "{dock}");
                    assert_eq!(cells[(view.tools.x, 0)].fg, cells[(view.toggle.x, 0)].fg);
                    assert_ne!(cells[(view.tools.x, 0)].fg, cells[(view.latest.x, 0)].fg);
                    let label = lang.format("tui.newMessages", &["2".into()]);
                    assert!(dock
                        .split_whitespace()
                        .collect::<String>()
                        .contains(&label.split_whitespace().collect::<String>()));
                    assert!(view.tool_toggle_at(view.tools.x, 0));
                    assert_eq!(view.click(view.tools.x, 0), None);
                }
            }
        }
    }
}
