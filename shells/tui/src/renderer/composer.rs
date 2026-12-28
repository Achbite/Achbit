//! Keep the editor, the keyboard owner and the one-line status bar in sync.
use super::*;

pub(super) fn ordinary_status(app: &TuiApp) -> bool {
    let language = app.language();
    app.connection_error().is_none()
        && !app.input_failed()
        && [
            language.text("tui.ready"),
            language.text("tui.commandAccepted"),
        ]
        .contains(&app.status())
}

fn editor_focused(app: &TuiApp) -> bool {
    !app.approval_menu.open()
        && app.appearance.picker.is_none()
        && app.turn_selection.get().is_none()
        && app.renderer().tool_focus().is_none()
        && !app.model_picker_open()
        && !app.agent_picker_open()
        && !app.session_picker_open()
}

fn input_context(app: &TuiApp) -> String {
    let language = app.language();
    if !app.initialized() {
        return language.text("tui.startupDraft").into();
    }
    if let Some(query) = app.search_query() {
        return format!("Ctrl+R: {query}");
    }
    let mut labels = Vec::new();
    if let Some(profile) = app.next_message_profile() {
        labels.push(language.format("tui.nextProfile", &[profile.into()]));
    }
    let plugins = app.selected_plugin_labels();
    if !plugins.is_empty() {
        labels.push(language.format("tui.inputSelectedPlugins", &[plugins.join(", ")]));
    }
    labels.join(" · ")
}

pub(super) fn draw_input(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &TuiApp,
    layout: crate::terminal_editor::Layout,
) {
    let focused = editor_focused(app);
    let gutter = transcript::editor_gutter(area.width.saturating_sub(1));
    let quiet = secondary_text(app);
    // Spend the spacer below the editor before scrolling a line of the draft away.
    let spacer = usize::from(area.height) > layout.rows.len().min(4) + 1;
    let mut block = Block::default()
        .borders(Borders::TOP)
        .padding(Padding::new(gutter, 1, 0, u16::from(spacer)))
        .border_style(Style::default().fg(Color::DarkGray));
    if focused {
        let title = input_context(app);
        if !title.is_empty() {
            block = block
                .title(format!(
                    " {} ",
                    clipped(&title, area.width.saturating_sub(2))
                ))
                .title_style(quiet);
        }
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.is_empty() {
        return;
    }
    if focused && gutter > 0 {
        frame.render_widget(
            Paragraph::new("›").style(Style::default().fg(app.appearance.palette.accent())),
            Rect::new(area.x, inner.y, 1, 1),
        );
    }
    let (row, column) = layout.cursor;
    let start = (row + 1).saturating_sub(usize::from(inner.height));
    if focused && app.input().is_empty() && app.search_query().is_none() {
        let placeholder = app.language().text("tui.inputTitle");
        if Span::raw(placeholder).width() <= usize::from(inner.width) {
            frame.render_widget(Paragraph::new(placeholder).style(quiet), inner);
        }
    } else {
        let rows = layout
            .rows
            .into_iter()
            .skip(start)
            .take(usize::from(inner.height))
            .map(Line::from)
            .collect::<Vec<_>>();
        let style = if focused {
            Style::default()
        } else {
            Style::default().add_modifier(Modifier::DIM)
        };
        frame.render_widget(Paragraph::new(rows).style(style), inner);
    }
    if focused {
        frame.set_cursor_position((
            inner.x + (column as u16).min(inner.width - 1),
            inner.y + (row - start) as u16,
        ));
    }
}

fn picker_keys(app: &TuiApp, width: u16) -> Option<&'static str> {
    let arrows = "↑/↓ · Enter · Esc";
    let completion = "↑/↓ · Tab/Enter · Esc";
    let (key, compact) = if app.appearance.picker.is_some() {
        ("tui.pet.keys", arrows)
    } else if app.agent_picker_open()
        || app.session_picker_open()
        || app.model_picker_open()
        || app.search_query().is_some()
    {
        ("tui.modelPickerKeys", arrows)
    } else if app.plugin_picker_open() {
        ("tui.pluginPickerKeys", completion)
    } else if app.initialized() && app.command_picker_open() {
        ("tui.commandPickerHint", completion)
    } else {
        return None;
    };
    let keys = app.language().text(key);
    Some(if Span::raw(keys).width() <= usize::from(width) {
        keys
    } else {
        compact
    })
}

// Only include complete groups. A truncated number could misrepresent usage.
fn metrics(app: &TuiApp, width: u16) -> String {
    let Some(projection) = app.projection() else {
        return String::new();
    };
    let language = app.language();
    let mut groups = vec![app.agent_status()];
    if let Some(usage) = projection.context_usage.as_ref() {
        groups.push(language.format("tui.contextMetric", &[percent_label(usage)]));
    }
    groups.push(language.format(
        "tui.tokenMetrics",
        &[
            format_number(projection.token_usage.input_tokens),
            format_number(projection.token_usage.output_tokens),
        ],
    ));
    if projection.token_usage.cache_available {
        groups.push(language.format("tui.cacheHit", &[cache_hit_label(projection)]));
    }
    let mut line = String::new();
    for group in groups.into_iter().filter(|s| !s.is_empty()) {
        let gap = if line.is_empty() { "" } else { " · " };
        if Span::raw(&line).width() + gap.chars().count() + Span::raw(&group).width()
            > usize::from(width)
        {
            break;
        }
        line.push_str(gap);
        line.push_str(&group);
    }
    line
}

pub(super) fn draw_footer(frame: &mut Frame<'_>, area: Rect, app: &TuiApp, completed: bool) {
    let language = app.language();
    let quiet = secondary_text(app);
    let show = |frame: &mut Frame<'_>, text: &str, style| {
        frame.render_widget(Paragraph::new(clipped(text, area.width)).style(style), area);
    };
    if app.connection_error().is_some() || app.input_failed() {
        show(
            frame,
            app.status(),
            Style::default().fg(app.appearance.palette.diagnostic()),
        );
        return;
    }
    // The approval and turn panels already draw their own keyboard hints.
    if app.approval_menu.open() || app.turn_selection.get().is_some() {
        if !ordinary_status(app) {
            show(frame, app.status(), quiet);
        }
        return;
    }
    if let Some(keys) = picker_keys(app, area.width) {
        show(frame, keys, quiet);
        return;
    }
    let mut left = app.status().to_string();
    if completed {
        left = format!("✓ {}", language.text("tui.turnComplete"));
    } else if ordinary_status(app) {
        if app.viewing_agent() {
            left = language.text("tui.agentBackHint").into();
        } else if app.projection().is_some_and(|p| p.run.is_some()) {
            left.clear();
        } else if app.input().is_empty() {
            append_shortcuts(&mut left, language.text("tui.footerHint"), area.width);
        } else if !app.input().starts_with('/') {
            left.clear();
            append_shortcuts(&mut left, language.text("tui.draftKeys"), area.width);
        }
    }
    if completed {
        frame.render_widget(
            Paragraph::new(completion_line(app, &clipped(&left, area.width))),
            area,
        );
    } else {
        show(frame, &left, quiet);
    }
    let remaining = area
        .width
        .saturating_sub(Span::raw(&left).width().min(usize::from(area.width)) as u16)
        .saturating_sub(2);
    if remaining > 0 {
        let right = metrics(app, remaining);
        let usage = Rect::new(area.right() - remaining, area.y, remaining, area.height);
        frame.render_widget(Paragraph::new(right).right_aligned().style(quiet), usage);
    }
}
