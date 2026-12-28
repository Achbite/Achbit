use super::*;
use crate::terminal_editor::{InterruptAction, Layout};
use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers as M};
use std::time::Instant;
impl TuiApp {
    pub fn input_layout(&self, width: u16) -> Layout {
        self.input.layout(width)
    }
    pub fn search_query(&self) -> Option<&str> {
        self.input.search_query()
    }
    pub fn mention_notice(&self) -> Option<&str> {
        self.mentions.error.as_deref()
    }
    pub fn pasted(&mut self, s: &str) {
        self.renderer.blur_tools();
        self.interrupt_key.disarm();
        if self.turn_selection.get().is_some()
            || self.approval_menu.open()
            || self.appearance.picker.is_some()
            || self.input.search_query().is_some()
            || self.agent_picker_open()
            || self.session_picker_open()
            || self.model_picker_open()
        {
            return;
        }
        self.push_input_text(s)
    }
    async fn open_decision(&mut self) {
        let Some(p) = self.projection.as_ref() else {
            self.submit_line("/decision").await;
            return;
        };
        match self.approval_menu.load(&self.client, p).await {
            Ok(fresh) if !self.approval_menu.open() => {
                self.replace_projection(Some(fresh));
                self.submit_line("/decision").await;
            }
            Ok(_) => {}
            Err(e) => self.status = e,
        }
    }
    pub async fn terminal_key(&mut self, key: KeyEvent, width: u16) -> bool {
        let ctrl_c = key.code == K::Char('c') && key.modifiers.contains(M::CONTROL);
        if !ctrl_c {
            self.interrupt_key.disarm()
        }
        if self.approval_menu.open() {
            match key.code {
                K::Esc => self.approval_menu.close(),
                _ if ctrl_c => {
                    self.approval_menu.close();
                    self.interrupt_key.disarm()
                }
                K::Up => self.approval_menu.move_by(self.host.language, -1),
                K::Down => self.approval_menu.move_by(self.host.language, 1),
                K::PageUp => self.approval_menu.scroll(-4),
                K::PageDown => self.approval_menu.scroll(4),
                K::Enter => {
                    if let Some(p) = &self.projection {
                        if let Err(e) = self
                            .approval_menu
                            .enter(
                                self.host.language,
                                &self.client,
                                &p.session_id,
                                &new_id("command"),
                            )
                            .await
                        {
                            self.status = e
                        };
                        self.poll().await
                    }
                }
                _ => {}
            }
            return true;
        }
        if let Some(index) = self.appearance.picker {
            match key.code {
                K::Esc | K::F(4) => self.appearance.picker = None,
                _ if ctrl_c => self.appearance.picker = None,
                K::Enter => self.select_pet(index),
                K::Up => self.appearance.move_picker(-1),
                K::Down | K::Tab => self.appearance.move_picker(1),
                _ => {}
            }
            return true;
        }
        if self.input.search_query().is_some() {
            if ctrl_c {
                self.input.stop_search()
            } else {
                self.input.key(key, width);
            }
            return true;
        }
        if self.turn_selection.get().is_some() {
            if ctrl_c {
                self.interrupt_key.disarm();
                self.turn_selection.set(None);
            } else if key.modifiers.is_empty() {
                self.turn_key(key.code);
            }
            return true;
        }
        if ctrl_c {
            if self.command_picker_open() {
                self.command_picker = None;
                return true;
            }
            if self.mentions.open() {
                self.mentions.close();
                return true;
            }
            if self.agent_picker_open() {
                self.close_agent_picker();
                return true;
            }
            if self.model_picker_open() {
                self.model_picker = None;
                return true;
            }
            if self.session_picker_open() {
                self.close_session_picker();
                return true;
            }
            let run = self.projection.as_ref().and_then(|p| {
                p.run
                    .as_ref()
                    .filter(|r| matches!(r.status.as_str(), "running" | "waiting"))
                    .map(|r| (p.session_id.as_str(), r.run_id.as_str()))
            });
            match self
                .interrupt_key
                .press(Instant::now(), run, !self.input().is_empty())
            {
                InterruptAction::Quit => return false,
                InterruptAction::Clear => {
                    self.input.clear();
                    self.status = self.host.language.text("terminal.quitHint").into()
                }
                InterruptAction::Hint => {
                    self.status = self.host.language.text("terminal.quitHint").into()
                }
                InterruptAction::Cancel => {
                    let (sid, rid) = run.unwrap();
                    self.status = match crate::conversation_input::cancel_displayed_run(
                        &self.client,
                        sid,
                        rid,
                        &new_id("command"),
                        ctrl_c,
                    )
                    .await
                    {
                        Ok(true) => self.host.language.text("terminal.cancelSent").into(),
                        Ok(false) => self.host.language.text("terminal.quitHint").into(),
                        Err(e) => {
                            self.interrupt_key.failed();
                            format!("{e} · {}", self.host.language.text("terminal.quitHint"))
                        }
                    };
                }
            }
            return true;
        }
        if !self.initialized {
            if key.code == K::Esc {
                self.clear_input()
            } else if self.input.key(key, width) {
                self.sync_input_pickers()
            }
            return true;
        }
        if key.code == K::F(2) {
            self.open_decision().await;
            return true;
        }
        if !key.modifiers.intersects(M::CONTROL | M::ALT | M::SHIFT)
            && self.command_completion_key(key.code)
        {
            return true;
        }
        if self.agent_picker_open() || self.session_picker_open() || self.model_picker_open() {
            let d = if key.code == K::Up { -1 } else { 1 };
            match key.code {
                K::Esc => {
                    if self.agent_picker_open() {
                        self.close_agent_picker()
                    } else if self.session_picker_open() {
                        self.close_session_picker()
                    } else {
                        self.model_picker_back()
                    }
                }
                K::Up | K::Down => {
                    if self.agent_picker_open() {
                        self.agent_picker_move(d)
                    } else if self.session_picker_open() {
                        self.session_picker_move(d)
                    } else {
                        self.model_picker_move(d)
                    }
                }
                K::Enter => {
                    if self.agent_picker_open() {
                        self.select_agent().await
                    } else if self.session_picker_open() {
                        self.session_picker_select().await
                    } else {
                        self.model_picker_select()
                    }
                }
                K::Tab if self.session_picker_open() => self.session_picker_move(1),
                K::Tab if self.model_picker_open() => self.model_picker_select(),
                _ => {}
            }
            return true;
        }
        if self.mentions.open() {
            match key.code {
                K::Esc => {
                    self.mentions.close();
                    return true;
                }
                K::Up => {
                    self.plugin_picker_move(-1);
                    return true;
                }
                K::Down => {
                    self.plugin_picker_move(1);
                    return true;
                }
                K::Tab | K::Enter if key.modifiers.is_empty() => {
                    self.plugin_picker_select();
                    return true;
                }
                _ => {}
            }
        }
        if key.code == K::End && key.modifiers == M::CONTROL {
            self.renderer.blur_tools();
            self.turn_key(K::F(6));
            return true;
        }
        if self.renderer.has_tools() {
            match key.code {
                K::Char('o') if key.modifiers == M::CONTROL => {
                    self.renderer.blur_tools();
                    self.toggle_tool(None);
                    return true;
                }
                K::Tab | K::BackTab
                    if !key.modifiers.intersects(M::CONTROL | M::ALT)
                        && self.renderer.select_tool(
                            key.code == K::BackTab || key.modifiers.contains(M::SHIFT),
                        ) =>
                {
                    return true
                }
                K::Enter if key.modifiers.is_empty() => {
                    if let Some(id) = self.renderer.tool_focus() {
                        self.toggle_tool(Some(id));
                        return true;
                    }
                }
                K::Esc if self.renderer.tool_focus().is_some() => {
                    self.renderer.blur_tools();
                    return true;
                }
                _ => self.renderer.blur_tools(),
            }
        }
        if matches!(key.code, K::F(3) | K::F(6)) && key.modifiers.is_empty() {
            self.turn_key(key.code);
            return true;
        }
        if key.code == K::F(4) && key.modifiers.is_empty() {
            self.appearance.picker = Some(self.appearance.pet);
            return true;
        }
        if self.input.key(key, width) {
            if self.input.search_query().is_some() {
                self.mentions.close();
                self.command_picker = None
            } else {
                self.sync_input_pickers()
            }
            return true;
        }
        match key.code {
            K::Esc if self.viewing_agent() => {
                self.back_from_agent();
                self.poll().await
            }
            K::Esc => self.clear_input(),
            K::PageDown => self.scroll_content(true),
            K::PageUp => self.scroll_content(false),
            K::Tab => self.push_input('\t'),
            K::Enter => {
                let text = self.input().to_owned();
                if text == "/decision" {
                    self.input.reset_text();
                    self.open_decision().await;
                    return true;
                }
                let keep = self.submit_line(&text).await;
                if !self.input_failed && self.input() == text {
                    self.input.reset_text();
                    self.mentions.close();
                    self.command_picker = None;
                }
                return keep;
            }
            _ => {}
        }
        true
    }
}

