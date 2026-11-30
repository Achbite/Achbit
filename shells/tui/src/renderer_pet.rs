use crate::{
    app::TuiApp,
    mascot::{CHOICES, PREVIEW_COLS, PREVIEW_ROWS},
};
use ratatui::{
    layout::Rect,
    prelude::Frame,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

/// Highlighting previews the candidate here, without changing the conversation underneath.
pub(super) fn draw(frame: &mut Frame<'_>, anchor: Rect, app: &TuiApp, index: usize) {
    if anchor.is_empty() {
        return;
    }
    let lang = app.language();
    let w = anchor.width.min(52);
    let h = anchor.height.min(CHOICES.len() as u16 + 3);
    let area = Rect::new(anchor.x, anchor.bottom() - h, w, h);
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::TOP)
        .title(lang.text("tui.pet.title"))
        .border_style(Style::default().fg(Color::Cyan));
    let inner = if h > 1 {
        let inner = block.inner(area);
        frame.render_widget(block, area);
        inner
    } else {
        area
    };
    let hint = u16::from(inner.height > 2);
    let count = usize::from(inner.height - hint).min(CHOICES.len());
    let start = (index + 1).saturating_sub(count);
    let preview = (inner.width >= 29 && inner.height - hint >= PREVIEW_ROWS)
        .then(|| app.appearance.art(index, true))
        .flatten();
    let list_width = inner.width
        - if preview.is_some() {
            PREVIEW_COLS + 2
        } else {
            0
        };
    for (i, pet) in CHOICES.iter().enumerate().skip(start).take(count) {
        let hot = i == index;
        let style = if hot {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        let line = Line::from(vec![
            Span::styled(if hot { "› " } else { "  " }, style),
            Span::styled(pet.name(lang), style),
            Span::raw(if i == app.appearance.pet { " ✓" } else { "" }),
        ]);
        frame.render_widget(
            Paragraph::new(line),
            Rect::new(inner.x, inner.y + (i - start) as u16, list_width, 1),
        );
    }
    if let Some(raster) = preview {
        for row in 0..PREVIEW_ROWS {
            frame.render_widget(
                Paragraph::new(raster.row(usize::from(row), app.appearance.palette)),
                Rect::new(
                    inner.right() - PREVIEW_COLS - 1,
                    inner.y + row,
                    PREVIEW_COLS,
                    1,
                ),
            );
        }
    }
    if hint != 0 {
        frame.render_widget(
            Paragraph::new(super::clipped(lang.text("tui.pet.keys"), inner.width))
                .style(Style::default().fg(Color::DarkGray)),
            Rect::new(inner.x, inner.bottom() - 1, inner.width, 1),
        );
    }
}
