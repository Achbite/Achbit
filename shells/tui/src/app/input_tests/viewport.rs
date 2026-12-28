use super::*;

pub(super) const SIZES: [(u16, u16); 6] = [
    (120, 30),
    (80, 24),
    (48, 16),
    (32, 10),
    (160, 45),
    (100, 20),
];

#[tokio::test]
async fn viewport_approval_menu_keeps_the_highlight_above_an_open_detail() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut app = test_app();
    app.initialized = true;
    app.detail_preview = Some("Earlier details".into());
    app.push_input_text("one\ntwo\nthree\n末行");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = HttpKernelClient::new(
        achbit_kernel_client::KernelClientConfig::new(format!(
            "http://{}",
            listener.local_addr().unwrap()
        ))
        .with_host_shell_token(format!("achost_{}", "01".repeat(32))),
    )
    .unwrap();
    let mut sample = crate::conversation_input::fixtures::projection_value();
    let (field, request, ..) = pending_decisions()
        .into_iter()
        .find(|item| item.0 == "pendingApproval")
        .unwrap();
    assert_eq!(field, "pendingApproval");
    sample[field] = request;
    let projection = serde_json::from_value(sample.clone()).unwrap();
    let server = async {
        let (mut socket, _) = listener.accept().await.unwrap();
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
        let body = json!({"ok":true,"data":sample}).to_string();
        socket.write_all(format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()
        ).as_bytes()).await.unwrap();
    };
    let (_, loaded) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(server, app.approval_menu.load(&client, &projection))
    })
    .await
    .unwrap();
    loaded.unwrap();
    assert!(app.approval_menu.open());
    // Enter only opens the choice list. Never submit a decision.
    app.approval_menu
        .enter(app.host.language, &client, "session:test", "fixture")
        .await
        .unwrap();
    app.projection = Some(projection);
    for language in [Language::ZhCn, Language::EnUs] {
        app.host.language = language;
        for (w, h) in SIZES {
            let screen = screen_rows(&app, w, h).join("\n");
            assert!(
                screen.contains(&format!("> {}", language.text("terminal.deny"))),
                "{w}x{h}\n{screen}"
            );
            assert!(screen.contains("末行"), "{w}x{h}\n{screen}");
        }
        app.approval_menu.move_by(language, 1);
        let compact = screen_rows(&app, 32, 10).join("\n");
        assert!(
            compact.contains(&format!("> {}", language.text("terminal.allow"))),
            "{compact}"
        );
        app.approval_menu.move_by(language, -1);
    }
}

#[test]
fn viewport_welcome_and_live_input_keep_identity_and_cursor() {
    use ratatui::{backend::TestBackend, Terminal};
    for language in [Language::ZhCn, Language::EnUs] {
        let mut app = test_app();
        app.initialized = true;
        app.host.language = language;
        for (w, h) in SIZES {
            let screen = screen_rows(&app, w, h).join("\n");
            assert!(screen.contains("Achbit"), "{w}x{h}\n{screen}");
            assert!(
                screen.contains(crate::renderer::expected_mark(&app)[0])
                    && screen.contains(crate::renderer::expected_mark(&app)[1]),
                "{w}x{h}\n{screen}"
            );
        }
        app.push_input_text(&format!("{}\n末行", "中文 e\u{301} 🙂 ".repeat(50)));
        let first = app.input().to_string();
        for (w, h) in SIZES {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|frame| app.renderer().draw(frame, &app))
                .unwrap();
            let cursor = terminal.get_cursor_position().unwrap();
            let screen = screen_rows(&app, w, h);
            assert!(
                cursor.x < w && cursor.y < h && screen[cursor.y as usize].ends_with("末行"),
                "{w}x{h} {cursor:?}\n{}",
                screen.join("\n")
            );
        }
        assert_eq!(app.input(), first);
    }
}

#[test]
fn viewport_decision_keeps_the_draft_visible() {
    for language in [Language::ZhCn, Language::EnUs] {
        let mut app = test_app();
        app.initialized = true;
        app.host.language = language;
        app.projection = Some(crate::conversation_input::fixtures::approval_projection(&[
            "one",
        ]));
        app.push_input_text("one\ntwo\nthree\n末行");
        for (w, h) in SIZES {
            let screen = screen_rows(&app, w, h).join("\n");
            assert!(screen.contains("末行"), "{w}x{h}\n{screen}");
            assert!(screen.contains("/reply"), "{w}x{h}\n{screen}");
            assert!(screen.contains("Operation one"), "{w}x{h}\n{screen}");
            assert!(screen.contains("/decision"), "{w}x{h}\n{screen}");
            assert!(
                screen.contains(language.text("tui.inputQueuedHint")),
                "{w}x{h}\n{screen}"
            );
        }
    }
}

#[test]
fn viewport_selected_session_is_visible_even_above_multiline_input() {
    for language in [Language::ZhCn, Language::EnUs] {
        let mut app = test_app();
        app.initialized = true;
        app.host.language = language;
        app.push_input_text("one\ntwo\nthree\n末行");
        app.session_list = Some(
            (1..=12)
                .map(|n| {
                    serde_json::from_value(json!({
                        "id": format!("session:{n}"), "title":format!("Name {n}"), "workspaceBindings":[],
                        "createdAt":"1","updatedAt":"1"
                    })).unwrap()
                })
                .collect(),
        );
        app.session_picker = Some(11);
        for (w, h) in SIZES {
            let screen = screen_rows(&app, w, h).join("\n");
            assert!(screen.contains(">   12. Name 12"), "{w}x{h}\n{screen}");
            assert!(screen.contains("末行"), "{w}x{h}\n{screen}");
            assert!(
                screen.contains(crate::renderer::expected_mark(&app)[0])
                    && screen.contains(crate::renderer::expected_mark(&app)[1]),
                "{w}x{h}\n{screen}"
            );
        }
    }
}

