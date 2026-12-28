use super::*;

#[test]
fn command_completion_leaves_full_commands_text_and_existing_pickers_alone() {
    let mut app = test_app();
    for input in [
        "ordinary /he",
        " /he",
        "\t/he",
        "/help",
        "/model profile:test",
        "/he\n",
        "\n/he",
        "/unknown",
        "中文 /he",
        "@plugin",
    ] {
        app.clear_input();
        app.push_input_text(input);
        assert!(!app.command_picker_open(), "{input}");
        assert!(!app.command_completion_key(KeyCode::Tab), "{input}");
        assert!(!app.command_completion_key(KeyCode::Enter), "{input}");
        assert_eq!(app.input(), input);
    }
    app.clear_input();
    app.push_input_text("/help");
    app.backspace_input();
    assert!(app.command_picker_open());
    app.session_picker = Some(0);
    assert!(!app.command_completion_key(KeyCode::Enter));
    app.session_picker = None;
    app.model_picker = Some(ModelPicker {
        connection_id: None,
        selected: 0,
    });
    assert!(!app.command_completion_key(KeyCode::Tab));
    app.model_picker = None;
    app.agent_picker = Some(0);
    assert!(!app.command_completion_key(KeyCode::Down));
    app.agent_picker = None;
    assert!(app.command_completion_key(KeyCode::Tab));
    assert_eq!(app.input(), "/help");
}

#[test]
fn command_completion_keeps_scrolled_selection_visible_in_both_languages() {
    use ratatui::{backend::TestBackend, Terminal};
    for language in [Language::ZhCn, Language::EnUs] {
        let mut app = test_app();
        app.initialized = true;
        app.host.language = language;
        app.push_input('/');
        assert!(app.command_completion_key(KeyCode::Up));
        assert_eq!(
            app.command_picker_entries(7).last().unwrap().command,
            "/exit"
        );
        for (width, height) in [(60, 24), (32, 12)] {
            let screen = screen_rows(&app, width, height).join("\n");
            assert!(screen.contains("> /exit"), "{screen}");
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| app.renderer().draw(frame, &app))
                .unwrap();
            let cursor = terminal.get_cursor_position().unwrap();
            assert!(
                cursor.x < width && cursor.y >= height - 4 && cursor.y < height - 1,
                "{cursor:?}"
            );
        }
        assert!(app.command_completion_key(KeyCode::Down));
        assert!(app.command_picker_entries(7)[0].highlighted);
        let agents_index = COMMANDS
            .iter()
            .position(|entry| entry.0 == "/agents")
            .unwrap();
        assert!(agents_index >= 7);
        for _ in 0..agents_index {
            app.command_completion_key(KeyCode::Down);
        }
        let entries = app.command_picker_entries(7);
        assert_eq!(entries.len(), 7);
        assert!(entries.last().unwrap().highlighted);
        assert_eq!(entries.last().unwrap().command, "/agents");
        assert_eq!(
            entries.last().unwrap().description,
            language.text("tui.command.agents")
        );
        let screen = screen_rows(&app, 90, 24).join("\n");
        assert!(
            screen.contains(language.text("tui.command.agents")),
            "{screen}"
        );
        assert!(
            screen.contains(language.text("tui.commandPickerHint")),
            "{screen}"
        );
        app.command_completion_key(KeyCode::BackTab);
        app.command_completion_key(KeyCode::Enter);
        assert_eq!(app.input(), "/tasks");
        app.clear_input();
        app.push_input_text("/con");
        let commands: Vec<_> = app
            .command_picker_entries(7)
            .into_iter()
            .map(|entry| entry.command)
            .collect();
        assert_eq!(commands, vec!["/connection", "/context"]);
        app.command_completion_key(KeyCode::Down);
        app.command_completion_key(KeyCode::Tab);
        assert_eq!(app.input(), "/context");
    }
}

