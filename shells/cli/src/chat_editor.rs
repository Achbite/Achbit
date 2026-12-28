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
    Decisions(Vec<u8>, Box<SessionProjection>),
    Submit(String),
    Quit,
}
impl ChatEditor {
    pub fn commands_open(&self) -> bool {
        self.commands.open() && !self.mentions.open() && !self.approvals.open()
    }

    pub fn idle(&self) -> bool {
        self.editor.text().is_empty()
            && self.editor.search_query().is_none()
            && !self.commands.open()
            && !self.mentions.open()
            && !self.approvals.open()
    }

    pub fn rows(&self, c: &PluginCatalogProjection) -> Vec<String> {
        if self.approvals.open() {
            let (w, h) = crossterm::terminal::size().unwrap_or((80, 24));
            return self.approvals.rows(
                language(),
                usize::from(h.saturating_sub(5)).clamp(1, 14),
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
            .skip(sel.unwrap_or_default().saturating_sub(4))
            .take(6)
            .map(|(i, r)| {
                format!(
                    "{} {} · {} · {}",
                    if Some(i) == sel { ">" } else { " " },
                    r.name,
                    r.detail,
                    r.id
                )
            })
            .collect()
    }
    pub async fn tick(&mut self, catalog: &mut PluginCatalogProjection) -> bool {
        match self
            .mentions
            .collect(&mut self.editor, catalog, language())
            .await
        {
            Ok(changed) => changed,
            Err(e) => {
                self.notice = e;
                true
            }
        }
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
            && self.idle()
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
                        ctrl_c,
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
                        // No request was sent. A later Ctrl+C can still stop the waiting run.
                        Ok(false) => self.interrupt.failed(),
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
        if k.code == K::F(2)
            || (k.code == K::Enter
                && k.modifiers.is_empty()
                && self.editor.text().trim_end() == "/decision")
        {
            if k.code == K::Enter {
                self.editor.reset_text()
            }
            match self.approvals.load(c, p).await {
                Err(e) => self.notice = e,
                Ok(fresh) if !self.approvals.open() => {
                    match crate::chat::decision_details(c, &fresh, true).await {
                        Ok(bytes) if !bytes.is_empty() => {
                            return Action::Decisions(bytes, Box::new(fresh))
                        }
                        Ok(_) => self.notice = language().text("tui.noPendingDecision").into(),
                        Err(e) => self.notice = e,
                    }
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
                    if let Some(r) = self
                        .mentions
                        .selected()
                        .and_then(|i| rows.into_iter().nth(i))
                    {
                        match self
                            .mentions
                            .accept(&mut self.editor, r, new_id("plugin-selection"))
                        {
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
    use crate::conversation_input::fixtures::{pending_decisions, projection_value};
    use achbit_kernel_client::KernelClientConfig;
    use crossterm::event::KeyEvent;
    use serde_json::{json, Value};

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
        for modifier in [M::ALT, M::SHIFT] {
            let mut editor = ChatEditor::default();
            editor.editor.paste("/decision ");
            let newline = Event::Key(KeyEvent::new(K::Enter, modifier));
            editor.key(newline, &client, &p, &catalog).await;
            assert_eq!(editor.editor.text(), "/decision \n");
            assert!(editor.notice.is_empty());
        }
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

    async fn refreshed_key(
        editor: &mut ChatEditor,
        event: Event,
        displayed: &SessionProjection,
        responses: Vec<Value>,
        expect_cancel: bool,
    ) -> Action {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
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
        let server = async move {
            for sample in responses
                .into_iter()
                .map(Some)
                .chain(expect_cancel.then_some(None))
            {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut request = String::new();
                reader.read_line(&mut request).await.unwrap();
                let mut length = 0;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).await.unwrap();
                    if header.trim().is_empty() {
                        break;
                    }
                    if let Some(value) = header.to_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                let data = if let Some(sample) = sample {
                    let sid = sample["sessionId"].as_str().unwrap();
                    assert!(
                        request.starts_with(&format!(
                            "GET /api/conversation/sessions/{sid}/projection "
                        )),
                        "{request}"
                    );
                    sample
                } else {
                    assert!(
                        request
                            .starts_with("POST /api/conversation/sessions/session:test/commands "),
                        "{request}"
                    );
                    let mut body = vec![0; length];
                    reader.read_exact(&mut body).await.unwrap();
                    let command: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(command["type"], "run.cancel");
                    assert_eq!(command["runId"], "run:test");
                    json!({"schemaVersion":"achbit.command-reply.v3","sessionId":"session:test",
                        "commandId":command["commandId"],"status":"accepted","revision":2})
                };
                let body = json!({"ok":true,"data":data}).to_string();
                socket.write_all(format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()
                ).as_bytes()).await.unwrap();
            }
        };
        let (_, result) = tokio::time::timeout(std::time::Duration::from_secs(4), async {
            tokio::join!(server, editor.key(event, &client, displayed, &catalog))
        })
        .await
        .unwrap();
        result
    }

    #[tokio::test]
    async fn escape_skips_a_new_wait_but_ctrl_c_can_still_cancel_it() {
        let mut sample = projection_value();
        sample["run"]["status"] = "running".into();
        let running = serde_json::from_value(sample.clone()).unwrap();
        let mut editor = ChatEditor::default();
        let mut waiting = projection_value();
        waiting["pendingApproval"] = pending_decisions()[2].1.clone();
        let result = refreshed_key(
            &mut editor,
            press(K::Esc),
            &running,
            vec![waiting.clone()],
            false,
        )
        .await;
        assert!(matches!(result, Action::Redraw));
        assert!(editor.notice.is_empty(), "{}", editor.notice);
        let ctrl_c = Event::Key(KeyEvent::new(K::Char('c'), M::CONTROL));
        let displayed = serde_json::from_value(waiting.clone()).unwrap();
        let result = refreshed_key(&mut editor, ctrl_c, &displayed, vec![waiting], true).await;
        assert!(matches!(result, Action::Redraw));
        assert_eq!(editor.notice, language().text("terminal.cancelSent"));
        let mut editor = ChatEditor::default();
        let result = refreshed_key(&mut editor, press(K::Esc), &running, vec![sample], true).await;
        assert!(matches!(result, Action::Redraw));
        assert_eq!(editor.notice, language().text("cli.cancelCurrent"));
    }

    #[tokio::test]
    async fn decision_shortcuts_show_fresh_questions_without_submitting_the_draft() {
        let displayed = serde_json::from_value(projection_value()).unwrap();
        let mut question = projection_value();
        question["pendingInteraction"] = pending_decisions()[1].1.clone();
        question["interactions"] = json!([question["pendingInteraction"]]);
        for (key, text, expected) in [
            (K::F(2), "未提交 draft", "未提交 draft"),
            (K::Enter, "/decision", ""),
        ] {
            let mut editor = ChatEditor::default();
            editor.editor.paste(text);
            let action = refreshed_key(
                &mut editor,
                press(key),
                &displayed,
                vec![question.clone()],
                false,
            )
            .await;
            assert_eq!(editor.editor.text(), expected);
            assert!(!matches!(action, Action::Submit(_) | Action::Quit));
            assert!(editor.notice.is_empty(), "{}", editor.notice);
            let Action::Decisions(bytes, shown) = action else {
                panic!("missing decision details")
            };
            assert!(shown.pending_interaction.is_some());
            let details = String::from_utf8(bytes).unwrap();
            assert!(
                details.contains("Choose") && details.contains("Option A"),
                "{details}"
            );
        }
    }

    #[tokio::test]
    async fn decision_shortcuts_cover_plans_retries_children_and_approval_menus() {
        let displayed = serde_json::from_value(projection_value()).unwrap();
        let mut plan = projection_value();
        let mut published = pending_decisions()[0].1.clone();
        published["steps"] =
            json!([{"stepId":"step:test","title":"Check","details":"Inspect changes"}]);
        plan["pendingPlan"] = published.clone();
        published.as_object_mut().unwrap().remove("responseMode");
        plan["plans"] = json!([published]);
        plan["timeline"] = json!([{
            "kind":"plan","timelineId":"timeline:plan","sequence":1,
            "providerRequestId":"request:test","planId":"plan:test","revision":1
        }]);

        let mut retry = projection_value();
        retry["run"]["status"] = "cancelled".into();
        retry["run"]["approvalRecovery"] = "retry".into();

        let mut parent = projection_value();
        parent["pendingAgentDecisions"] = json!([{
            "agentSessionId":"session:child", "displayName":"Writer",
            "runId":"run:test", "interactionIds":["interaction:test"]
        }]);
        let mut child = projection_value();
        child["sessionId"] = "session:child".into();
        child["pendingInteraction"] = pending_decisions()[1].1.clone();
        child["interactions"] = json!([child["pendingInteraction"]]);

        let mut editor = ChatEditor::default();
        editor.editor.paste("y");
        for (responses, expected) in [
            (vec![plan], ["Inspect changes", "/reply"]),
            (
                vec![retry],
                [language().text("agent.approval.retry"), "/reassess"],
            ),
            (vec![parent, child], ["session:child", "Option A"]),
        ] {
            let action =
                refreshed_key(&mut editor, press(K::F(2)), &displayed, responses, false).await;
            assert_eq!(editor.editor.text(), "y");
            let Action::Decisions(bytes, _) = action else {
                panic!("missing details: {}", editor.notice)
            };
            let details = String::from_utf8(bytes).unwrap();
            assert!(expected.iter().all(|s| details.contains(s)), "{details}");
        }

        let action = refreshed_key(
            &mut editor,
            press(K::F(2)),
            &displayed,
            vec![projection_value()],
            false,
        )
        .await;
        assert!(matches!(action, Action::Redraw));
        assert_eq!(editor.notice, language().text("tui.noPendingDecision"));
        assert_eq!(editor.editor.text(), "y");
        editor.editor.reset_text();
        assert!(editor.idle());
        let mut approval = projection_value();
        approval["pendingApproval"] = pending_decisions()[2].1.clone();
        let action = refreshed_key(
            &mut editor,
            press(K::F(2)),
            &displayed,
            vec![approval],
            false,
        )
        .await;
        assert!(matches!(action, Action::Redraw));
        assert!(!editor.idle());
        assert!(editor.approvals.open());
        assert!(editor.notice.is_empty());
        for key in [K::Enter, K::Esc] {
            let action = refreshed_key(&mut editor, press(key), &displayed, vec![], false).await;
            assert!(matches!(action, Action::Redraw));
            assert!(editor.notice.is_empty());
        }
        assert!(editor.idle());
    }

    #[tokio::test]
    async fn escape_keeps_the_slash_draft_and_only_cancels_the_displayed_running_turn() {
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
        let result =
            refreshed_key(&mut editor, press(K::Esc), &projection, vec![sample], false).await;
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
