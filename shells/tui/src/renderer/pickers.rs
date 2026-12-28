use super::*;

/// Reserve a heading only when at least one option can stay visible beneath it.
fn choice_capacity(anchor: Rect) -> usize {
    usize::from(anchor.height.saturating_sub(1).max(1))
}

/// Anchor choices to the editor. Clear a gap from the preceding transcript
/// without stretching a frame around the unused rows of a tall terminal.
pub(super) fn choice_area(frame: &mut Frame<'_>, anchor: Rect, title: &str, rows: usize) -> Rect {
    let height = rows.min(choice_capacity(anchor)) as u16;
    let body = Rect::new(anchor.x, anchor.bottom() - height, anchor.width, height);
    let mut area = body;
    area.y = area.y.saturating_sub(2).max(anchor.y);
    area.height = anchor.bottom() - area.y;
    frame.render_widget(Clear, area);
    if body.y > anchor.y {
        let heading = clipped(&format!("  {}", title.trim()), anchor.width);
        frame.render_widget(
            Paragraph::new(heading).style(Style::default().add_modifier(Modifier::BOLD)),
            Rect::new(body.x, body.y - 1, body.width, 1),
        );
    }
    body
}

fn visible_choices(
    entries: Vec<(String, String, bool)>,
    visible: usize,
) -> impl Iterator<Item = (String, bool)> {
    let selected = entries.iter().position(|entry| entry.2).unwrap_or(0);
    let start = selected.saturating_sub(visible - 1);
    entries
        .into_iter()
        .skip(start)
        .take(visible)
        .map(|(_, label, hot)| (label, hot))
}

fn draw_choices(
    frame: &mut Frame<'_>,
    anchor: Rect,
    title: &str,
    empty: &str,
    entries: impl Iterator<Item = (String, bool)>,
) {
    if anchor.is_empty() {
        return;
    }
    let mut lines: Vec<_> = entries
        .map(|(label, selected)| {
            let marker = if selected { ">" } else { " " };
            Line::styled(
                clipped(&format!("{marker} {label}"), anchor.width),
                picker_style(selected),
            )
        })
        .collect();
    if lines.is_empty() {
        lines.push(Line::from(clipped(empty, anchor.width)));
    }
    let area = choice_area(frame, anchor, title, lines.len());
    frame.render_widget(Paragraph::new(lines), area);
}

impl Renderer {
    pub(super) fn draw_command_picker(&self, frame: &mut Frame<'_>, anchor: Rect, app: &TuiApp) {
        if anchor.is_empty() {
            return;
        }
        let entries = app.command_picker_entries(usize::from(anchor.height).min(7));
        let height = entries.len() as u16;
        let area = Rect::new(anchor.x, anchor.bottom() - height, anchor.width, height);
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
        frame.render_widget(Clear, area);
        frame.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn draw_agent_picker(&self, frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
        draw_choices(
            frame,
            area,
            app.language().text("agent.team.title"),
            app.language().text("tui.agentsEmpty"),
            visible_choices(app.agent_entries(), choice_capacity(area)),
        );
    }

    pub(super) fn draw_session_picker(&self, frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
        draw_choices(
            frame,
            area,
            app.language().text("tui.sessionsTitle"),
            app.language().text("tui.sessionsEmpty"),
            app.session_picker_entries(choice_capacity(area)),
        );
    }

    pub(super) fn draw_model_picker(&self, frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
        draw_choices(
            frame,
            area,
            app.model_picker_title(),
            app.language().text("tui.noEnabledModels"),
            visible_choices(app.model_picker_entries(), choice_capacity(area)),
        );
    }

    pub(super) fn draw_plugin_picker(&self, frame: &mut Frame<'_>, anchor: Rect, app: &TuiApp) {
        let language = app.language();
        if anchor.is_empty() {
            return;
        }
        let capacity = choice_capacity(anchor);
        let entry_height = if capacity >= 2 { 2 } else { 1 };
        let entries = app.plugin_picker_entries((capacity / entry_height).min(8));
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
                lines.push(Line::from(Span::styled(
                    clipped(
                        &format!("{marker} {}{selected}", entry.display_name),
                        anchor.width,
                    ),
                    style,
                )));
                if entry_height == 2 {
                    lines.push(Line::from(Span::styled(
                        clipped(
                            &format!("  {} · {}", entry.short_description, entry.uri),
                            anchor.width,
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
        let area = choice_area(frame, anchor, &title, lines.len());
        frame.render_widget(Paragraph::new(lines), area);
    }
}