#[tokio::test]
async fn session_navigation_preserves_failed_targets_and_new_draft_is_isolated() {
    for (field, decision, _, _, _) in pending_decisions() {
        let mut app = test_app();
        app.host.workspace_path = Some(PathBuf::from("/startup"));
        app.host.session_id = Some("session:test".into());
        app.projection = Some(waiting_projection(field, decision));
        app.next_message_profile_id = Some("profile:old".into());
        app.push_input_text("draft");
        app.detail_preview = Some("old detail".into());
        let before = app.projection.clone();
        app.resume_session("session:missing").await;
        assert_eq!(app.projection, before);
        assert_eq!(app.input(), "draft");
        assert!(app.status.contains("daemon request failed"));
        app.new_session();
        assert!(app.projection.is_none());
        assert!(app.host.session_id.is_none());
        assert_eq!(app.host.workspace_path, Some(PathBuf::from("/startup")));
        assert!(app.input().is_empty());
        assert!(app.next_message_profile_id.is_none());
        assert!(app.detail_preview.is_none());
        assert!(app.status.contains("仍在后台运行"));
    }
}

#[test]
fn returning_from_an_agent_restores_the_parent_model_for_the_next_message() {
    for profile in [None, Some("profile:parent")] {
        let mut app = test_app();
        let mut parent = waiting_projection("pendingPlan", serde_json::Value::Null);
        parent.run = None;
        let mut child = parent.clone();
        child.session_id = "session:child".into();
        app.projection = Some(parent);
        app.next_message_profile_id = profile.map(String::from);
        app.enter_agent(child, "Researcher");
        assert_eq!(app.next_message_profile(), None);
        app.next_message_profile_id = Some("profile:child".into());
        app.back_from_agent();
        let command = app
            .contextual_input_command(app.projection().unwrap(), "continue")
            .unwrap();
        assert_eq!(command["sessionId"], "session:test");
        assert_eq!(command["profileId"].as_str(), profile);
    }
}

#[test]
fn agent_list_uses_latest_task_and_back_restores_the_main_view() {
    let mut app = test_app();
    let (field, decision, _, _, _) = pending_decisions().into_iter().next().unwrap();
    let mut main = waiting_projection(field, decision);
    main.agent_children = Some(
        serde_json::from_value(json!([
            {"agentSessionId":"session:child","displayName":"Researcher","closed":false,
                "capabilities":{"messaging":true,"continuation":true,"delegation":false}}
        ]))
        .unwrap(),
    );
    main.agent_tasks = Some(serde_json::from_value(json!([
        {"taskId":"task:one","agentSessionId":"session:child","displayName":"Researcher","text":"Inspect",
            "delivery":"async","parentRunId":"run:test","status":"completed",
            "capabilities":{"messaging":true,"continuation":true,"delegation":false}},
        {"taskId":"task:two","agentSessionId":"session:child","displayName":"Researcher","text":"Continue",
            "delivery":"async","parentRunId":"run:test","status":"running",
            "capabilities":{"messaging":true,"continuation":true,"delegation":false}}
    ])).unwrap());
    app.projection = Some(main.clone());
    app.agent_picker = Some(0);
    assert_eq!(app.agent_entries().len(), 1);
    assert!(app.agent_status().contains("1 运行中"));
    assert!(app.renderer().render_plain(&app).contains("Researcher"));
    app.input = "unfinished draft".into();
    app.transcript_scroll.set(Some(7));
    let mut child = main.clone();
    child.session_id = "session:child".into();
    app.enter_agent(child, "Researcher");
    app.input = "child view".into();
    app.back_from_agent();
    assert_eq!(app.projection().unwrap().session_id, main.session_id);
    assert_eq!(app.input(), "unfinished draft");
    assert_eq!(app.transcript_scroll.get(), Some(7));
    assert!(!app.viewing_agent());
    app.projection
        .as_mut()
        .unwrap()
        .agent_tasks
        .as_mut()
        .unwrap()[1]
        .status = achbit_kernel_client::AgentTaskStatus::Completed;
    assert!(app.agent_status().is_empty());
    assert_eq!(app.agent_entries().len(), 1);
    let parent = app.projection.as_mut().unwrap();
    parent.agent_tasks.as_mut().unwrap()[1].status = AgentTaskStatus::Failed;
    assert!(app.agent_entries()[0].1.contains("空闲"));
    let parent = app.projection.as_mut().unwrap();
    parent.agent_children.as_mut().unwrap()[0].closed = true;
    assert!(app.agent_entries()[0].1.contains("已关闭"));
}

