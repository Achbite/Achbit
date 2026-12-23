//! Main-screen adapter. Only the prompt region is erased; committed output remains in scrollback.
use crate::terminal_editor::Editor;
use crossterm::{
    cursor::{MoveToColumn, MoveUp},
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
    time::Duration,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
// Leave the last terminal cell unused to avoid automatic wrapping.
fn prompt(width: u16) -> (&'static str, u16) {
    let prefix = if width > 10 { "achbit> " } else { "" };
    (prefix, width.saturating_sub(prefix.len() as u16 + 1).max(1))
}

pub struct Regular {
    row: Option<u16>,
    tail: String,
    alive: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Regular {
    pub fn enter() -> io::Result<(Self, tokio::sync::mpsc::Receiver<io::Result<Event>>)> {
        terminal::enable_raw_mode()?;
        let alive = Arc::new(AtomicBool::new(true));
        let mut view = Self {
            row: None,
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
    pub fn hide(&mut self) -> io::Result<()> {
        if let Some(row) = self.row.take() {
            let mut out = io::stdout().lock();
            queue!(out, MoveToColumn(0))?;
            if row != 0 {
                queue!(out, MoveUp(row))?
            }
            execute!(out, Clear(ClearType::FromCursorDown))?
        }
        Ok(())
    }
    pub fn output(&mut self, delta: &[u8]) -> io::Result<()> {
        if delta.is_empty() {
            return Ok(());
        }
        self.hide()?;
        self.tail.extend(
            String::from_utf8_lossy(delta)
                .chars()
                .filter(|c| !c.is_control() || matches!(c, '\n' | '\t')),
        );
        if let Some(end) = self.tail.rfind('\n') {
            let rest = self.tail.split_off(end + 1);
            io::stdout().write_all(self.tail.as_bytes())?;
            self.tail = rest;
        }
        Ok(())
    }
    pub fn finish_tail(&mut self) -> io::Result<()> {
        self.hide()?;
        if !self.tail.is_empty() {
            writeln!(io::stdout(), "{}", self.tail)?;
            self.tail.clear()
        }
        Ok(())
    }
    pub fn draw(&mut self, e: &Editor, menu: &[String], notice: &str) -> io::Result<()> {
        self.hide()?;
        let mut out = io::stdout().lock();
        let (width, height) = terminal::size().unwrap_or((80, 24));
        let max = usize::from(height.saturating_sub(1).max(1));
        let w = usize::from(width.saturating_sub(1).max(1));
        let (prefix, input_width) = prompt(width);
        let layout = e.layout(input_width);
        let visible = layout.rows.len().min(max.min(4));
        let start = (layout.cursor.0 + 1).saturating_sub(visible);
        let mut above = vec![];
        if !self.tail.is_empty() {
            // Show the growing end of a long uncommitted line. Commit its full text on newline.
            let mut used = 0;
            let start = self
                .tail
                .grapheme_indices(true)
                .rev()
                .take_while(|(_, g)| {
                    used += g.width();
                    used <= w.saturating_sub(1)
                })
                .last()
                .map_or(self.tail.len(), |(i, _)| i);
            above.push(if start == 0 {
                self.tail.clone()
            } else {
                format!("…{}", &self.tail[start..])
            });
        }
        if !notice.is_empty() {
            above.push(clip(notice, w))
        }
        if let Some(q) = e.search_query() {
            above.push(clip(&format!("Ctrl+R: {q}"), w))
        }
        above.extend(menu.iter().map(|s| clip(s, w)));
        let budget = max.saturating_sub(visible);
        let skip = above.len().saturating_sub(budget);
        let mut lines: Vec<String> = above.into_iter().skip(skip).collect();
        let row = lines.len() + layout.cursor.0 - start;
        for (i, s) in layout.rows.iter().skip(start).take(visible).enumerate() {
            lines.push(format!(
                "{}{}",
                if i == 0 {
                    prefix
                } else if prefix.is_empty() {
                    ""
                } else {
                    "        "
                },
                s
            ))
        }
        write!(
            out,
            "{}",
            lines.join(if cfg!(unix) { "\n" } else { "\r\n" })
        )?;
        let up = lines.len().saturating_sub(row + 1) as u16;
        if up > 0 {
            queue!(out, MoveUp(up))?
        }
        queue!(
            out,
            MoveToColumn((prefix.len() + layout.cursor.1).min(w) as u16)
        )?;
        out.flush()?;
        self.row = Some(row as u16);
        Ok(())
    }
}
fn clip(s: &str, w: usize) -> String {
    let mut out = String::new();
    let mut col = 0;
    for g in s.graphemes(true) {
        if g.chars().any(char::is_control) {
            continue;
        }
        if col + g.width() > w {
            break;
        }
        col += g.width();
        out.push_str(g)
    }
    out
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
    fn prompt_and_input_fit_the_same_terminal_width() {
        assert_eq!(prompt(80), ("achbit> ", 71));
        assert_eq!(prompt(10), ("", 9));
        assert_eq!(prompt(0), ("", 1));
        assert_eq!(Editor::from("中文").layout(prompt(12).1).rows.len(), 2);
    }
}
