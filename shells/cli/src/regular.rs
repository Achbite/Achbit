//! Main-screen adapter. Only the prompt region is erased; committed output remains in scrollback.
use crate::chat_style::{clip, tail, Theme};
#[cfg(test)]
use crate::terminal_editor::Editor;
use crate::{chat_editor::ChatEditor, chat_footer, SessionProjection};
use crossterm::{
    cursor::{MoveTo, MoveToColumn, MoveUp, RestorePosition, SavePosition},
    event::{self, DisableBracketedPaste, EnableBracketedPaste, Event},
    execute, queue,
    terminal::{self, Clear, ClearType},
};
use std::{
    io::{self, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use unicode_width::UnicodeWidthStr;

pub(crate) const PROMPT: &str = "» ";

// Leave the last terminal cell unused to avoid automatic wrapping.
fn prompt(width: u16) -> (&'static str, u16) {
    let usable = width.saturating_sub(1);
    let prefix_width = PROMPT.width() as u16;
    if usable >= prefix_width + 2 {
        (PROMPT, usable - prefix_width)
    } else {
        ("", usable.max(1))
    }
}

// In a reflowing terminal a previously drawn draft row can occupy several rows
// after a resize. Only retrace rows above the real cursor, never the scrollback.
fn rows_to_top(widths: &[usize], cols: u16, height: u16) -> u16 {
    let cols = usize::from(cols.max(1));
    let rows: usize = widths.iter().map(|w| w.div_ceil(cols).max(1)).sum();
    rows.min(usize::from(height.saturating_sub(1))) as u16
}

struct RunningDot {
    terminal_size: (u16, u16),
    y: u16,
    caret: (u16, u16),
}

struct Drawn {
    size: (u16, u16),
    dock_widths_above_cursor: Vec<usize>,
}

// Keep the shell's previous output in normal scrollback. Make room by scrolling
// only the rows that would extend below the terminal, then return to the start.
fn reserve(out: &mut impl Write, rows: u16) -> io::Result<()> {
    if rows > 1 {
        write!(out, "{}", "\n".repeat(usize::from(rows - 1)))?;
        queue!(out, MoveUp(rows - 1))?;
    }
    queue!(out, MoveToColumn(0))
}

pub(crate) fn begin_chat(out: &mut impl Write, height: u16) -> io::Result<()> {
    reserve(out, height)
}

pub struct Regular {
    opened: Instant,
    running_dot: Option<RunningDot>,
    theme: Theme,
    drawn: Option<Drawn>,
    welcome: bool,
    tail: String,
    alive: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Regular {
    pub fn enter(
        welcome: bool,
    ) -> io::Result<(Self, tokio::sync::mpsc::Receiver<io::Result<Event>>)> {
        terminal::enable_raw_mode()?;
        let alive = Arc::new(AtomicBool::new(true));
        let mut view = Self {
            opened: Instant::now(),
            running_dot: None,
            theme: Theme::terminal(),
            drawn: None,
            welcome,
            tail: String::new(),
            alive: alive.clone(),
            worker: None,
        };
        execute!(io::stdout(), EnableBracketedPaste)?;
        // Preserve ordinary newline rendering for existing CLI output while input is raw.
        #[cfg(unix)]
        {
            use std::mem::MaybeUninit;
            let mut term = MaybeUninit::<libc::termios>::uninit();
            if unsafe { libc::tcgetattr(1, term.as_mut_ptr()) } != 0 {
                return Err(io::Error::last_os_error());
            }
            let mut term = unsafe { term.assume_init() };
            term.c_oflag |= libc::OPOST | libc::ONLCR;
            if unsafe { libc::tcsetattr(1, libc::TCSANOW, &term) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        view.worker = Some(thread::Builder::new().name("chat-terminal".into()).spawn(
            move || {
                while alive.load(Ordering::Acquire) {
                    let ev = match event::poll(Duration::from_millis(75)) {
                        Ok(false) => continue,
                        Ok(true) => event::read(),
                        Err(e) => Err(e),
                    };
                    let end = ev.is_err();
                    let mut pending = ev;
                    loop {
                        match tx.try_send(pending) {
                            Ok(()) => break,
                            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => return,
                            Err(tokio::sync::mpsc::error::TrySendError::Full(e)) => {
                                if !alive.load(Ordering::Acquire) {
                                    return;
                                }
                                pending = e;
                                thread::park_timeout(Duration::from_millis(4));
                            }
                        }
                    }
                    if end {
                        break;
                    }
                }
            },
        )?);
        Ok((view, rx))
    }
    pub fn width() -> u16 {
        prompt(terminal::size().unwrap_or((80, 24)).0).1
    }
    // The existing projection poll also drives this one cell. Never move
    // relative to the old draft or overwrite the saved end of the transcript.
    pub fn pulse(&self) -> io::Result<()> {
        if let Some(dot) = &self.running_dot {
            if terminal::size().ok() == Some(dot.terminal_size) {
                execute!(
                    io::stdout().lock(),
                    MoveTo(0, dot.y),
                    crossterm::style::Print(chat_footer::running_dot(self.opened.elapsed())),
                    MoveTo(dot.caret.0, dot.caret.1)
                )?;
            }
        }
        Ok(())
    }

    pub fn hide(&mut self) -> io::Result<()> {
        self.running_dot = None;
        if let Some(drawn) = self.drawn.take() {
            let size = terminal::size().unwrap_or((80, 24));
            let mut out = io::stdout().lock();
            if size != drawn.size {
                // Reflow can move the old draft independently of the saved cursor.
                let row = rows_to_top(&drawn.dock_widths_above_cursor, size.0, size.1);
                if row != 0 {
                    queue!(out, MoveUp(row))?;
                }
                queue!(out, MoveToColumn(0), Clear(ClearType::FromCursorDown))?;
            }
            execute!(
                out,
                RestorePosition,
                MoveToColumn(0),
                Clear(ClearType::FromCursorDown)
            )?;
        }
        Ok(())
    }
    pub fn output(&mut self, delta: &[u8]) -> io::Result<()> {
        if delta.is_empty() {
            return Ok(());
        }
        self.hide()?;
        self.welcome = false;
        // ChatBuffer has already filtered untrusted controls. Preserve local styles.
        self.tail.push_str(&String::from_utf8_lossy(delta));
        if let Some(end) = self.tail.rfind('\n') {
            let rest = self.tail.split_off(end + 1);
            io::stdout().write_all(self.tail.as_bytes())?;
            self.tail = rest;
        }
        Ok(())
    }
    pub fn finish_tail(&mut self) -> io::Result<()> {
        self.welcome = false;
        self.hide()?;
        if !self.tail.is_empty() {
            writeln!(io::stdout(), "{}", self.tail)?;
            self.tail.clear()
        }
        Ok(())
    }
    pub fn draw(
        &mut self,
        chat: &ChatEditor,
        menu: &[String],
        projection: &SessionProjection,
        next: Option<&str>,
        preview: &str,
        confirming: bool,
    ) -> io::Result<()> {
        self.hide()?;
        let mut out = io::stdout().lock();
        let (width, height) = terminal::size().unwrap_or((80, 24));
        let max = usize::from(height.saturating_sub(1).max(1));
        let w = usize::from(width.saturating_sub(1).max(1));
        let (prefix, input_width) = prompt(width);
        let e = &chat.editor;
        let layout = e.layout(input_width);
        let visible = layout.rows.len().min(max.min(4));
        let start = (layout.cursor.0 + 1).saturating_sub(visible);
        let idle = e.text().is_empty()
            && menu.is_empty()
            && chat.notice.is_empty()
            && e.search_query().is_none()
            && !confirming
            && !prefix.is_empty();
        let commands = chat.commands_open();
        let mut above = vec![];
        // Treat the opening card as a temporary overlay, never as history.
        if self.welcome && idle && preview.is_empty() && projection.run.is_none() {
            above.extend(
                self.theme
                    .welcome(projection, w, height)
                    .into_iter()
                    .map(|line| (line, 0)),
            );
        }
        if !preview.is_empty() {
            let limit = max.min(12);
            let room = w.saturating_sub(2);
            let last = tail(preview, limit * room);
            let rows = crate::terminal_editor::wrapped_lines(&last, room as u16);
            for (i, row) in rows
                .iter()
                .enumerate()
                .skip(rows.len().saturating_sub(limit))
            {
                let bullet = if i == 0 { "• " } else { "  " };
                above.push((
                    format!("{}{row}", self.theme.subtle(bullet)),
                    2 + row.width(),
                ));
            }
        }
        if !self.tail.is_empty() {
            let row = tail(&self.tail.replace('\t', "    "), w);
            above.push((row.clone(), row.width()));
        }
        // The live text belongs to the transcript. Only the activity and
        // editor rows below it are anchored to the bottom of the screen.
        let transcript_rows = above.len();
        let mut pulse_line = None;
        if let Some(activity) =
            chat_footer::activity(projection, w, idle, self.theme.color, self.opened.elapsed())
        {
            if activity.pulse {
                pulse_line = Some(above.len());
            }
            above.push((activity.text, activity.width));
        }
        if !chat.notice.is_empty() {
            let notice = clip(&chat.notice, w);
            above.push((notice.clone(), notice.width()));
        }
        if let Some(q) = e.search_query() {
            let query = clip(&format!("Ctrl+R: {q}"), w);
            above.push((query.clone(), query.width()));
        }
        for entry in menu {
            let row = clip(entry, w);
            above.push((self.theme.menu(&row, commands), row.width()));
        }

        // Prioritise the cursor, choices and current run on short terminals.
        let padded = height >= 14 && self.theme.color && visible + menu.len() + 5 <= max;
        let context = !confirming && height >= 10 && visible + menu.len() + 2 <= max;
        let hint = if commands {
            let hint = crate::language().text("cli.commandMenuHint");
            if hint.width() + 2 <= w {
                hint
            } else {
                "↑↓   Tab   Esc"
            }
        } else if idle && height >= 7 {
            [
                crate::language().text("cli.sessionHint"),
                "/help   /sessions",
                "/help",
            ]
            .into_iter()
            .find(|s| s.width() + 2 <= w)
            .unwrap_or("")
        } else {
            ""
        };
        let mut reserved = visible + 2 * usize::from(padded) + usize::from(context);
        let show_hint =
            !hint.is_empty() && hint.width() + 2 <= w && reserved + menu.len() + 2 <= max;
        let footer_row =
            show_hint || (height >= 14 && !confirming && reserved + menu.len() + 2 <= max);
        reserved += usize::from(footer_row);
        let skip = above.len().saturating_sub(max.saturating_sub(reserved));
        let (mut lines, mut widths): (Vec<_>, Vec<_>) = above.into_iter().skip(skip).unzip();
        let split = transcript_rows.saturating_sub(skip);
        if padded {
            lines.push(self.theme.band("", "", true, false));
            widths.push(0);
        }
        let row = lines.len() + layout.cursor.0 - start;
        let indent = " ".repeat(prefix.width());
        let placeholder = crate::language().text("tui.welcome.prompt");
        for (i, s) in layout.rows.iter().skip(start).take(visible).enumerate() {
            let margin = if i == 0 { prefix } else { &indent };
            let content =
                if idle && self.theme.color && placeholder.width() <= usize::from(input_width) {
                    placeholder.to_string()
                } else {
                    clip(s, usize::from(input_width))
                };
            if lines.len() < row {
                widths.push(prefix.width() + content.width());
            }
            lines.push(self.theme.band(margin, &content, true, idle));
        }
        if padded {
            lines.push(self.theme.band("", "", true, false));
        }
        if context {
            // A long footer below the cursor can also reflow the active input
            // when resizing. Keep the drafting footer within the smallest layout.
            let context_width = if e.text().is_empty() || commands {
                w
            } else {
                w.min(32)
            };
            lines.push(format!(
                "  {}",
                chat_footer::context(
                    projection,
                    next,
                    context_width.saturating_sub(2),
                    self.theme.color
                )
            ));
        }
        if show_hint {
            lines.push(format!("  {}", self.theme.subtle(hint)));
        } else if footer_row {
            lines.push(String::new());
        }

        // Save the insertion point *after* making space. A long answer scrolls
        // naturally, while short replies remain immediately under the question.
        let newline = if cfg!(unix) { "\n" } else { "\r\n" };
        reserve(&mut out, lines.len() as u16)?;
        queue!(out, SavePosition)?;
        if split > 0 {
            write!(out, "{}", lines[..split].join(newline))?;
        }
        let dock_y = height.saturating_sub((lines.len() - split) as u16);
        queue!(out, MoveTo(0, dock_y))?;
        write!(out, "{}", lines[split..].join(newline))?;
        let caret = (
            (prefix.width() + layout.cursor.1).min(w) as u16,
            dock_y + (row - split) as u16,
        );
        execute!(out, MoveTo(caret.0, caret.1))?;
        self.running_dot = pulse_line
            .filter(|&line| line >= skip)
            .map(|line| RunningDot {
                terminal_size: (width, height),
                y: dock_y + (line - skip - split) as u16,
                caret,
            });
        self.drawn = Some(Drawn {
            size: (width, height),
            dock_widths_above_cursor: widths.split_off(split),
        });
        Ok(())
    }
}
impl Drop for Regular {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        if let Some(j) = self.worker.take() {
            j.thread().unpark();
            let _ = j.join();
        }
        let _ = self.finish_tail();
        let _ = execute!(io::stdout(), DisableBracketedPaste);
        let _ = terminal::disable_raw_mode();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redraw_accounts_for_rewrapped_draft_lines_without_crossing_the_top() {
        assert_eq!(rows_to_top(&[47, 47, 12], 48, 16), 3);
        assert_eq!(rows_to_top(&[47, 47, 12], 32, 10), 5);
        assert_eq!(rows_to_top(&[0, 32], 32, 10), 2);
        assert_eq!(rows_to_top(&[119, 119], 10, 4), 3);
        assert_eq!(rows_to_top(&[119], 0, 0), 0);
    }

    #[test]
    fn prompt_and_input_fit_the_same_terminal_width() {
        assert_eq!(prompt(80), ("» ", 77));
        assert_eq!(prompt(10), ("» ", 7));
        assert_eq!(prompt(5), ("» ", 2));
        assert_eq!(prompt(4), ("", 3));
        assert_eq!(prompt(0), ("", 1));
        let wrapped = Editor::from("中文").layout(prompt(6).1);
        assert_eq!(wrapped.rows, ["中", "文"]);
        assert_eq!(wrapped.cursor, (1, 2));
        let single = Editor::from("中文").layout(prompt(8).1);
        assert_eq!(single.rows, ["中文"]);
        assert_eq!(single.cursor, (0, 4));
    }
}
