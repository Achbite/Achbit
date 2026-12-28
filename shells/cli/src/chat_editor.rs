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
    pub fn commands_open(&self) -> bool {
        self.commands.open() && !self.mentions.open() && !self.approvals.open()
    }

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
            if !self.commands_open() {
                return vec![];
            }
            let (w, h) = crossterm::terminal::size().unwrap_or((80, 24));
            let occupied = self.editor.layout(Regular::width()).rows.len().min(4) as u16;
            return self.commands.described_rows(
                language(),
                w,
                h.saturating_sub(occupied.saturating_sub(1)),
            );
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
        // A held Esc must not fall through from a dismissed picker to cancellation.
        if k.code == K::Esc && k.kind == KeyEventKind::Repeat {
            return Action::Redraw;
        }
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
        let cancel_with_escape = k.code == K::Esc
            && k.modifiers.is_empty()
            && self.editor.text().is_empty()
            && !self.mentions.open()
            && p.run.as_ref().is_some_and(|run| run.status == "running");
        if ctrl_c || cancel_with_escape {
            if self.mentions.open() {
                self.mentions.close();
                return Action::Redraw;
            }
            let run = p
                .run
                .as_ref()
                .filter(|r| matches!(r.status.as_str(), "running" | "waiting"))
                .map(|r| (p.session_id.as_str(), r.run_id.as_str()));
            let action = self
                .interrupt
                .press(Instant::now(), run, !self.editor.text().is_empty());
            if ctrl_c {
                self.notice = language().text("terminal.quitHint").into();
            } else {
                // Only two consecutive Ctrl+C presses can exit the client.
                self.interrupt.disarm();
            }
            match action {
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
                        Ok(true) => {
                            self.notice = language()
                                .text(if ctrl_c {
                                    "terminal.cancelSent"
                                } else {
                                    "cli.cancelCurrent"
                                })
                                .into()
                        }
                        Ok(false) => {}
                        Err(e) => {
                            self.interrupt.failed();
                            self.notice = if ctrl_c {
                                format!("{e} · {}", language().text("terminal.quitHint"))
                            } else {
                                e
                            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation_input::fixtures::projection_value;
    use achbit_kernel_client::KernelClientConfig;
    use crossterm::event::KeyEvent;

    fn press(code: K) -> Event {
        Event::Key(KeyEvent::new(code, M::NONE))
    }

    #[tokio::test]
    async fn menus_search_and_waiting_decisions_consume_escape_without_cancellation() {
        let client = HttpKernelClient::new(
            KernelClientConfig::new("http://127.0.0.1:1")
                .with_host_shell_token(format!("achost_{}", "01".repeat(32))),
        )
        .unwrap();
        let catalog = PluginCatalogProjection {
            revision: "test".into(),
            plugins: vec![],
            setup_media_types: vec![],
        };
        let mut p = crate::conversation_input::fixtures::approval_projection(&["local"]);
        let mut editor = ChatEditor::default();
        editor.key(press(K::Esc), &client, &p, &catalog).await;
        assert!(editor.notice.is_empty());
        p.pending_approval = None;
        p.pending_approvals = None;
        p.run.as_mut().unwrap().status = "running".into();
        for key in [K::Char('/'), K::Char('s'), K::Down] {
            editor.key(press(key), &client, &p, &catalog).await;
        }
        assert!(editor.commands_open());
        let action = editor.key(press(K::Enter), &client, &p, &catalog).await;
        assert!(matches!(action, Action::Submit(s) if s=="/s"));
        editor.editor.reset_text();
        editor
            .key(Event::Paste("/s".into()), &client, &p, &catalog)
            .await;
        assert!(!editor.commands_open());
        assert_eq!(editor.editor.text(), "/s");
        editor.editor.reset_text();
        editor.key(press(K::Char('@')), &client, &p, &catalog).await;
        assert!(editor.mentions.open());
        editor.key(press(K::Esc), &client, &p, &catalog).await;
        assert!(!editor.mentions.open());
        assert_eq!(editor.editor.text(), "@");
        editor.editor.reset_text();
        let search = Event::Key(KeyEvent::new(K::Char('r'), M::CONTROL));
        editor.key(search, &client, &p, &catalog).await;
        assert!(editor.editor.search_query().is_some());
        editor.key(press(K::Esc), &client, &p, &catalog).await;
        assert!(editor.editor.search_query().is_none());
        assert!(editor.notice.is_empty());
        let repeated = Event::Key(KeyEvent::new_with_kind(
            K::Esc,
            M::NONE,
            KeyEventKind::Repeat,
        ));
        editor.key(repeated, &client, &p, &catalog).await;
        assert!(editor.notice.is_empty());
    }

    #[tokio::test]
    async fn escape_keeps_the_slash_draft_and_only_cancels_the_displayed_running_turn() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = HttpKernelClient::new(
            KernelClientConfig::new(format!("http://{}", listener.local_addr().unwrap()))
                .with_host_shell_token(format!("achost_{}", "01".repeat(32))),
        )
        .unwrap();
        let catalog = PluginCatalogProjection {
            revision: "test".into(),
            plugins: vec![],
            setup_media_types: vec![],
        };
        let mut sample = projection_value();
        sample["run"]["status"] = "running".into();
        let projection = serde_json::from_value(sample.clone()).unwrap();
        let mut editor = ChatEditor::default();
        for key in [K::Char('/'), K::Down, K::Esc] {
            editor.key(press(key), &client, &projection, &catalog).await;
        }
        assert!(!editor.commands.open());
        assert_eq!(editor.editor.text(), "/");
        editor
            .key(press(K::Esc), &client, &projection, &catalog)
            .await;
        assert!(editor.editor.text().is_empty());
        assert!(editor.notice.is_empty());

        // Another run starts between rendering and pressing Esc. The client must
        // read the fresh projection and never send a cancellation to the new run.
        sample["run"]["runId"] = "run:next".into();
        let server = async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            drop(listener);
            let mut lines = BufReader::new(&mut socket).lines();
            assert!(lines
                .next_line()
                .await
                .unwrap()
                .unwrap()
                .starts_with("GET "));
            while lines
                .next_line()
                .await
                .unwrap()
                .is_some_and(|line| !line.is_empty())
            {}
            let body = serde_json::json!({"ok":true,"data":sample}).to_string();
            socket.write_all(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()
            ).as_bytes()).await.unwrap();
        };
        let (_, result) = tokio::time::timeout(std::time::Duration::from_secs(4), async {
            tokio::join!(
                server,
                editor.key(press(K::Esc), &client, &projection, &catalog)
            )
        })
        .await
        .unwrap();
        assert!(matches!(result, Action::Redraw));
        assert!(editor.notice.is_empty(), "{}", editor.notice);
        let ctrl_c = Event::Key(KeyEvent::new(K::Char('c'), M::CONTROL));
        assert!(matches!(
            editor
                .key(ctrl_c.clone(), &client, &projection, &catalog)
                .await,
            Action::Redraw
        ));
        assert!(matches!(
            editor.key(ctrl_c, &client, &projection, &catalog).await,
            Action::Quit
        ));
    }
}
