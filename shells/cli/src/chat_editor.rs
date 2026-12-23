#[path = "chat_editor_commands.rs"]
mod commands;
use crate::{
    language, new_id,
    regular::Regular,
    terminal_approval::ApprovalMenu,
    terminal_editor::{Editor, Interrupt, InterruptAction},
    terminal_mentions::Mentions,
};
use achbit_kernel_client::{HttpKernelClient, PluginCatalogProjection, SessionProjection};
use crossterm::event::{Event, KeyCode as K, KeyEventKind, KeyModifiers as M};
use std::time::Instant;
#[derive(Default)]
pub struct ChatEditor {
    pub editor: Editor,
    mentions: Mentions,
    commands: commands::CommandMenu,
    approvals: ApprovalMenu,
    interrupt: Interrupt,
    pub notice: String,
}
pub enum Action {
    Redraw,
    Submit(String),
    Quit,
}
impl ChatEditor {
    pub fn rows(&self, c: &PluginCatalogProjection) -> Vec<String> {
        if self.approvals.open() {
            let (w, h) = crossterm::terminal::size().unwrap_or((80, 24));
            return self.approvals.rows(
                language(),
                usize::from(h.saturating_sub(5)).min(14),
                w.saturating_sub(1),
            );
        }
        if !self.mentions.open() {
            if !self.commands.open() {
                return vec![];
            }
            let (w, h) = crossterm::terminal::size().unwrap_or((80, 24));
            let occupied = self.editor.layout(Regular::width()).rows.len().min(4) as u16;
            return self
                .commands
                .rows(w, h.saturating_sub(occupied.saturating_sub(1)));
        }
        let rows = self.mentions.candidates(Some(c), language());
        let sel = self.mentions.selected();
        if self.mentions.query().is_some() && rows.is_empty() {
            return vec![self
                .mentions
                .error
                .clone()
                .unwrap_or_else(|| language().text("terminal.noMatches").into())];
        }
        rows.into_iter()
            .enumerate()
            .skip(sel.saturating_sub(4))
            .take(6)
            .map(|(i, r)| {
                format!(
                    "{} {} · {} · {}",
                    if i == sel { ">" } else { " " },
                    r.name,
                    r.detail,
                    r.id
                )
            })
            .collect()
    }
    pub async fn tick(&mut self) -> bool {
        self.mentions.collect().await
    }
    pub async fn key(
        &mut self,
        ev: Event,
        c: &HttpKernelClient,
        p: &SessionProjection,
        catalog: &PluginCatalogProjection,
    ) -> Action {
        let k = match ev {
            Event::Paste(s) => {
                self.interrupt.disarm();
                self.commands.close();
                if !self.approvals.open() && self.editor.search_query().is_none() {
                    self.editor.paste(&s);
                    self.mentions.refresh(&self.editor.draft, c, Some(p), None)
                }
                return Action::Redraw;
            }
            Event::Key(k) if k.kind != KeyEventKind::Release => k,
            _ => return Action::Redraw,
        };
        let ctrl_c = k.code == K::Char('c') && k.modifiers.contains(M::CONTROL);
        if !ctrl_c {
            self.interrupt.disarm();
            self.notice.clear()
        }
        if self.approvals.open() {
            match k.code {
                K::Esc => self.approvals.close(),
                _ if ctrl_c => self.approvals.close(),
                K::Up => self.approvals.move_by(language(), -1),
                K::Down => self.approvals.move_by(language(), 1),
                K::PageUp => self.approvals.scroll(-4),
                K::PageDown => self.approvals.scroll(4),
                K::Enter => {
                    if let Err(e) = self
                        .approvals
                        .enter(language(), c, &p.session_id, &new_id("command"))
                        .await
                    {
                        self.notice = e
                    }
                }
                _ => {}
            }
            return Action::Redraw;
        }
        if self.editor.search_query().is_some() {
            if ctrl_c {
                self.editor.stop_search()
            } else {
                self.editor.key(k, Regular::width());
            }
            return Action::Redraw;
        }
        if self.commands.key(k, &mut self.editor) {
            return Action::Redraw;
        }
        self.commands.close();
        if ctrl_c {
            if self.mentions.open() {
                self.mentions.close();
                return Action::Redraw;
            }
            let run = p
                .run
                .as_ref()
                .filter(|r| matches!(r.status.as_str(), "running" | "waiting"))
                .map(|r| (p.session_id.as_str(), r.run_id.as_str()));
            self.notice = language().text("terminal.quitHint").into();
            match self
                .interrupt
                .press(Instant::now(), run, !self.editor.text().is_empty())
            {
                InterruptAction::Quit => return Action::Quit,
                InterruptAction::Clear => self.editor.clear(),
                InterruptAction::Cancel => {
                    let (sid, rid) = run.unwrap();
                    match crate::conversation_input::cancel_displayed_run(
                        c,
                        sid,
                        rid,
                        &new_id("command"),
                    )
                    .await
                    {
                        Ok(true) => self.notice = language().text("terminal.cancelSent").into(),
                        Ok(false) => {}
                        Err(e) => {
                            self.interrupt.failed();
                            self.notice = format!("{e} · {}", language().text("terminal.quitHint"))
                        }
                    }
                }
                InterruptAction::Hint => {}
            }
            return Action::Redraw;
        }
        if k.code == K::F(2) || (k.code == K::Enter && self.editor.text() == "/decision") {
            if k.code == K::Enter {
                self.editor.reset_text()
            }
            match self.approvals.load(c, p).await {
                Err(e) => self.notice = e,
                Ok(()) if !self.approvals.open() => {
                    self.notice = language().text("tui.noPendingDecision").into()
                }
                _ => {}
            }
            return Action::Redraw;
        }
        if self.mentions.open() {
            let rows = self.mentions.candidates(Some(catalog), language());
            match k.code {
                K::Up | K::Down => {
                    self.mentions
                        .move_by(if k.code == K::Up { -1 } else { 1 }, rows.len());
                    return Action::Redraw;
                }
                K::Esc => {
                    self.mentions.close();
                    return Action::Redraw;
                }
                K::Tab | K::Enter if k.modifiers.is_empty() => {
                    if let Some(r) = rows.into_iter().nth(self.mentions.selected()) {
                        match self.mentions.accept(
                            &mut self.editor,
                            r,
                            new_id("plugin-selection"),
                            &[],
                        ) {
                            Err(e) => self.notice = e,
                            Ok(()) => self.mentions.refresh(&self.editor.draft, c, Some(p), None),
                        }
                    }
                    return Action::Redraw;
                }
                _ => {}
            }
        }
        if self.editor.key(k, Regular::width()) {
            if self.editor.search_query().is_none() {
                if matches!(k.code, K::Char(_) | K::Backspace | K::Delete)
                    && !k.modifiers.intersects(M::CONTROL | M::ALT)
                {
                    self.commands.update(&self.editor);
                }
                self.mentions.refresh(&self.editor.draft, c, Some(p), None)
            } else {
                self.mentions.close()
            }
            return Action::Redraw;
        }
        match k.code {
            K::Enter => Action::Submit(self.editor.text().to_owned()),
            K::Char('d') if k.modifiers.contains(M::CONTROL) && self.editor.text().is_empty() => {
                Action::Quit
            }
            K::Esc => {
                self.editor.clear();
                Action::Redraw
            }
            _ => Action::Redraw,
        }
    }
}
