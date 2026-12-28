//! Only for interactive chat. Commands, redirected output and /show keep their full records.
use crate::{
    language,
    terminal_brand::{Stroke, AC_MARK},
    SessionProjection,
};
use achbit_kernel_client::{InteractionProjection, ProjectionMessage};
use crossterm::style::{Color, Stylize};
use std::io::{self, Write};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(super) const SECONDARY: &str = "38;5;247";

#[derive(Clone, Copy)]
pub(super) struct Theme {
    pub color: bool,
}

impl Theme {
    pub fn terminal() -> Self {
        Self {
            color: !std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()),
        }
    }

    pub fn subtle(self, text: &str) -> String {
        if self.color && !text.is_empty() {
            format!("\x1b[{SECONDARY}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }

    pub fn accent(self, text: &str) -> String {
        if self.color {
            text.cyan().bold().to_string()
        } else {
            text.to_owned()
        }
    }

    fn brand(self, row: &'static str) -> String {
        if !self.color {
            return row.to_owned();
        }
        let ink = Color::Rgb {
            r: 219,
            g: 180,
            b: 156,
        };
        crate::terminal_brand::mark_cells(row)
            .map(|(cell, stroke)| {
                let glyph = cell.with(ink);
                match stroke {
                    Stroke::Normal => glyph,
                    Stroke::Solid => glyph.on(ink),
                    Stroke::Inverse => glyph.reverse(),
                }
                .to_string()
            })
            .collect()
    }

    pub fn welcome(self, projection: &SessionProjection, cols: usize, height: u16) -> Vec<String> {
        let mut rows = Vec::new();
        let spacious = height >= 9 && cols >= 30;
        let name = clip(if cols >= 10 { "Achbit CLI" } else { "AC" }, cols);
        let version = concat!(" v", env!("CARGO_PKG_VERSION"));
        let room = if spacious {
            rows.push(String::new());
            cols - AC_MARK[0].width() - 4
        } else {
            cols
        };
        let margin = |i: usize| {
            if spacious {
                format!(" {}   ", self.brand(AC_MARK[i]))
            } else {
                String::new()
            }
        };
        let mut title = margin(0);
        title.push_str(&if self.color {
            name.as_str().bold().to_string()
        } else {
            name.clone()
        });
        if name.width() + version.width() <= room {
            title.push_str(&self.subtle(version));
        }
        rows.push(title);
        if height >= 5 {
            let mut path = margin(1);
            let directory = crate::chat_footer::directory(projection);
            let label = language().text("tui.welcome.workspace");
            let label_width = label.width() + 2;
            let remaining = if label_width + 12 <= room
                && directory != language().text("tui.welcome.unbound")
            {
                path.push_str(&format!("{}  ", self.subtle(label)));
                room - label_width
            } else {
                room
            };
            path.push_str(&tail(&directory.replace(char::is_control, " "), remaining));
            rows.push(path);
        }
        if height >= 17 && cols >= 44 {
            rows.push(String::new());
            rows.push(format!(
                "  {}",
                self.subtle(language().text("cli.welcome.commands"))
            ));
            rows.push(String::new());
            for (name, label) in [
                ("/sessions", "tui.command.sessions"),
                ("/model", "cli.command.model"),
                ("/status", "cli.command.status"),
                ("/help", "tui.command.help"),
            ] {
                rows.push(format!(
                    "  {name:<11}{}",
                    self.subtle(&clip(language().text(label), cols - 13))
                ));
            }
        }
        rows
    }
}

// Measure the visible text before styling. Keep the filename or growing stream end intact.
pub(super) fn tail(text: &str, cols: usize) -> String {
    if cols == 0 {
        return String::new();
    }
    let mut used = 0;
    let mut start = text.len();
    for (i, part) in text.grapheme_indices(true).rev() {
        used += part.width();
        if used > cols || (used == cols && i != 0) {
            return format!("…{}", &text[start..]);
        }
        start = i;
    }
    text.to_owned()
}

pub(super) fn clip(text: &str, cols: usize) -> String {
    let mut used = 0;
    text.graphemes(true)
        .filter(|g| !g.chars().any(char::is_control))
        .take_while(|g| {
            used += g.width();
            used <= cols
        })
        .collect()
}

pub(super) fn activity(projection: &SessionProjection) -> Option<&'static str> {
    let key = match projection.run.as_ref()?.status.as_str() {
        "running" => "agent.run.status.running",
        "waiting" => "agent.run.status.waiting",
        "releasing" => "agent.run.status.releasing",
        _ => return None,
    };
    Some(language().text(key))
}

/// Raw run IDs and the full cache report remain available via /status and /show.
pub(super) fn summary(out: &mut impl Transcript, projection: &SessionProjection) -> io::Result<()> {
    let Some(run) = &projection.run else {
        return Ok(());
    };
    let lang = language();
    let status = match run.status.as_str() {
        "completed" => lang.text("agent.run.status.completed"),
        "failed" => lang.text("agent.run.status.failed"),
        "cancelled" => lang.text("agent.run.status.cancelled"),
        "releaseFailed" => lang.text("agent.run.status.releaseFailed"),
        "indeterminate" => lang.text("agent.run.status.indeterminate"),
        other => other,
    };
    let cols = usize::from(
        crossterm::terminal::size()
            .unwrap_or((80, 24))
            .0
            .saturating_sub(1),
    );
    let usage = &projection.token_usage;
    let cols = cols.saturating_sub(2 * usize::from(out.screen().is_some()));
    let mut line = clip(status, cols);
    if let Some(ms) = projection
        .run_timings
        .iter()
        .find(|t| t.run_id == run.run_id)
        .and_then(|t| t.total_ms)
    {
        let elapsed = format!(" · {:.1}s", ms / 1000.0);
        if line.width() + elapsed.width() <= cols {
            line.push_str(&elapsed);
        }
    }
    if usage.input_tokens > 0 || usage.output_tokens > 0 {
        let tokens = format!(
            " · {}{}{}{}",
            lang.text("tui.usageInput"),
            usage.input_tokens,
            lang.text("tui.usageOutput"),
            usage.output_tokens
        );
        if line.width() + tokens.width() <= cols {
            line.push_str(&tokens);
        }
    }
    if let Some(screen) = out.screen() {
        writeln!(screen.bytes, "  {}\n", screen.theme.subtle(&line))
    } else {
        writeln!(out, "{line}\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn welcome_mark_keeps_its_plain_text_without_color() {
        let plain = Theme { color: false };
        for row in AC_MARK {
            assert_eq!(plain.brand(row), row);
            assert_eq!(row.width(), 9);
        }
    }

    #[test]
    fn colored_welcome_joins_the_stems_without_changing_the_letter_spacing() {
        let theme = Theme { color: true };
        let rows = AC_MARK.map(|row| {
            let text: String = theme
                .brand(row)
                .chars()
                .filter(|ch| matches!(ch, '▄' | '▀' | '█' | ' ' | '\u{332}'))
                .collect();
            assert_eq!(text.width(), 9);
            text
        });
        assert_eq!(rows, ["▄\u{332}▀▀▄\u{332} ▄\u{332}▀▀▀", "█▀▀█ ▄\u{332}▄▄▄"]);
    }

    #[test]
    fn clipping_uses_cells_and_preserves_combining_marks() {
        assert_eq!(clip("中e\u{301}文", 3), "中e\u{301}");
        assert_eq!(tail("old/中e\u{301}", 4), "…中e\u{301}");
        assert_eq!(tail("中/目录", 4), "…录");
        assert_eq!(tail("中文", 4), "中文");
        assert_eq!(tail("中文", 0), "");
        assert_eq!(clip("a\tb\x1b", 4), "ab");
    }
}

/// Only the interactive terminal accepts locally generated styling. Plain
/// commands and redirected output retain their original byte stream.
pub(crate) trait Transcript: Write {
    fn screen(&mut self) -> Option<&mut ChatBuffer> {
        None
    }
}
impl Transcript for Vec<u8> {}
impl Transcript for io::Stdout {}
impl Transcript for io::StdoutLock<'_> {}

pub(crate) struct ChatBuffer {
    pub bytes: Vec<u8>,
    rich: bool,
    cols: usize,
    padded: bool,
    theme: Theme,
}

impl ChatBuffer {
    pub fn new(rich: bool) -> Self {
        let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
        Self {
            bytes: Vec::new(),
            rich,
            cols: usize::from(cols.saturating_sub(1).max(1)),
            padded: rows >= 14,
            theme: Theme::terminal(),
        }
    }

    pub fn assistant(&mut self, text: &str) -> io::Result<()> {
        let message = crate::chat_markdown::render(text, self.cols, true, self.theme.color);
        writeln!(self.bytes, "{message}\n")
    }

    pub fn user(
        &mut self,
        message: &ProjectionMessage,
        interactions: &[InteractionProjection],
    ) -> io::Result<()> {
        let origin = message.branch_origin.as_ref();
        let reply = message.reply_to_interaction.as_ref();
        let question = origin
            .and_then(|o| o.question.as_deref())
            .or_else(|| reply.map(|r| r.prompt.as_str()));
        // Stored choices are scoped to one question. Forks keep their own snapshot.
        let answer = origin
            .and_then(|o| o.choice.as_deref())
            .or_else(|| {
                let reply = reply?;
                let question = interactions
                    .iter()
                    .find(|i| i.interaction_id == reply.interaction_id)?;
                question
                    .options
                    .as_ref()?
                    .iter()
                    .find(|o| o.id == message.content)
                    .map(|o| o.label.as_str())
            })
            .unwrap_or_else(|| message.display_text());
        let padding = self.padded && self.theme.color;
        if padding {
            writeln!(self.bytes, "{}", self.theme.band("", "", false, false))?;
        }
        let room = self.cols.saturating_sub(2) as u16;
        if let Some(prompt) = question {
            let quote = format!("Re: {}", prompt.replace("\r\n", "\n"));
            for (i, line) in crate::terminal_editor::wrapped_lines(&quote, room)
                .iter()
                .enumerate()
            {
                let mark = if i == 0 { "↪ " } else { "  " };
                let text = if self.theme.color {
                    format!("\x1b[38;2;151;183;217m{line}")
                } else {
                    line.clone()
                };
                writeln!(self.bytes, "{}", self.theme.band(mark, &text, false, false))?;
            }
            writeln!(self.bytes, "{}", self.theme.band("", "", false, false))?;
        }
        let rows = crate::terminal_editor::wrapped_lines(&answer.replace("\r\n", "\n"), room);
        for (i, row) in rows.iter().enumerate() {
            let margin = if i == 0 && question.is_none() {
                "› "
            } else {
                "  "
            };
            let title = row.trim_start_matches('#');
            if self.theme.color
                && title.starts_with(' ')
                && (1..=6).contains(&(row.len() - title.len()))
            {
                writeln!(
                    self.bytes,
                    "{}",
                    self.theme
                        .band(margin, &format!("\x1b[1m{row}"), false, false)
                )?;
            } else {
                writeln!(self.bytes, "{}", self.theme.band(margin, row, false, false))?;
            }
        }
        if padding {
            writeln!(self.bytes, "{}", self.theme.band("", "", false, false))?;
        }
        writeln!(self.bytes)
    }
}

impl Write for ChatBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if !self.rich {
            return self.bytes.write(bytes);
        }
        for c in String::from_utf8_lossy(bytes).chars() {
            if !c.is_control() || matches!(c, '\n' | '\t') {
                self.bytes
                    .extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            }
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Transcript for ChatBuffer {
    fn screen(&mut self) -> Option<&mut ChatBuffer> {
        self.rich.then_some(self)
    }
}

impl Theme {
    // Erase to the end with the selected background. Padding with spaces would
    // create extra wrapped lines when the terminal reflows on resize.
    pub fn band(self, prefix: &str, text: &str, editor: bool, placeholder: bool) -> String {
        if !self.color {
            return format!("{prefix}{text}");
        }
        let (bg, mark) = if editor {
            ("59;64;75", "173;196;222")
        } else {
            ("67;71;81", "179;182;189")
        };
        let fg = if placeholder {
            "175;178;188"
        } else {
            "238;240;245"
        };
        format!("\x1b[48;2;{bg}m\x1b[38;2;{mark}m{prefix}\x1b[38;2;{fg}m{text}\x1b[K\x1b[0m")
    }

    pub fn menu(self, line: &str, commands: bool) -> String {
        if !self.color {
            return line.into();
        }
        if !commands {
            return if line.starts_with("> ") {
                self.accent(line)
            } else {
                line.into()
            };
        }
        if let Some(rest) = line.strip_prefix("> ") {
            return format!("\x1b[48;2;103;170;250;38;2;15;23;37m› {rest}\x1b[K\x1b[0m");
        }
        if let Some((name, desc)) = line.strip_prefix("  ").and_then(|s| s.split_once(' ')) {
            return format!("  {name} {}", self.subtle(desc));
        }
        line.into()
    }
}