#[tokio::test]
async fn parent_decision_entry_opens_the_child_picker_without_rewriting_a_reply() {
    let mut app = test_app();
    let (field, decision, _, _, _) = pending_decisions().into_iter().next().unwrap();
    let mut parent = waiting_projection(field, decision);
    parent.pending_plan = None;
    parent.pending_interaction = None;
    parent.pending_approval = None;
    parent.pending_agent_decisions = Some(
        serde_json::from_value(json!([{
            "agentSessionId":"session:grandchild", "displayName":"Writer", "runId":"run:child",
            "plan":{"planId":"plan:child", "revision":2}, "interactionIds":[]
        }]))
        .unwrap(),
    );
    app.projection = Some(parent.clone());
    assert!(app.action_required().unwrap().contains("子代理等待确认"));
    assert_eq!(app.agent_entries()[0].0, "session:grandchild");
    assert!(app.agent_entries()[0]
        .1
        .contains(app.language().text("agent.team.needsInput")));
    assert!(app
        .renderer()
        .render_plain(&app)
        .contains("/agent session:grandchild"));
    app.submit_line("/decision").await;
    assert_eq!(app.agent_picker, Some(0));
    assert_eq!(
        app.projection,
        Some(parent),
        "navigation never fabricates a parent Plan"
    );
}

#[test]
fn session_picker_wraps_and_plain_output_keeps_the_displayed_numbers() {
    let mut app = test_app();
    app.session_list = Some(
        (1..=12)
            .map(|number| {
                serde_json::from_value(json!({
                    "id":format!("session:{number}"), "title":format!("Title {number}"),
                    "workspaceBindings":[], "createdAt":"1", "updatedAt":"1"
                }))
                .unwrap()
            })
            .collect(),
    );
    app.session_picker = Some(0);
    app.session_picker_move(-1);
    let last_rows = app.session_picker_entries(2).collect::<Vec<_>>();
    assert!(last_rows[0].0.contains("11. Title 11"));
    assert!(last_rows[1].0.contains("12. Title 12") && last_rows[1].1);
    assert!(app.renderer().render_plain(&app).contains("12. Title 12"));
    app.session_picker_move(1);
    assert!(app.session_picker_entries(2).next().unwrap().1);
    app.close_session_picker();
    assert!(!app.session_picker_open());
    assert_eq!(
        crate::session_navigation::resolve_selector(
            Language::ZhCn,
            "12",
            app.session_list.as_deref()
        )
        .unwrap(),
        "session:12"
    );
}