#[test]
fn viewport_reply_label_matches_the_user_in_color_and_weight() {
    use crate::mascot::Palette;
    use ratatui::{backend::TestBackend, style::Modifier, Terminal};
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

    let mut app = test_app();
    let mut projection = waiting_projection("pendingPlan", serde_json::Value::Null);
    projection.run.as_mut().unwrap().status = "completed".into();
    for (i, role) in ["user", "assistant"].iter().enumerate() {
        let id = format!("message:{i}");
        projection.messages.push(
            serde_json::from_value(json!({
                "messageId":id, "role":role, "content":"ABC", "filesystemReferences":[],
                "pluginSelections":[], "sequence":i+1, "createdAt":"now"
            }))
            .unwrap(),
        );
        projection.timeline.push(serde_json::from_value(json!({
            "kind":"message", "timelineId":format!("timeline:{i}"), "sequence":i+1, "messageId":id
        })).unwrap());
    }
    app.projection = Some(projection);
    // In a 10-row terminal only three transcript rows fit. Read from the question.
    app.transcript_scroll.set(Some(0));
    for (language, labels) in [
        (Language::ZhCn, ["你：", "Achbit："]),
        (Language::EnUs, ["You: ", "Achbit: "]),
    ] {
        app.host.language = language;
        for palette in [Palette::Rgb, Palette::Indexed, Palette::Mono] {
            app.appearance.palette = palette;
            for (w, h) in SIZES {
                let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
                terminal
                    .draw(|frame| app.renderer().draw(frame, &app))
                    .unwrap();
                let buffer = terminal.backend().buffer();
                // One margin and eight label cells precede both message bodies.
                let mut rows = (0..h).filter(|&y| {
                    (9..12).map(|x| buffer[(x, y)].symbol()).collect::<String>() == "ABC"
                });
                for label in labels {
                    let y = rows
                        .next()
                        .unwrap_or_else(|| panic!("{w}x{h} missing {label}ABC"));
                    let mut x = 9 - label.width() as u16;
                    assert!((1..x).all(|col| buffer[(col, y)].symbol() == " "));
                    for ch in label.chars() {
                        let cell = &buffer[(x, y)];
                        assert_eq!(cell.symbol(), ch.to_string(), "{w}x{h} {label}");
                        if ch != ' ' {
                            assert_eq!(cell.fg, palette.color([217, 182, 159]));
                            assert!(cell.modifier.contains(Modifier::BOLD));
                        }
                        x += ch.width().unwrap() as u16;
                    }
                }
            }
        }
    }
}

#[test]
fn viewport_draft_uses_a_single_guide_and_shared_wrap_width() {
    use ratatui::{backend::TestBackend, Terminal};
    for language in [Language::ZhCn, Language::EnUs] {
        for (w, h) in SIZES {
            let mut app = test_app();
            app.initialized = true;
            app.host.language = language;
            app.status = language.text("tui.ready").into();
            let first = "a".repeat(usize::from(w) - 5);
            app.push_input_text(&format!("{first}末行"));
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            term.draw(|f| app.renderer().draw(f, &app)).unwrap();
            let cursor = term.get_cursor_position().unwrap();
            let lines = screen_rows(&app, w, h);
            let draft = usize::from(cursor.y);
            assert_eq!(cursor.x, 7);
            assert_eq!(lines[draft - 1], format!(" › {first}"));
            assert_eq!(lines[draft], "   末行");
            assert_eq!(
                lines[draft - 2],
                format!(" {}", "─".repeat(usize::from(w) - 2))
            );
            let hint = lines.last().unwrap();
            assert!(hint.contains("Alt+Enter") && !hint.contains('…'), "{hint}");
            assert!(!lines
                .join("\n")
                .contains(language.text("tui.inputTitle").trim()));
        }
    }
}

#[test]
fn viewport_completed_reply_has_one_status_and_keeps_errors_visible() {
    for language in [Language::ZhCn, Language::EnUs] {
        let mut app = test_app();
        app.initialized = true;
        app.host.language = language;
        let mut sample = crate::conversation_input::fixtures::projection_value();
        let project = json!({"workspaceId":"project","displayName":"atlas-web"});
        let managed = json!({"workspaceId":"session","displayName":"managed"});
        sample["run"]["status"] = json!("completed");
        sample["workspaceBindings"] = json!([project, managed]);
        sample["sessionDirectoryIndexes"] = json!([managed]);
        app.projection = Some(serde_json::from_value(sample).unwrap());
        app.push_input_text("下一条 message");
        app.status = language.text("tui.commandAccepted").into();
        for (w, h) in SIZES {
            let lines = screen_rows(&app, w, h);
            let screen = lines.join("\n");
            assert!(
                lines[1].contains("atlas-web") && !lines[1].contains("managed"),
                "{screen}"
            );
            use ratatui::{backend::TestBackend, style::Color, Terminal};
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|frame| app.renderer().draw(frame, &app))
                .unwrap();
            let mark = &terminal.backend().buffer()[(1, h - 1)];
            assert_eq!(mark.symbol(), "✓");
            assert_eq!(mark.fg, Color::Green);
            let done = language.text("tui.turnComplete");
            assert_eq!(screen.matches(done).count(), 1, "{screen}");
            assert!(lines.last().unwrap().contains(done), "{screen}");
            assert!(
                !screen.contains(language.text("tui.commandAccepted")),
                "{screen}"
            );
            assert!(!lines.last().unwrap().contains('…'));
        }
        app.connection_error = Some("连接失败 connection failed".into());
        let lines = screen_rows(&app, 32, 10);
        assert!(lines.last().unwrap().contains("连接失败 connection failed"));
    }
}
