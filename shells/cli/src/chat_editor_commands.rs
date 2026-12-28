//! Completion only edits a typed slash prefix. Chat remains the sole command dispatcher.
use crate::{chat_style::clip, i18n::Language, terminal_editor::Editor};
use crossterm::event::{KeyCode, KeyEvent};
use unicode_width::UnicodeWidthStr;

// Only include commands handled by CLI chat or its shared conversation input.
const COMMANDS: &[(&str, &str)] = &[
    ("/help", "tui.command.help"),
    ("/sessions", "tui.command.sessions"),
    ("/new", "tui.command.new"),
    ("/status", "cli.command.status"),
    ("/exit", "cli.command.exit"),
    ("/resume", "tui.command.resume"),
    ("/fork", "tui.command.branch"),
    ("/branch", "tui.command.branch"),
    ("/rename", "cli.command.rename"),
    ("/move", "cli.command.move"),
    ("/delete", "cli.command.delete"),
    ("/config", "cli.command.settings"),
    ("/settings", "cli.command.settings"),
    ("/show", "tui.command.show"),
    ("/storage", "tui.command.storage"),
    ("/model", "cli.command.model"),
    ("/connections", "cli.command.connections"),
    ("/simloop", "tui.command.simloop"),
    ("/fullloop", "tui.command.fullloop"),
    ("/plan", "tui.command.plan"),
    ("/reply", "tui.command.reply"),
    ("/reassess", "agent.approval.reassess"),
    ("/decision", "tui.command.decision"),
    ("/focus", "tui.command.focus"),
    ("/attach", "tui.command.attach"),
    ("/detach", "tui.command.detach"),
    ("/permissions", "tui.command.permissions"),
    ("/revoke", "tui.command.revoke"),
    ("/cancel", "tui.command.cancel"),
    ("/cancel-plan", "tui.command.cancelPlan"),
    ("/quit", "cli.command.exit"),
];

#[derive(Default)]
pub(super) struct CommandMenu {
    candidates: Vec<(&'static str, &'static str)>,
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
                .filter(|(name, _)| name.starts_with(prefix)),
        );
        if matches!(self.candidates.as_slice(), [(name, _)] if *name == prefix) {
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
                let name = self.candidates[self.selected].0;
                if name != editor.text() {
                    editor.replace(0..editor.text().len(), name, None);
                }
                self.close();
            }
            _ => return false, // Enter submits exactly what the user typed.
        }
        true
    }

    // Use the same compact six-row list as mentions if only names fit.
    fn rows(&self, width: u16, height: u16) -> Vec<String> {
        self.render(width, height.saturating_sub(2).min(6), None)
    }

    pub fn described_rows(&self, language: Language, width: u16, height: u16) -> Vec<String> {
        if width < 22 {
            return self.rows(width, height.saturating_sub(3));
        }
        self.render(width, height.saturating_sub(5).min(8), Some(language))
    }

    fn render(&self, width: u16, limit: u16, language: Option<Language>) -> Vec<String> {
        let limit = usize::from(limit);
        if limit == 0 || self.candidates.is_empty() {
            return vec![];
        }
        let start = (self.selected + 1).saturating_sub(limit);
        let visible = &self.candidates[start..self.candidates.len().min(start + limit)];
        let column = visible.iter().map(|(name, _)| name.len()).max().unwrap();
        let cols = usize::from(width.saturating_sub(1));
        // Two cells for the pointer and two between the ASCII command and its description.
        let room = cols.saturating_sub(column + 4);
        visible
            .iter()
            .enumerate()
            .map(|(i, &(name, key))| {
                let pointer = if start + i == self.selected { '>' } else { ' ' };
                let Some(language) = language.filter(|_| room >= 4) else {
                    return clip(&format!("{pointer} {name}"), cols);
                };
                let description = language.text(key);
                if description.width() <= room {
                    format!("{pointer} {name:column$}  {description}")
                } else {
                    format!("{pointer} {name:column$}  {}…", clip(description, room - 1))
                }
            })
            .collect()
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

    #[test]
    fn descriptions_align_and_follow_the_selection_in_both_languages() {
        let mut editor = Editor::from("/");
        let mut menu = CommandMenu::default();
        menu.update(&editor);
        for (language, help) in [
            (Language::ZhCn, "查看命令帮助"),
            (Language::EnUs, "Show command help"),
        ] {
            let page = menu.described_rows(language, 80, 24);
            assert_eq!(page[0], format!("> /help      {help}"));
            let names: Vec<_> = page
                .iter()
                .map(|line| line[2..].split_whitespace().next().unwrap())
                .collect();
            assert_eq!(
                names,
                [
                    "/help",
                    "/sessions",
                    "/new",
                    "/status",
                    "/exit",
                    "/resume",
                    "/fork",
                    "/branch"
                ]
            );
            for (row, (_, key)) in page.iter().zip(COMMANDS) {
                assert_eq!(&row[13..], language.text(key));
            }
            for &(command, key) in COMMANDS {
                let page = menu.described_rows(language, 80, 24);
                let selected = page.iter().find(|line| line.starts_with("> ")).unwrap();
                assert_eq!(selected[2..].split_whitespace().next(), Some(command));
                assert!(!language.text(key).is_empty() && selected.ends_with(language.text(key)));
                for (w, h, count) in [(48, 16, 8), (32, 10, 5), (20, 6, 1)] {
                    let compact = menu.described_rows(language, w, h);
                    assert_eq!(compact.len(), count);
                    assert!(compact.iter().all(|line| line.width() < usize::from(w)));
                    assert!(compact
                        .iter()
                        .any(|line| line.starts_with(&format!("> {command}"))));
                }
                assert!(menu.key(
                    KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
                    &mut editor
                ));
            }
            assert_eq!(menu.selected, 0);
            assert!(menu.described_rows(language, 48, 5).is_empty());
        }
    }
}
