use super::*;

impl Renderer {
    pub(super) fn draw_command_picker(&self, frame: &mut Frame<'_>, anchor: Rect, app: &TuiApp) {
        if anchor.height == 0 || anchor.width == 0 {
            return;
        }
        let show_hint = anchor.height > 1;
        let visible = usize::from(anchor.height.saturating_sub(u16::from(show_hint))).min(7);
        let entries = app.command_picker_entries(visible);
        let height = entries.len() as u16 + u16::from(show_hint);
        let area = Rect::new(
            anchor.x,
            anchor.bottom().saturating_sub(height),
            anchor.width,
            height,
        );
        let mut lines = Vec::new();
        let command_width = entries
            .iter()
            .map(|entry| entry.command.len())
            .max()
            .unwrap_or(0);
        for entry in entries {
            let marker = if entry.highlighted { ">" } else { " " };
            let label = format!("{marker} {:command_width$} ", entry.command);
            let description_width = area.width.saturating_sub(label.len() as u16);
            lines.push(Line::from(vec![
                Span::styled(clipped(&label, area.width), picker_style(entry.highlighted)),
                Span::styled(
                    clipped(entry.description, description_width),
                    Style::default().fg(Color::DarkGray),
                ),
            ]));
        }
        if show_hint {
            lines.push(Line::from(Span::styled(
                clipped(app.language().text("tui.commandPickerHint"), area.width),
                Style::default().fg(Color::DarkGray),
            )));
        }
        frame.render_widget(Clear, area);
        frame.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn draw_agent_picker(&self, frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
        let entries = app
            .agent_entries()
            .into_iter()
            .map(|(_, label, selected)| (label, selected))
            .collect::<Vec<_>>();
        let visible = usize::from(area.height.saturating_sub(2)).max(1);
        let selected = entries
            .iter()
            .position(|(_, selected)| *selected)
            .unwrap_or(0);
        let start = selected.saturating_sub(visible - 1);
        let mut lines: Vec<Line<'_>> = entries
            .iter()
            .skip(start)
            .take(visible)
            .map(|(label, selected)| {
                Line::from(Span::styled(
                    format!("{} {label}", if *selected { ">" } else { " " }),
                    picker_style(*selected),
                ))
            })
            .collect();
        if lines.is_empty() {
            lines.push(Line::from(app.language().text("tui.agentsEmpty")));
        }
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(lines).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::DarkGray))
                    .title_style(Style::default().add_modifier(Modifier::BOLD))
                    .title(format!(
                        " {} · ↑/↓ · Enter · Esc ",
                        app.language().text("agent.team.title")
                    )),
            ),
            area,
        );
    }

    pub(super) fn draw_session_picker(&self, frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
        let visible = usize::from(area.height.saturating_sub(2)).max(1);
        let mut lines: Vec<Line<'_>> = app
            .session_picker_entries(visible)
            .map(|(label, selected)| {
                Line::from(Span::styled(
                    format!("{} {label}", if selected { ">" } else { " " }),
                    picker_style(selected),
                ))
            })
            .collect();
        if lines.is_empty() {
            lines.push(Line::from(app.language().text("tui.sessionsEmpty")));
        }
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(lines).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::DarkGray))
                    .title_style(Style::default().add_modifier(Modifier::BOLD))
                    .title(format!(
                        " {} · ↑/↓ · Enter · Esc ",
                        app.language().text("tui.sessionsTitle")
                    )),
            ),
            area,
        );
    }

    pub(super) fn draw_model_picker(&self, frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
        let language = app.language();
        let entries = app.model_picker_entries();
        let mut lines: Vec<Line<'_>> = entries
            .iter()
            .map(|(_, label, selected)| {
                Line::from(Span::styled(
                    format!("{} {label}", if *selected { ">" } else { " " }),
                    picker_style(*selected),
                ))
            })
            .collect();
        if lines.is_empty() {
            lines.push(Line::from(language.text("tui.noEnabledModels")));
        }
        let selected = entries
            .iter()
            .position(|(_, _, selected)| *selected)
            .unwrap_or(0);
        let scroll = selected.saturating_sub(area.height.saturating_sub(4) as usize);
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(lines).scroll((scroll as u16, 0)).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::DarkGray))
                    .title_style(Style::default().add_modifier(Modifier::BOLD))
                    .title(format!(
                        " {} · ↑/↓ · Enter · Esc ",
                        app.model_picker_title()
                    )),
            ),
            area,
        );
    }

    pub(super) fn draw_plugin_picker(&self, frame: &mut Frame<'_>, anchor: Rect, app: &TuiApp) {
        let language = app.language();
        if anchor.height == 0 || anchor.width == 0 {
            return;
        }
        let borders = if anchor.height > 2 {
            Borders::ALL
        } else {
            Borders::NONE
        };
        let inner_height = anchor
            .height
            .saturating_sub(if anchor.height > 2 { 2 } else { 0 });
        let entry_height = if inner_height >= 2 { 2 } else { 1 };
        let entries = app.plugin_picker_entries(usize::from(inner_height / entry_height).min(8));
        let content_height = entries
            .len()
            .saturating_mul(usize::from(entry_height))
            .max(1);
        let height =
            u16::try_from(content_height.saturating_add(if anchor.height > 2 { 2 } else { 0 }))
                .unwrap_or(anchor.height)
                .min(anchor.height.max(1));
        let area = Rect {
            x: anchor.x,
            y: anchor
                .y
                .saturating_add(anchor.height.saturating_sub(height)),
            width: anchor.width,
            height,
        };
        let mut lines = Vec::new();
        if entries.is_empty() {
            lines.push(Line::from(Span::styled(
                app.mention_notice()
                    .unwrap_or_else(|| language.text("terminal.noMatches")),
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            for entry in entries {
                let marker = if entry.highlighted { ">" } else { " " };
                let selected = if entry.already_selected {
                    language.text("tui.pluginSelectedMarker")
                } else {
                    ""
                };
                let style = picker_style(entry.highlighted);
                let width = area
                    .width
                    .saturating_sub(if borders == Borders::ALL { 2 } else { 0 });
                lines.push(Line::from(Span::styled(
                    clipped(&format!("{marker} {}{selected}", entry.display_name), width),
                    style,
                )));
                if entry_height == 2 {
                    lines.push(Line::from(Span::styled(
                        clipped(
                            &format!("  {} · {}", entry.short_description, entry.uri),
                            width,
                        ),
                        Style::default().fg(Color::DarkGray),
                    )));
                }
            }
        }
        let title = app
            .plugin_picker_query()
            .filter(|query| !query.is_empty())
            .map(|query| language.format("tui.pluginPickerQueryTitle", &[format!("{}", query)]))
            .unwrap_or_else(|| language.text("tui.pluginPickerTitle").to_string());
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(lines).block(
                Block::default()
                    .borders(borders)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::DarkGray))
                    .title_style(Style::default().add_modifier(Modifier::BOLD))
                    .title(title),
            ),
            area,
        );
    }
}
