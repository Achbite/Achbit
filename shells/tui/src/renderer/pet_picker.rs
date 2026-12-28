use crate::{
    app::TuiApp,
    mascot::{CHOICES, PREVIEW_COLS, PREVIEW_ROWS, STAMP_COLS, STAMP_ROWS},
};
use ratatui::{
    layout::Rect,
    prelude::Frame,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

/// Highlighting previews the candidate here, without changing the conversation underneath.
pub(super) fn draw(frame: &mut Frame<'_>, anchor: Rect, app: &TuiApp, index: usize) {
    if anchor.is_empty() {
        return;
    }
    let lang = app.language();
    let inner =
        super::pickers::choice_area(frame, anchor, lang.text("tui.pet.title"), CHOICES.len());
    let count = usize::from(inner.height);
    let start = (index + 1).saturating_sub(count);
    let body_height = inner.height;
    let body_width = inner.width.min(52);
    let large = body_width >= PREVIEW_COLS + 16 && body_height >= PREVIEW_ROWS;
    let (cols, rows) = if large {
        (PREVIEW_COLS, PREVIEW_ROWS)
    } else {
        (STAMP_COLS, STAMP_ROWS)
    };
    let preview = (body_width >= cols + 16 && body_height >= rows)
        .then(|| app.appearance.art(index, large))
        .flatten();
    let list_width = body_width - if preview.is_some() { cols + 2 } else { 0 };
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
        for row in 0..rows {
            frame.render_widget(
                Paragraph::new(raster.row(usize::from(row), app.appearance.palette)),
                Rect::new(
                    inner.x + body_width - cols - 1,
                    inner.y + (body_height - rows) / 2 + row,
                    cols,
                    1,
                ),
            );
        }
    } else if body_width >= 32 && CHOICES[index].id == "text" {
        let style = Style::default()
            .fg(app.appearance.palette.color([217, 182, 159]))
            .add_modifier(Modifier::BOLD);
        frame.render_widget(
            Paragraph::new(lang.text("tui.replyRole")).style(style),
            Rect::new(
                inner.x + body_width - 12,
                inner.y + (body_height - 1) / 2,
                10,
                1,
            ),
        );
    }
}
