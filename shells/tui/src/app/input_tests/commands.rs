use super::*;

#[tokio::test]
async fn local_commands_cover_unicode_whitespace_and_retain_the_unsent_draft() {
    for separator in [" ", "\t", "　", "\t　 "] {
        let mut app = test_app();
        app.push_input_text("keep my draft");
        app.submit_line(&format!("/storage{separator}invalid"))
            .await;
        assert_eq!(
            app.detail_preview().as_deref(),
            Some(app.language().text("terminal.storageUsage"))
        );
        for (name, argument, usage) in [
            ("branch", "message:missing", "cli.branchUsage"),
            ("around", "session:only", "tui.historyUsage"),
            ("search-next", "-1 query", "tui.historyUsage"),
            ("open", "workspace:only", "tui.openUsage"),
            ("agent", "nobody", "tui.agentNotFound"),
            ("attach", "", "tui.attachUsage"),
            ("detach", "", "tui.detachUsage"),
        ] {
            let line = format!("/{name}{separator}{argument}");
            assert!(app.submit_line(&line).await);
            assert_eq!(app.status(), app.language().text(usage), "{line}");
        }
        for command in ["quit", "cancel", "new", "clear"] {
            let line = format!("/{command}{separator}unexpected");
            assert!(app.submit_line(&line).await);
            assert_eq!(
                app.status(),
                app.language()
                    .format("terminal.noArguments", &[command.into()])
            );
        }
        assert_eq!(app.input(), "keep my draft");
        assert!(app.projection().is_none());
    }
}

#[tokio::test]
async fn open_tool_details_follow_live_output_without_a_new_revision() {
    let mut app = test_app();
    let mut projection = waiting_projection("pendingPlan", serde_json::Value::Null);
    projection.activities.push(serde_json::from_value(serde_json::json!({
        "activityId":"tool:live", "kind":"tool", "status":"active", "label":"bash",
        "runId":"run:test", "callId":"call:live", "sequence":1,
        "liveOutput":{"stdout":"first", "stderr":"", "stdoutBytes":5,"stderrBytes":0,"truncated":false}
    })).unwrap());
    app.projection = Some(projection);
    app.submit_line("/tool tool:live").await;
    assert!(app.detail_preview().unwrap().contains("first"));
    let current = app.projection.as_mut().unwrap();
    let revision = current.revision;
    current
        .activities
        .last_mut()
        .unwrap()
        .live_output
        .as_mut()
        .unwrap()
        .stdout = "second".into();
    assert!(app.detail_preview().unwrap().contains("second"));
    assert_eq!(app.projection.as_ref().unwrap().revision, revision);
    app.submit_line("/help").await;
    assert!(app.detail_preview().unwrap().contains("AC 命令"));
    assert!(!app.detail_preview().unwrap().contains("second"));
    app.submit_line("/close").await;
    assert!(app.detail_preview().is_none());
}

#[tokio::test]
async fn language_command_saves_through_shared_settings_before_changing_the_view() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut app = test_app();
    app.projection = Some(waiting_projection("pendingPlan", serde_json::Value::Null));
    app.push_input_text("Keep this draft 原文");
    let projection = app.projection.clone();
    for (choice, accepted, expected) in [
        ("en-US", true, Language::EnUs),
        ("zh-CN", true, Language::ZhCn),
        ("en-US", false, Language::ZhCn),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        app.client = HttpKernelClient::new(
            achbit_kernel_client::KernelClientConfig::new(format!(
                "http://{}",
                listener.local_addr().unwrap()
            ))
            .with_host_shell_token(format!("achost_{}", "01".repeat(32))),
        )
        .unwrap();
        app.submit_line("/help").await;
        let server = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0_u8; 4096];
            let (start, length) = loop {
                let count = socket.read(&mut buffer).await.unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&buffer[..count]);
                if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..end]);
                    assert!(headers.starts_with("PATCH /api/user-settings HTTP/1.1"));
                    let length: usize = headers
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse().unwrap())
                        })
                        .unwrap();
                    break (end + 4, length);
                }
            };
            while request.len() < start + length {
                let count = socket.read(&mut buffer).await.unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&buffer[..count]);
            }
            let patch: serde_json::Value =
                serde_json::from_slice(&request[start..start + length]).unwrap();
            assert_eq!(
                patch,
                json!({ "patches": { "workbench.language": choice } })
            );
            let response = if accepted {
                json!({ "ok": true, "data": {
                    "settings": { "workbench.language": choice, "gui.colorTheme": "dark" },
                    "changedKeys": ["workbench.language"], "activation": "immediate"
                } })
            } else {
                json!({ "ok": false, "message": "settings write failed" })
            }
            .to_string();
            socket.write_all(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                response.len()
            ).as_bytes()).await.unwrap();
        };
        let command = format!("/language {choice}");
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(server, app.submit_line(&command))
        })
        .await
        .expect("language setting request finishes");
        assert_eq!(app.language(), expected);
        assert_eq!(
            app.projection, projection,
            "language changes do not rewrite the conversation"
        );
        assert_eq!(app.input(), "Keep this draft 原文");
        if accepted {
            assert!(
                app.detail_preview.is_none(),
                "dismiss stale translated help"
            );
            assert_eq!(app.status, expected.text("tui.language.changed"));
            let screen = screen_rows(&app, 90, 24).join("\n");
            assert!(
                screen.contains(expected.text("tui.language.changed")),
                "{screen}"
            );
            app.submit_line("/help").await;
            assert_eq!(
                app.detail_preview.as_deref(),
                Some(expected.text("tui.commandHelp"))
            );
        } else {
            assert!(app.status.contains("settings write failed"));
            assert!(app.detail_preview.is_some());
        }
    }
}

