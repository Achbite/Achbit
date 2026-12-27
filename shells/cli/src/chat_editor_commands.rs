//! Completion only edits a typed slash prefix. Chat remains the sole command dispatcher.
use crate::{language, terminal_editor::Editor};
use crossterm::event::{KeyCode, KeyEvent};
use unicode_width::UnicodeWidthStr;

// Only include commands handled by CLI chat or its shared conversation input.
const COMMANDS: &[&str] = &[
    "/help",
    "/sessions",
    "/new",
    "/status",
    "/exit",
    "/resume",
    "/fork",
    "/branch",
    "/rename",
    "/move",
    "/delete",
    "/config",
    "/settings",
    "/show",
    "/storage",
    "/model",
    "/connections",
    "/simloop",
    "/fullloop",
    "/plan",
    "/reply",
    "/reassess",
    "/decision",
    "/focus",
    "/attach",
    "/detach",
    "/permissions",
    "/revoke",
    "/cancel",
    "/cancel-plan",
    "/quit",
];

#[derive(Default)]
pub(super) struct CommandMenu {
    candidates: Vec<&'static str>,
    selected: usize,
}

impl CommandMenu {
    pub fn open(&self) -> bool {
        !self.candidates.is_empty()
    }

    pub fn close(&mut self) {
        self.candidates.clear();
        self.selected = 0;
    }

    pub fn update(&mut self, editor: &Editor) {
        self.close();
        let prefix = editor.text();
        if !prefix.starts_with('/')
            || editor.draft.cursor != prefix.len()
            || editor.search_query().is_some()
            || !editor.draft.marks.is_empty()
        {
            return;
        }
        self.candidates.extend(
            COMMANDS
                .iter()
                .copied()
                .filter(|name| name.starts_with(prefix)),
        );
        if self.candidates.as_slice() == [prefix] {
            self.close();
        }
    }

    pub fn key(&mut self, key: KeyEvent, editor: &mut Editor) -> bool {
        let n = self.candidates.len();
        if n == 0 || !key.modifiers.is_empty() {
            return false;
        }
        match key.code {
            KeyCode::Down => self.selected = (self.selected + 1) % n,
            KeyCode::Up => self.selected = (self.selected + n - 1) % n,
            KeyCode::Esc => self.close(),
            KeyCode::Tab => {
                let name = self.candidates[self.selected];
                if name != editor.text() {
                    editor.replace(0..editor.text().len(), name, None);
                }
                self.close();
            }
            _ => return false, // Enter submits exactly what the user typed.
        }
        true
    }

    pub fn rows(&self, width: u16, height: u16) -> Vec<String> {
        // A slash prefix uses a single prompt row until it wraps. Leave room
        // for the editor, and keep the selection visible in a short terminal.
        let available = usize::from(height.saturating_sub(2));
        if self.candidates.is_empty() || available == 0 {
            return vec![];
        }
        let hint = language().text("cli.commandMenuHint");
        let cols = usize::from(width.saturating_sub(1));
        let hint = if hint.width() <= cols {
            hint
        } else {
            "↑↓  Tab  Esc"
        };
        let show_hint = available > 1 && hint.width() <= cols;
        let limit = (available - usize::from(show_hint)).min(5);
        let start = (self.selected + 1).saturating_sub(limit);
        let mut rows = vec![];
        if show_hint {
            rows.push(hint.to_string());
        }
        for (i, name) in self.candidates.iter().enumerate().skip(start).take(limit) {
            let pointer = if i == self.selected { ">" } else { " " };
            rows.push(format!("{pointer} {name}"));
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    #[test]
    fn tab_is_one_undo_step_and_enter_keeps_the_prefix() {
        let mut menu = CommandMenu::default();
        let mut editor = Editor::from("/s");
        menu.update(&editor);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert!(menu.key(key(KeyCode::Down), &mut editor));
        assert!(!menu.key(key(KeyCode::Enter), &mut editor));
        assert_eq!(editor.text(), "/s");
        assert!(menu.key(key(KeyCode::Tab), &mut editor));
        assert_eq!(editor.text(), "/status");
        assert!(menu.rows(80, 24).is_empty());
        editor.undo();
        assert_eq!(editor.text(), "/s");
        menu.update(&editor);
        assert!(menu.key(key(KeyCode::Esc), &mut editor));
        assert!(!menu.key(key(KeyCode::Tab), &mut editor));
        assert_eq!(editor.text(), "/s");
    }

    #[test]
    fn command_candidates_do_not_replace_arguments_or_literal_text() {
        let mut menu = CommandMenu::default();
        for s in [
            " /s",
            "/s ",
            "/s\n",
            "file /s",
            "/help",
            "/no-such",
            "/plan @file",
        ] {
            menu.update(&Editor::from(s));
            assert!(menu.rows(80, 24).is_empty(), "{s:?}");
        }
        let mut editor = Editor::from("/se");
        editor.draft.cursor = 2;
        menu.update(&editor);
        assert!(menu.rows(80, 24).is_empty());
    }

    #[test]
    fn selected_command_stays_in_the_visible_slice() {
        let mut menu = CommandMenu::default();
        let mut editor = Editor::from("/");
        menu.update(&editor);
        assert!(menu.key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &mut editor));
        assert_eq!(menu.rows(20, 3), ["> /quit"]);
        assert_eq!(menu.rows(80, 24).len(), 6);
        assert_eq!(menu.rows(80, 24).last().unwrap(), "> /quit");
        assert!(menu.rows(20, 2).is_empty());
    }
}
