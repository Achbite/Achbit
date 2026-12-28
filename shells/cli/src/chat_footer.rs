//! Single-row chat metadata. Measure terminal cells before applying any styling.
use crate::{chat_style, language, SessionProjection};
use crossterm::style::{Color, Stylize};
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

pub(super) fn directory(p: &SessionProjection) -> &str {
    // The Host appends a private directory index on the first message.
    // The projection orders the session's base bindings before those indexes.
    p.workspace_bindings
        .iter()
        .chain(&p.session_directory_indexes)
        .map(|binding| binding.display_name.trim())
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| language().text("tui.welcome.unbound"))
}

fn single_line(value: &str) -> String {
    value.trim().replace(char::is_control, " ")
}

fn shorten(value: &str, cols: usize) -> String {
    if cols == 0 {
        return String::new();
    }
    if value.width() <= cols {
        return value.to_owned();
    }
    format!("{}…", chat_style::clip(value, cols - 1))
}

pub(super) fn context(
    p: &SessionProjection,
    next: Option<&str>,
    cols: usize,
    color: bool,
) -> String {
    let lang = language();
    let model = if let Some(next) = next.filter(|s| !s.trim().is_empty()) {
        lang.format("cli.footer.next", &[single_line(next)])
    } else {
        let current = p.run.as_ref().map(|run| run.profile_id.as_str());
        let configured = p.model_settings.as_ref().map(|s| s.profile_id.as_str());
        let profile = if chat_style::activity(p).is_some() {
            current.or(configured)
        } else {
            configured.or(current)
        };
        single_line(
            profile
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| lang.text("agent.profile.followDefault")),
        )
    };
    // Preserve the folder name when a long model and path compete for space.
    let dir = single_line(directory(p));
    let budget = cols.saturating_sub(3);
    let model_cols = if cols < 12 {
        cols
    } else {
        budget - dir.width().min(budget / 2)
    };
    let model = shorten(&model, model_cols);
    let mut left = cols.saturating_sub(model.width());
    let mut details = String::new();
    if cols >= 12 {
        let path = chat_style::tail(&dir, left.saturating_sub(3));
        left = left.saturating_sub(3 + path.width());
        details.push_str(" · ");
        details.push_str(&path);
    }
    let title = single_line(&p.display.creation_title);
    if left >= 7 && !title.is_empty() && title != dir {
        let title = shorten(&title, left - 3);
        details.push_str(" · ");
        details.push_str(&title);
    }
    model + &chat_style::Theme { color }.subtle(&details)
}

// Use a monotonic clock so that input and streamed text don't reset the pulse.
pub(super) fn running_dot(elapsed: Duration) -> String {
    let phase = (elapsed.as_millis() % 1800) as f32 * std::f32::consts::TAU / 1800.;
    let light = (1. - phase.cos()) * 0.5;
    "•"
        .with(Color::Rgb {
            r: 102 + (142. * light).round() as u8,
            g: 98 + (131. * light).round() as u8,
            b: 144 + (111. * light).round() as u8,
        })
        .bold()
        .to_string()
}

pub(super) struct Activity {
    pub text: String,
    pub width: usize,
    pub pulse: bool,
}