impl TuiApp {
    pub fn turn_click(&mut self, column: u16, row: u16) {
        let view = self.renderer.turn_navigation.get();
        self.renderer.blur_tools();
        if view.tool_toggle_at(column, row) {
            self.toggle_tool(None);
        } else if let Some(key) = view.click(column, row) {
            self.turn_key(key);
        } else if let Some(index) = view.item(column, row) {
            self.jump_to_turn(index);
        } else if let Some(id) = self.renderer.tool_at(column, row) {
            self.toggle_tool(Some(id));
        } else {
            self.turn_selection.set(None);
        }
    }

    fn jump_to_turn(&mut self, index: usize) {
        if let Some(row) = self.renderer.turn_row(index) {
            self.transcript_scroll
                .set((row < self.transcript_scroll_max.get()).then_some(row));
        }
        self.turn_selection.set(None);
    }

    pub(super) fn turn_key(&mut self, key: K) {
        let view = self.renderer.turn_navigation.get();
        if view.count == 0 && !(key == K::F(6) && view.detached) {
            return;
        }
        let selected = self.turn_selection.get();
        match key {
            K::F(3) => self
                .turn_selection
                .set(selected.is_none().then_some(view.current)),
            K::F(6) => {
                self.transcript_scroll.set(None);
                self.turn_selection.set(None);
            }
            K::Esc => self.turn_selection.set(None),
            _ => {
                if let Some(index) = selected {
                    let page = usize::from(view.menu.height).max(1);
                    let next = match key {
                        K::Enter => return self.jump_to_turn(index),
                        K::Up => index.saturating_sub(1),
                        K::Down => index + 1,
                        K::PageUp => index.saturating_sub(page),
                        K::PageDown => index + page,
                        K::Home => 0,
                        K::End => view.count - 1,
                        _ => return,
                    };
                    self.turn_selection.set(Some(next.min(view.count - 1)));
                }
            }
        }
    }
}
