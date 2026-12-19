//! First-turn presentation only. It reads current view facts and does not create a Session.
use super::{clipped, Renderer, AC_MARK};
use crate::app::TuiApp;
use ratatui::{
    layout::Rect,
    prelude::Frame,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph, Wrap},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

// Keep the meaningful end of a path, without slicing a grapheme or displaying control codes.
fn directory_label(value: &str, width: u16) -> String {
    let text: String = value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if text.width() <= usize::from(width) {
        return text;
    }
    if width == 0 {
        return String::new();
    }
    let mut remaining = usize::from(width - 1);
    let mut start = text.len();
    for (i, g) in text.grapheme_indices(true).rev() {
        let cells = g.width();
        if cells > remaining {
            break;
        }
        remaining -= cells;
        start = i;
    }
    format!("…{}", &text[start..])
}

fn row(f: &mut Frame<'_>, area: Rect, n: u16, line: Line<'_>) {
    if n < area.height && area.width > 0 {
        f.render_widget(
            Paragraph::new(line),
            Rect::new(area.x, area.y + n, area.width, 1),
        );
    }
}

pub(super) fn draw(renderer: &Renderer, f: &mut Frame<'_>, area: Rect, app: &TuiApp) {
    if area.is_empty() {
        return;
    }
    let lang = app.language();
    let strong = Style::default().add_modifier(Modifier::BOLD);
    let quiet = Style::default().add_modifier(Modifier::DIM);
    let accent = Style::default().fg(app.appearance.palette.color([219, 180, 156]));
    let directory = app.welcome_directory();
    let prompt = lang.text(if !app.initialized() {
        "tui.welcome.draft"
    } else if directory.is_some() {
        "tui.welcome.question"
    } else {
        "tui.welcome.prompt"
    });
    if area.height < 6 || area.width < 26 {
        renderer.draw_header(
            f,
            Rect {
                height: area.height.min(2),
                ..area
            },
            app,
        );
        row(f, area, 2, Line::raw(clipped(prompt, area.width)));
        return;
    }
    let w = area.width.min(92);
    let split = w >= 72;
    let h = area.height.min(if split { 9 } else { 11 });
    let card = Rect::new(area.x, area.y, w, h);
    let state = lang.text(if app.initialized() {
        "tui.ready"
    } else {
        "tui.initializing"
    });
    let minimal = app
        .projection()
        .map_or(app.start_minimal, |p| p.mode.as_deref() == Some("minimal"));
    let version = if w >= 40 {
        concat!(" v", env!("CARGO_PKG_VERSION"), " ")
    } else {
        " "
    };
    let name = Line::from(vec![
        Span::styled(" Achbit", strong),
        Span::styled(version, quiet),
    ]);
    let label = format!(
        " {}{} ",
        if minimal && w >= 40 {
            "minimal · "
        } else {
            ""
        },
        state
    );
    let border = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(accent.add_modifier(Modifier::DIM))
        .title(name)
        .title(Line::styled(label, Style::default()).right_aligned());
    f.render_widget(border, card);
    // The terminal owns its background. Identity, headings and the grouping still read in monochrome.
    let pad = if w < 40 { 2 } else { 3 };
    let top = if h >= 9 { 2 } else { 1 };
    let inner = Rect::new(card.x + pad, card.y + top, w - pad * 2, h - top - 1);
    let dir = directory
        .as_deref()
        .unwrap_or_else(|| lang.text("tui.welcome.unbound"));
    let commands = [
        ("/sessions", "tui.command.sessions"),
        ("/model", "tui.welcome.model"),
    ];
    let guide = |f: &mut Frame<'_>, a: Rect| {
        row(
            f,
            a,
            0,
            Line::styled(lang.text("tui.welcome.start"), strong),
        );
        if a.height >= 2 {
            let p = Rect::new(a.x, a.y + 1, a.width, (a.height - 1).min(2));
            f.render_widget(Paragraph::new(prompt).wrap(Wrap { trim: true }), p);
        }
        if app.initialized() {
            if a.height >= 5 {
                for (i, (key, hint)) in commands.into_iter().enumerate() {
                    row(
                        f,
                        a,
                        3 + i as u16,
                        Line::from(vec![
                            Span::styled(format!("{key:<11}"), accent),
                            Span::styled(
                                clipped(lang.text(hint), a.width.saturating_sub(11)),
                                quiet,
                            ),
                        ]),
                    );
                }
            } else if a.height >= 4 {
                row(f, a, 3, Line::styled("/sessions  /model", accent));
            }
        }
    };
    if split {
        let left = (inner.width / 3).clamp(21, 28);
        let id = Rect {
            width: left,
            ..inner
        };
        for (n, mark) in AC_MARK.into_iter().enumerate() {
            row(
                f,
                id,
                n as u16,
                Line::styled(mark, accent.add_modifier(Modifier::BOLD)),
            );
        }
        if id.height >= 5 {
            row(
                f,
                id,
                3,
                Line::styled(lang.text("tui.welcome.workspace"), quiet),
            );
            row(f, id, 4, Line::raw(directory_label(dir, left)));
        } else {
            row(f, id, 2, Line::raw(directory_label(dir, left)));
        }
        let divider = Rect::new(id.right() + 1, inner.y, 1, inner.height.min(5));
        f.render_widget(
            Block::default().borders(Borders::LEFT).border_style(quiet),
            divider,
        );
        let x = divider.right() + 2;
        guide(f, Rect::new(x, inner.y, inner.right() - x, inner.height));
    } else {
        let gap = 11;
        let place = inner.width.saturating_sub(gap);
        row(
            f,
            inner,
            0,
            Line::from(vec![
                Span::styled(AC_MARK[0], accent.add_modifier(Modifier::BOLD)),
                Span::raw("  "),
                Span::styled(clipped(lang.text("tui.welcome.workspace"), place), quiet),
            ]),
        );
        row(
            f,
            inner,
            1,
            Line::from(vec![
                Span::styled(AC_MARK[1], accent.add_modifier(Modifier::BOLD)),
                Span::raw("  "),
                Span::raw(directory_label(dir, place)),
            ]),
        );
        let offset = if h >= 9 { 3 } else { 2 };
        guide(
            f,
            Rect::new(
                inner.x,
                inner.y + offset,
                inner.width,
                inner.height.saturating_sub(offset),
            ),
        );
    }
}