#[tokio::test]
async fn command_completion_accepts_text_without_executing_or_consuming_plugins() {
    for key in [KeyCode::Tab, KeyCode::Enter] {
        let mut app = test_app();
        app.input.draft.extra_plugins.push(PluginSelectionInput {
            selection_id: "selection:test".into(),
            uri: "plugin://test@builtin".into(),
            label: "Test plugin".into(),
        });
        app.push_input_text("/he");
        let entries = app.command_picker_entries(7);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].command, "/help");
        assert!(app.command_completion_key(key));
        assert_eq!(app.input(), "/help");
        assert!(app.detail_preview().is_none());
        assert!(app.projection().is_none());
        assert_eq!(app.selected_plugin_labels(), vec!["Test plugin"]);
        assert!(!app.command_picker_open());
        assert!(!app.command_completion_key(KeyCode::Enter));
        let input = app.take_input();
        assert!(app.submit_line(&input).await);
        assert!(app.detail_preview().unwrap().contains("AC 命令"));

        app.push_input_text("/att");
        assert!(app.command_completion_key(key));
        assert_eq!(app.input(), "/attach ");
        app.push_input_text("/tmp/项目");
        assert!(!app.command_picker_open());
        assert_eq!(app.take_input(), "/attach /tmp/项目");
    }
}

#[test]
fn command_completion_dismisses_and_resets_with_the_draft() {
    let mut app = test_app();
    app.push_input('/');
    assert!(app.command_picker_open());
    assert!(app.command_completion_key(KeyCode::Esc));
    assert_eq!(app.input(), "/");
    assert!(!app.command_picker_open());
    app.push_input('h');
    assert!(app.command_picker_open());
    app.clear_input();
    assert!(!app.command_picker_open());
    assert_eq!(app.input(), "");
    app.push_input_text("/con");
    assert_eq!(app.take_input(), "/con");
    assert!(!app.command_picker_open());
    app.push_input_text("/ta");
    app.new_session();
    assert_eq!(app.input(), "");
    assert!(!app.command_picker_open());
}

#[tokio::test]
async fn completion_orders_recent_frequent_commands_but_completion_does_not_record_use() {
    let mut app = test_app();
    app.submit_line("/tasks").await;
    app.submit_line("/tasks").await;
    app.submit_line("/context").await;
    app.push_input('/');
    let names: Vec<_> = app
        .command_picker_entries(7)
        .into_iter()
        .map(|entry| entry.command)
        .collect();
    assert_eq!(&names[..3], &["/tasks", "/context", "/help"]);
    app.clear_input();
    app.push_input_text("/he");
    app.command_completion_key(KeyCode::Tab);
    app.clear_input();
    app.push_input('/');
    assert_eq!(app.command_picker_entries(7)[0].command, "/tasks");
    app.clear_input();
    app.push_input_text("/con");
    assert_eq!(app.command_picker_entries(7)[0].command, "/context");
    app.command_completion_key(KeyCode::Enter);
    assert_eq!(app.input(), "/context");
    assert!(app.context_open()); // completion did not execute /context again
    assert!(app.projection().is_none());
    let mut fresh = test_app();
    fresh.push_input('/');
    assert_eq!(fresh.command_picker_entries(7)[0].command, "/help");
}