pub(super) fn activity(
    p: &SessionProjection,
    cols: usize,
    esc: bool,
    color: bool,
    elapsed: Duration,
) -> Option<Activity> {
    let label = chat_style::activity(p)?;
    if cols == 0 {
        return None;
    }
    let theme = chat_style::Theme { color };
    let show_marker = cols >= label.width() + 2;
    let pulse = show_marker && color && p.run.as_ref()?.status == "running";
    let (mut row, mut width) = if pulse {
        (
            format!("{} {}", running_dot(elapsed), theme.subtle(label)),
            label.width() + 2,
        )
    } else if show_marker {
        (theme.subtle(&format!("• {label}")), label.width() + 2)
    } else {
        let text = chat_style::clip(label, cols);
        (theme.subtle(&text), text.width())
    };
    // The Session reports a total duration only once the run has settled.
    if esc && p.run.as_ref()?.status == "running" {
        let hint = language().text("cli.footer.interrupt");
        if width + hint.width() <= cols {
            width += hint.width();
            row.push_str(&theme.subtle(hint));
        }
    }
    Some(Activity {
        text: row,
        width,
        pulse,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation_input::fixtures::projection_value;
    use serde_json::json;

    #[test]
    fn cli_tone_keeps_the_model_plain_and_groups_secondary_metadata() {
        let mut value = projection_value();
        value["display"]["creationTitle"] = json!("方案");
        value["workspaceBindings"] = json!([{"workspaceId":"project","displayName":"项目"}]);
        value["run"]["profileId"] = json!("model-a");
        let p: SessionProjection = serde_json::from_value(value).unwrap();
        assert_eq!(
            context(&p, None, 80, true),
            "model-a\x1b[38;5;247m · 项目 · 方案\x1b[0m"
        );
        assert_eq!(context(&p, None, 80, false), "model-a · 项目 · 方案");
        assert_eq!(context(&p, None, 8, true), "model-a");
    }

    #[test]
    fn footer_preserves_the_project_and_keeps_control_codes_out_of_the_terminal() {
        let mut value = projection_value();
        value["display"]["creationTitle"] = json!("测试\n标题");
        let project = json!({"workspaceId":"project","displayName":"项目/Cafe\u{301}"});
        let managed = json!({"workspaceId":"session","displayName":"managed"});
        value["workspaceBindings"] = json!([project, managed]);
        value["sessionDirectoryIndexes"] = json!([managed]);
        value["modelSettings"] = json!({"profileId":"default"});
        value["run"]["profileId"] = json!("model-a");
        let mut p: SessionProjection = serde_json::from_value(value).unwrap();
        assert_eq!(
            context(&p, None, 80, false),
            "model-a · 项目/Cafe\u{301} · 测试 标题"
        );
        p.run.as_mut().unwrap().status = "completed".into();
        assert!(context(&p, None, 80, false).starts_with("default · "));
        let next = Some("model-b\x1b[2J");
        for cols in [0, 1, 8, 13, 21, 31, 47, 79, 99, 119, 159] {
            let row = context(&p, next, cols, false);
            assert!(
                row.width() <= cols && !row.contains(char::is_control),
                "{row:?}"
            );
            let colored = context(&p, next, cols, true);
            assert!(!colored.contains("\x1b[2J") && !colored.contains('\n'));
        }
        let row = context(&p, next, 80, false);
        assert!(row.contains("model-b") && !row.contains("default"));
    }

    #[test]
    fn only_the_visible_colored_running_dot_pulses() {
        let mut p: SessionProjection = serde_json::from_value(projection_value()).unwrap();
        p.run.as_mut().unwrap().status = "running".into();
        let at = |ms| activity(&p, 80, true, true, Duration::from_millis(ms)).unwrap();
        assert!(at(0).pulse);
        assert_ne!(at(0).text, at(900).text);
        assert_eq!(at(0).text, at(1800).text);
        assert_eq!(at(0).width, at(900).width);
        assert!(!activity(&p, 2, true, true, Duration::ZERO).unwrap().pulse);
        for state in ["waiting", "releasing"] {
            p.run.as_mut().unwrap().status = state.into();
            assert!(!activity(&p, 80, true, true, Duration::ZERO).unwrap().pulse);
        }
    }

    #[test]
    fn only_a_cancellable_running_turn_advertises_escape() {
        let mut p: SessionProjection = serde_json::from_value(projection_value()).unwrap();
        assert!(!activity(&p, 80, true, false, Duration::ZERO)
            .unwrap()
            .text
            .contains("Esc"));
        p.run.as_mut().unwrap().status = "running".into();
        assert!(activity(&p, 80, true, false, Duration::ZERO)
            .unwrap()
            .text
            .contains("Esc"));
        assert!(!activity(&p, 80, false, false, Duration::ZERO)
            .unwrap()
            .text
            .contains("Esc"));
        for cols in [1, 8, 12, 20, 31, 47, 79, 119] {
            let Activity {
                text: line,
                width,
                pulse,
            } = activity(&p, cols, true, false, Duration::ZERO).unwrap();
            assert!(!pulse);
            assert_eq!(line.width(), width);
            assert!(width <= cols && !line.contains(char::is_control));
            assert_eq!(
                activity(&p, cols, true, true, Duration::ZERO)
                    .unwrap()
                    .width,
                width
            );
        }
        p.run.as_mut().unwrap().status = "completed".into();
        assert!(activity(&p, 80, true, false, Duration::ZERO).is_none());
    }
}