#[test]
fn picker_wheel_navigation_keeps_the_hidden_document_in_place() {
    let mut app = test_app();
    app.initialized = true;
    app.detail_preview = Some(
        (0..80)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let before = screen_rows(&app, 60, 18);
    app.push_input('/');
    app.scroll_lines(true, 4);
    assert!(app.command_picker_entries(7)[1].highlighted);
    assert!(screen_rows(&app, 60, 18).join("\n").contains("> /new"));
    app.clear_input();
    assert_eq!(screen_rows(&app, 60, 18), before);
}

#[test]
fn welcome_yields_to_history_decisions_and_transient_picker_help() {
    let mut app = test_app();
    let title = app.language().text("tui.welcome.start");
    app.host.session_id = Some("session:restore".into());
    app.startup_message = Some("已提交的内容".into());
    let history = screen_rows(&app, 80, 24).join("\n");
    assert!(history.contains("已提交的内容") && !history.contains(title));
    app.startup_message = None;
    assert!(!app.welcome_draft());
    app.projection = Some(waiting_projection("pendingPlan", serde_json::Value::Null));
    assert!(!app.welcome_draft());
    app.projection = None;
    app.host.session_id = None;
    app.initialized = true;
    app.status = "保留上一次结果".into();
    app.model_picker = Some(ModelPicker {
        connection_id: None,
        selected: 0,
    });
    assert_eq!(app.status(), app.language().text("tui.modelPickerKeys"));
    app.model_picker_back();
    assert_eq!(app.status(), "保留上一次结果");
    app.session_picker = Some(0);
    assert_eq!(app.status(), app.language().text("tui.sessionsHint"));
    app.close_session_picker();
    assert_eq!(app.status(), "保留上一次结果");
    assert!(screen_rows(&app, 80, 24)
        .join("\n")
        .contains(app.language().text("tui.welcome.unbound")));
    app.connection_error = Some("无法连接".into());
    assert!(!app.welcome_draft());
    assert!(!screen_rows(&app, 80, 24).join("\n").contains(title));
}

#[tokio::test]
async fn pet_picker_is_local_and_returns_to_the_same_editor_and_reading_position() {
    use crossterm::event::{KeyEvent, KeyModifiers};
    let mut app = test_app();
    app.initialized = true;
    app.appearance.palette = crate::mascot::Palette::Indexed;
    app.push_input_text("甲乙");
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    app.terminal_key(key(KeyCode::Left), 32).await;
    let cursor = app.input_layout(32).cursor;
    app.transcript_scroll.set(Some(3));
    app.tool_detail = Some(("session:test".into(), "tool:open".into()));
    let detail = app.tool_detail.clone();
    for exit in [KeyCode::Esc, KeyCode::Enter] {
        app.terminal_key(key(KeyCode::F(4)), 32).await;
        app.terminal_key(key(KeyCode::Down), 32).await;
        app.pasted("not editor input");
        assert_eq!(app.appearance.picker, Some(1));
        assert_eq!(app.appearance.pet, 0, "preview does not apply");
        app.terminal_key(key(exit), 32).await;
        assert_eq!(app.appearance.pet, usize::from(exit == KeyCode::Enter));
        assert_eq!(app.appearance.picker, None);
        assert_eq!(app.input(), "甲乙");
        assert_eq!(app.input_layout(32).cursor, cursor);
        assert_eq!(app.transcript_scroll.get(), Some(3));
        assert_eq!(app.tool_detail, detail);
        assert!(
            app.projection.is_none(),
            "appearance must not create a Session"
        );
    }
    app.submit_line("/pet text").await;
    assert_eq!(crate::mascot::CHOICES[app.appearance.pet].id, "text");
    app.submit_line("/pet unknown").await;
    assert!(app.input_failed);
    assert_eq!(crate::mascot::CHOICES[app.appearance.pet].id, "text");
    assert_eq!(app.tool_detail, detail);
    assert_eq!(app.transcript_scroll.get(), Some(3));
    assert!(app.projection.is_none());
}

#[test]
fn retry_and_failure_details_use_shared_projection_facts() {
    let mut app = test_app();
    let mut projection = waiting_projection("pendingPlan", serde_json::Value::Null);
    projection.run.as_mut().unwrap().status = "running".into();
    projection.provider_attempts.push(
        serde_json::from_value(json!({
            "providerRequestId":"request:test","providerAttemptId":"attempt:2","attempt":2,
            "purpose":"agent","phase":"retryWaiting","runId":"run:test","updatedAt":"now"
        }))
        .unwrap(),
    );
    app.projection = Some(projection);
    assert!(app
        .renderer()
        .render_plain(&app)
        .contains("等待第 3 次尝试"));
    let error = json!({"code":"provider_transport_failed","message":"原始连接失败", "diagnostics":{
        "source":"providerTransport","phase":"send","category":"network","retryable":true,
        "causes":[{"message":"Connection refused","osCode":61}]
    }});
    let projection = app.projection.as_mut().unwrap();
    projection.run.as_mut().unwrap().status = "failed".into();
    projection.terminal_error = Some(serde_json::from_value(error.clone()).unwrap());
    projection.failure_snapshot = Some(
        serde_json::from_value(json!({
            "revision":9,"phase":"send","error":error,"providerAttemptIds":["attempt:2"],
            "toolRecordIds":["record:done"],"pendingCallIds":[],"queuedMessageIds":[]
        }))
        .unwrap(),
    );
    let text = app.renderer().render_plain(&app);
    assert!(!text.contains("等待第 3 次尝试"));
    for fact in [
        "原始连接失败",
        "Connection refused",
        "OS 61",
        "revision 9",
        "工具记录 1",
    ] {
        assert!(text.contains(fact), "{text}");
    }
}

#[test]
fn unavailable_plugin_selection_preserves_the_catalog_error() {
    let catalog: PluginCatalogProjection = serde_json::from_value(json!({"revision":"catalog:test", "plugins":[{
        "uri":"plugin://broken@mcp", "displayName":"Broken", "shortDescription":"Broken entry", "activationMediaTypes":[],
        "source":"mounted","category":"functional","contributionKind":"mcp","discovery":"default",
        "enabled":false,"available":false,"error":{"code":"plugin_manifest_invalid","message":"manifest parse failed"}
    }]})).unwrap();
    let error =
        plugin_selections_from_uris(Language::ZhCn, &catalog, &["plugin://broken@mcp".into()])
            .err()
            .unwrap();
    assert!(error.contains("plugin_manifest_invalid"));
    assert!(error.contains("manifest parse failed"));
}

fn plugin_picker_app() -> TuiApp {
    let mut app = test_app();
    app.plugin_catalog = Some(serde_json::from_value(json!({"revision":"catalog:test", "plugins":
        (1..=10).map(|index| json!({
            "uri":format!("plugin://item{index}@builtin"), "displayName":format!("Plugin {index:02}"),
            "shortDescription":"A long plugin description that must not push the selected item out of view".repeat(3),
            "activationMediaTypes":[],"source":"builtin","category":"functional",
            "contributionKind":"tool","discovery":"default","enabled":true,"available":true
        })).collect::<Vec<_>>()
    })).unwrap());
    app.push_input('@');
    app
}

#[tokio::test]
async fn client_repair_mentions_refresh_once_and_keep_the_selected_plugin() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::time::{timeout, Duration};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut app = test_app();
    app.client = HttpKernelClient::new(
        achbit_kernel_client::KernelClientConfig::new(format!(
            "http://{}",
            listener.local_addr().unwrap()
        ))
        .with_host_shell_token(format!("achost_{}", "01".repeat(32))),
    )
    .unwrap();
    let item = |id: &str, enabled: bool| {
        json!({
            "uri": format!("plugin://{id}@builtin"), "displayName":format!("Plugin {id}"),
            "shortDescription":"Test tool","activationMediaTypes":[],"source":"builtin",
            "category":"functional","contributionKind":"tool","discovery":"default",
            "enabled":enabled,"available":enabled
        })
    };
    app.plugin_catalog = Some(
        serde_json::from_value(json!({
            "revision":"old", "plugins":[item("first", true), item("second", false)]
        }))
        .unwrap(),
    );
    let listener = &listener;
    let respond = |payload: serde_json::Value| async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut lines = BufReader::new(&mut socket).lines();
        assert!(lines
            .next_line()
            .await
            .unwrap()
            .unwrap()
            .starts_with("GET /api/conversation/plugins?"));
        while lines
            .next_line()
            .await
            .unwrap()
            .is_some_and(|line| !line.is_empty())
        {}
        let body = payload.to_string();
        socket.write_all(format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()
        ).as_bytes()).await.unwrap();
    };
    app.push_input_text("草稿 @Pl");
    app.background_poll().await;
    app.push_input('u');
    app.plugin_picker_move(1);
    let changed = json!({"ok":true,"data":{"revision":"new","plugins":[
        item("added",true),item("first",false),item("second",true)
    ]}});
    timeout(Duration::from_secs(3), async {
        respond(changed).await;
        loop {
            app.background_poll().await;
            if app.plugin_picker_entries(5).len() == 3 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("opening @ should refresh the plugin catalog");
    let rows = app.plugin_picker_entries(5);
    assert!(rows[2].highlighted && rows[2].uri == "plugin://second@builtin");
    assert!(rows[1].short_description.contains("Plugin first"));
    app.push_input('g');
    app.background_poll().await;
    assert!(timeout(Duration::from_millis(100), listener.accept())
        .await
        .is_err());
    app.plugin_picker_move(2);
    assert!(app.plugin_picker_select());
    assert_eq!(app.input(), "草稿 @Plugin second ");
    app.push_input_text("@Plug");
    assert!(app.plugin_picker_select());
    assert_eq!(app.input(), "草稿 @Plugin second @Plug");
    app.background_poll().await;
    timeout(Duration::from_secs(3), async {
        respond(json!({"ok":true,"data":{"revision":"","plugins":[]}})).await;
        loop {
            app.background_poll().await;
            if app.status().contains("plugin catalog revision is invalid") {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("a new @ should refresh and expose the original error");
    assert!(app.plugin_picker_select());
    assert_eq!(app.input(), "草稿 @Plugin second @Plug");
    app.clear_input();
    app.push_input_text("@Pl");
    assert!(app.plugin_picker_select());
    assert_eq!(app.input(), "@Pl");
    app.background_poll().await;
    timeout(Duration::from_secs(3), async {
        respond(json!({"ok":true,"data":{"revision":"removed","plugins":[item("first",true)]}}))
            .await;
        while app.plugin_picker_entries(5).len() != 1 {
            app.background_poll().await;
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the old selected plugin was removed");
    assert!(!app.plugin_picker_entries(5)[0].highlighted);
    assert!(app.plugin_picker_select());
    assert_eq!(app.input(), "@Pl");
    app.plugin_picker_move(1);
    assert!(app.plugin_picker_select());
    assert_eq!(app.input(), "@Plugin first ");
    app.clear_input();
    timeout(Duration::from_secs(3), async {
        let fresh = json!({"ok":true,"data":{"revision":"plain","plugins":[item("plain",true)]}});
        tokio::join!(respond(fresh), app.submit_line("@Plugin plain"));
    })
    .await
    .expect("plain @ selection should see the new catalog");
    assert!(app.selected_plugin_labels().contains(&"Plugin plain"));
    app.clear_input();
    app.push_input_text("@Pl");
    assert!(app.plugin_picker_select());
    assert_eq!(app.input(), "@Pl");
    timeout(Duration::from_secs(3), async {
        respond(json!({"ok":true,"data":{"revision":"early","plugins":[item("first",true),item("plain",true)]}})).await;
        while app.plugin_picker_open() {
            app.background_poll().await;
            tokio::task::yield_now().await;
        }
    }).await.expect("a fast confirmation should bind the same URI after reordering");
    assert_eq!(app.input(), "@Plugin plain ");
    app.clear_input();
    app.push_input_text("@Pl");
    assert!(app.plugin_picker_select());
    app.push_input('u');
    timeout(Duration::from_secs(3), async {
        respond(json!({"ok":true,"data":{"revision":"edit","plugins":[item("first",true)]}})).await;
        while app.plugin_picker_entries(5).len() != 1 {
            app.background_poll().await;
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("editing a query should withdraw the pending choice");
    assert_eq!(app.input(), "@Plu");
}

#[tokio::test]
async fn pet_picker_hides_plugin_choices_until_the_editor_regains_focus() {
    use crossterm::event::{KeyEvent, KeyModifiers};
    let mut app = plugin_picker_app();
    app.initialized = true;
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    app.terminal_key(key(KeyCode::Down), 120).await;
    let before = screen_rows(&app, 120, 30);
    assert!(before.join("\n").contains("> Plugin 02"));
    app.terminal_key(key(KeyCode::F(4)), 120).await;
    let during = screen_rows(&app, 120, 30).join("\n");
    assert!(
        during.contains(app.language().text("tui.pet.title")),
        "{during}"
    );
    assert!(!during.contains("Plugin 0"), "{during}");
    assert_eq!(during.matches("Esc").count(), 1);
    app.terminal_key(key(KeyCode::Esc), 120).await;
    assert_eq!(screen_rows(&app, 120, 30), before);
}

#[test]
fn plugin_picker_keeps_ninth_and_wrapped_selection_visible_and_selectable() {
    let mut app = plugin_picker_app();
    for _ in 0..8 {
        app.plugin_picker_move(1);
    }
    for (delta, name) in [
        (0, "Plugin 09"),
        (1, "Plugin 10"),
        (1, "Plugin 01"),
        (-1, "Plugin 10"),
    ] {
        app.plugin_picker_move(delta);
        let entries = app.plugin_picker_entries(8);
        assert_eq!(entries.iter().filter(|entry| entry.highlighted).count(), 1);
        assert!(entries
            .iter()
            .any(|entry| entry.highlighted && entry.display_name == name));
        for height in [12, 24] {
            let text = screen_rows(&app, 60, height).join("\n");
            assert!(text.contains(&format!("> {name}")), "{height}: {text}");
        }
    }
    app.plugin_picker_move(-1);
    assert!(app.plugin_picker_select());
    assert_eq!(app.input.draft.plugins().count(), 1);
    assert_eq!(
        app.input.draft.plugins().next().unwrap().uri,
        "plugin://item9@builtin"
    );
    assert_eq!(app.input(), "@Plugin 09 ");
}

fn navigation_app(lang: Language) -> TuiApp {
    let mut app = test_app();
    app.initialized = true;
    app.host.language = lang;
    app.push_input_text("keep draft");
    let mut projection = waiting_projection("pendingPlan", serde_json::Value::Null);
    projection.run.as_mut().unwrap().status = "completed".into();
    for turn in 1..=12 {
        let message_id = format!("message:{turn}");
        projection.messages.push(
            serde_json::from_value(json!({
                "messageId":message_id, "sequence":turn, "role":"user",
                "content":format!("Q-{turn:02}\n{}", "调整导航布局 ".repeat(12)),
                "createdAt":"now", "filesystemReferences":[], "pluginSelections":[]
            }))
            .unwrap(),
        );
        projection.timeline.push(serde_json::from_value(json!({
            "kind":"message","timelineId":format!("item:{turn}"),"messageId":message_id,"sequence":turn
        })).unwrap());
    }
    app.projection = Some(projection);
    app
}

#[tokio::test]
async fn turn_navigation_jumps_to_visual_rows_and_restores_live_follow() {
    use crossterm::event::{KeyEvent, KeyModifiers};
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    for language in [Language::EnUs, Language::ZhCn] {
        let mut app = navigation_app(language);
        let latest = screen_rows(&app, 80, 23).join("\n");
        assert!(latest.contains("F3") && !latest.contains("F6"), "{latest}");
        app.terminal_key(key(KeyCode::F(3)), 74).await;
        app.terminal_key(key(KeyCode::Home), 74).await;
        app.terminal_key(key(KeyCode::Down), 74).await;
        app.pasted("not editor input");
        let menu = screen_rows(&app, 36, 16).join("\n");
        assert!(menu.contains("2. Q-02"), "{menu}");
        app.terminal_key(key(KeyCode::Enter), 30).await;
        let first = screen_rows(&app, 36, 16);
        assert!(first[2].contains("Q-02"), "{first:?}");
        assert!(first
            .iter()
            .any(|line| line.contains("F6") && line.contains(language.text("tui.turnComplete"))));
        app.terminal_key(key(KeyCode::F(3)), 30).await;
        app.terminal_key(key(KeyCode::Esc), 30).await;
        assert_eq!(screen_rows(&app, 36, 16), first);
        app.terminal_key(key(KeyCode::F(6)), 30).await;
        assert_eq!(screen_rows(&app, 80, 23).join("\n"), latest);
        assert_eq!(app.input(), "keep draft");
        assert_eq!(app.transcript_scroll.get(), None);
    }
}

#[test]
fn turn_navigation_clicks_use_the_current_frame_and_ignore_covered_controls() {
    fn at(lines: &[String], text: &str) -> (u16, u16) {
        lines
            .iter()
            .enumerate()
            .find_map(|(row, line)| {
                let (before, _) = line.split_once(text)?;
                Some((ratatui::text::Span::raw(before).width() as u16, row as u16))
            })
            .unwrap_or_else(|| panic!("missing {text} in {lines:?}"))
    }
    for language in [Language::ZhCn, Language::EnUs] {
        let mut app = navigation_app(language);
        let bottom = screen_rows(&app, 92, 24);
        let (x, y) = at(&bottom, "F3");
        app.turn_click(x, y);
        app.scroll_lines(false, 4);
        assert_eq!(app.turn_selection.get(), Some(10));
        assert_eq!(app.transcript_scroll.get(), None);
        let menu = screen_rows(&app, 92, 24);
        at(&menu, "› 11. Q-11");
        // Select a turn above the final viewport so a jump detaches from the live tail.
        for _ in 0..7 {
            app.scroll_lines(false, 4);
        }
        let menu = screen_rows(&app, 92, 24);
        let (x, y) = at(&menu, "› 4. Q-04");
        app.turn_click(x, y);
        let reading = screen_rows(&app, 92, 24);
        assert!(reading[2].contains("Q-04"), "{reading:?}");
        let (x, y) = at(&reading, "F6");
        let position = app.transcript_scroll.get();
        assert!(position.is_some());
        app.appearance.picker = Some(app.appearance.pet);
        assert!(!screen_rows(&app, 92, 24).join("\n").contains("F6"));
        app.turn_click(x, y);
        assert_eq!(app.transcript_scroll.get(), position);
        app.appearance.picker = None;
        let narrow = screen_rows(&app, 36, 16);
        app.turn_click(x, y);
        assert_eq!(screen_rows(&app, 36, 16), narrow);
        let (x, y) = at(&narrow, "F6");
        app.turn_click(x, y);
        assert_eq!(app.transcript_scroll.get(), None);
        assert_eq!(screen_rows(&app, 92, 24), bottom);
        assert_eq!(app.input(), "keep draft");
    }
}

#[test]
fn turn_navigation_keeps_shortcuts_complete_in_narrow_windows() {
    for language in [Language::ZhCn, Language::EnUs] {
        let mut app = navigation_app(language);
        screen_rows(&app, 80, 20);
        app.scroll_content(false);
        for width in 24..=88 {
            let rows = screen_rows(&app, width, 16);
            let dock = &rows[11];
            assert!(dock.contains(language.text("tui.turnComplete")), "{dock}");
            assert!(dock.contains("F6"), "{dock}");
            assert!(!dock.contains("F…"), "{dock}");
            let input = &rows[12];
            assert!(!input.contains('…'), "width {width}: {input}");
        }
    }
}

#[test]
fn modal_pickers_keep_the_last_choice_near_the_draft_and_teach_keys_only_in_the_footer() {
    fn check(app: &TuiApp, title: &str, target: &str) {
        for (width, height) in super::viewport::SIZES {
            let rows = screen_rows(app, width, height);
            let screen = rows.join("\n");
            let row = |item: &str| {
                rows.iter()
                    .position(|line| line.contains(item))
                    .unwrap_or_else(|| panic!("missing {item}: {screen}"))
            };
            assert!(
                (1..=3).contains(&row("保留 draft").saturating_sub(row(target))),
                "{screen}"
            );
            assert!(screen.contains("末行"), "{screen}");
            if height > 10 {
                assert_eq!(screen.matches(title).count(), 1, "{screen}");
            }
            for key in ["Enter", "Esc"] {
                assert_eq!(screen.matches(key).count(), 1, "{screen}");
                assert!(rows.last().unwrap().contains(key), "{screen}");
            }
        }
    }
    for language in [Language::ZhCn, Language::EnUs] {
        let mut app = test_app();
        app.initialized = true;
        app.host.language = language;
        app.push_input_text("保留 draft\nCheck CSV\n核对导出\n末行");
        app.model_profiles = (1..=8).map(|number| {
            serde_json::from_value(json!({
                "id":format!("profile:{number}"), "connectionId":"atlas", "name":format!("Model {number}"),
                "model":"atlas", "kind":"chat","providerFlavor":"openai","enabled":true
            })).unwrap()
        }).collect();
        app.model_picker = Some(ModelPicker {
            connection_id: Some("atlas".into()),
            selected: 0,
        });
        app.model_picker_move(-1);
        check(&app, app.model_picker_title(), "> Model 8");
        app.model_picker = None;
        app.session_list = Some(vec![serde_json::from_value(json!({
            "id":"session:standalone", "title":"Dialog", "workspaceBindings":[],
            "createdAt":"1", "updatedAt":"1"
        }))
        .unwrap()]);
        app.session_picker = Some(0);
        check(&app, language.text("tui.sessionsTitle"), ">   1. Dialog");
        app.session_picker = None;
        let mut projection: achbit_kernel_client::SessionProjection =
            serde_json::from_value(crate::conversation_input::fixtures::projection_value())
                .unwrap();
        projection.agent_children = Some(
            serde_json::from_value(json!([{
                "agentSessionId":"session:child", "displayName":"Researcher", "closed":false,
                "capabilities":{"messaging":true,"continuation":true,"delegation":false}
            }]))
            .unwrap(),
        );
        app.projection = Some(projection);
        app.agent_picker = Some(0);
        check(&app, language.text("agent.team.title"), "> 1. Researcher");
    }
}
