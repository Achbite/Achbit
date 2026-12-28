use super::*;

#[tokio::test]
async fn language_help_and_invalid_choices_do_not_submit_a_conversation() {
    let mut app = test_app();
    app.push_input_text("/lang");
    assert_eq!(app.command_picker_entries(7)[0].command, "/language");
    app.clear_input();
    app.submit_line("/language").await;
    let help = app.detail_preview.as_deref().unwrap();
    assert!(help.contains("/language en-US"));
    assert!(help.contains("/language zh-CN"));
    app.submit_line("/language fr-FR").await;
    assert_eq!(app.language(), Language::ZhCn);
    assert_eq!(
        app.status,
        Language::ZhCn.format("tui.languageInvalid", &["fr-FR".into()])
    );
    assert!(app.projection.is_none());
}

#[tokio::test]
async fn font_choices_are_local_ui_and_do_not_create_a_conversation() {
    let mut app = test_app();
    app.push_input_text("/fon");
    assert!(app.command_completion_key(KeyCode::Tab));
    assert_eq!(app.take_input(), "/font");
    assert!(app.submit_line("/font").await);
    assert!(app.detail_preview().unwrap().contains("/font compact-kai"));
    assert!(app.submit_line("/font unavailable").await);
    assert!(app.status().contains("unavailable"));
    assert_eq!(
        app.input(),
        "/font unavailable",
        "failed command stays editable"
    );
    assert!(app.projection().is_none());
}

#[test]
fn pending_plain_input_queues_while_explicit_reply_keeps_decision_semantics() {
    for (field, decision, command_type, response_field, expected) in pending_decisions() {
        let projection = waiting_projection(field, decision);
        let mut app = test_app();
        app.next_message_profile_id = Some("profile:next".into());
        let ordinary = app.contextual_input_command(&projection, "1").unwrap();
        assert_eq!(ordinary["type"], "message.submit");
        assert_eq!(ordinary["runId"], "run:test");
        assert_eq!(ordinary["text"], "1");
        assert!(ordinary.get("profileId").is_none());
        let reply = app
            .contextual_input_command(&projection, "/reply 1")
            .unwrap();
        assert_eq!(reply["type"], command_type);
        assert_eq!(reply[response_field], expected);
        if field == "pendingPlan" {
            let revision = app
                .contextual_input_command(&projection, "/reply clarify scope")
                .unwrap();
            assert_eq!(
                revision["response"],
                json!({"kind":"requestRevision","text":"clarify scope"})
            );
        }
    }
}

#[test]
fn decision_dock_keeps_reply_visible_in_narrow_terminal_without_changing_facts() {
    use ratatui::{backend::TestBackend, Terminal};
    for (field, decision, _, _, _) in pending_decisions() {
        let mut app = test_app();
        app.initialized = true;
        app.projection = Some(waiting_projection(field, decision));
        app.next_message_profile_id = Some("profile:next".into());
        app.push_input_text("中文输入最后一行");
        let before = app.projection.clone();
        let mut terminal = Terminal::new(TestBackend::new(60, 22)).unwrap();
        terminal
            .draw(|frame| app.renderer().draw(frame, &app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text = buffer
            .content
            .chunks(60)
            .map(|row| {
                let mut line = String::new();
                let mut column = 0;
                while column < row.len() {
                    let symbol = row[column].symbol();
                    line.push_str(symbol);
                    column += ratatui::text::Span::raw(symbol).width().max(1);
                }
                line
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("/reply"), "{text}");
        assert!(text.contains("/decision"), "{text}");
        assert!(text.contains("中文输入最后一行"), "{text}");
        assert!(text.contains("profile:current"), "{text}");
        assert!(text.contains("下次 profile:next"), "{text}");
        let cursor = terminal.get_cursor_position().unwrap();
        assert!(cursor.x < 59 && cursor.y == 19, "{cursor:?}");
        assert_eq!(
            app.projection, before,
            "rendering must not mutate Session facts"
        );
    }
}

#[tokio::test]
async fn detail_views_stop_at_the_rendered_bottom_and_reflow_after_resize() {
    for language in [Language::ZhCn, Language::EnUs] {
        let mut app = test_app();
        app.host.language = language;
        app.submit_line("/help").await;
        let top = screen_rows(&app, 60, 18);
        assert!(top
            .join("\n")
            .contains(language.text("tui.commandHelp").lines().next().unwrap()));
        app.scroll_lines(true, u16::MAX);
        let bottom = screen_rows(&app, 60, 18);
        assert!(bottom.join("\n").contains("/quit"));
        assert_ne!(top, bottom);
        for _ in 0..5 {
            app.scroll_content(true);
            assert_eq!(screen_rows(&app, 60, 18), bottom);
        }
        let resized = screen_rows(&app, 140, 26);
        assert!(resized.join("\n").contains("/quit"));
        app.scroll_content(true);
        assert_eq!(screen_rows(&app, 140, 26), resized);
        app.scroll_lines(false, u16::MAX);
        assert_eq!(screen_rows(&app, 60, 18), top);

        for command in ["/context", "/tasks", "/font"] {
            app.submit_line(command).await;
            let visible = screen_rows(&app, 140, 50);
            app.scroll_lines(true, u16::MAX);
            assert_eq!(screen_rows(&app, 140, 50), visible, "{command}");
        }
    }
}

#[test]
fn long_detail_scrolls_past_65535_visual_rows_and_back() {
    let mut app = test_app();
    app.detail_preview = Some(format!("first\n{}last", "middle\n".repeat(66000)));
    assert!(screen_rows(&app, 60, 18).join("\n").contains("first"));
    for _ in 0..2 {
        app.scroll_lines(true, u16::MAX);
    }
    assert!(screen_rows(&app, 60, 18).join("\n").contains("last"));
    for _ in 0..2 {
        app.scroll_lines(false, u16::MAX);
    }
    assert!(screen_rows(&app, 60, 18).join("\n").contains("first"));
}

#[test]
fn detail_pages_overlap_by_one_visible_row_and_keep_file_truncation_visible() {
    let mut app = test_app();
    app.detail_preview = Some(
        (0..60)
            .map(|i| format!("row-{i:02} 中文内容"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let before = screen_rows(&app, 60, 18);
    let last = before
        .iter()
        .filter(|line| line.contains("row-"))
        .last()
        .unwrap()
        .clone();
    app.scroll_content(true);
    let after = screen_rows(&app, 60, 18);
    assert_eq!(
        after.iter().find(|line| line.contains("row-")).unwrap(),
        &last
    );
    app.detail_preview = None;
    app.resource_preview = Some(
        serde_json::from_value(json!({
            "workspaceId":"workspace:test", "logicalPath":"文本.txt", "content":"最后一行",
            "sizeBytes":99, "startLine":1, "endLine":1, "nextByte":50, "truncated":true
        }))
        .unwrap(),
    );
    let screen = screen_rows(&app, 60, 18).join("\n");
    assert!(screen.contains("最后一行"));
    assert!(screen.contains("/next"));
}

#[test]
fn welcome_reflows_without_mutating_or_moving_the_draft() {
    use ratatui::{backend::TestBackend, Terminal};
    for language in [Language::ZhCn, Language::EnUs] {
        let mut app = test_app();
        app.host.language = language;
        app.host.workspace_path = Some(PathBuf::from("/work/very-long/example/研究台"));
        app.push_input_text("draft 草稿");
        for (width, height) in [(150, 26), (80, 24), (38, 22), (20, 8)] {
            app.initialized = false;
            let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
            term.draw(|f| app.renderer().draw(f, &app)).unwrap();
            let cursor = term.get_cursor_position().unwrap();
            let startup = screen_rows(&app, width, height).join("\n");
            app.initialized = true;
            term.draw(|f| app.renderer().draw(f, &app)).unwrap();
            assert_eq!(cursor, term.get_cursor_position().unwrap());
            assert_eq!(app.input(), "draft 草稿");
            assert!(app.projection().is_none());
            if width >= 38 {
                let ready = screen_rows(&app, width, height);
                assert!(startup.contains(language.text("tui.welcome.draft")));
                assert!(ready[0].contains(language.text("tui.ready")));
                assert!(ready.iter().any(|r| r.contains("研究台")));
                assert!(ready.iter().any(|r| r.contains("/sessions")));
                assert!(ready.iter().any(|r| r.contains("/model")));
                let placeholder = language.text("tui.inputTitle").trim();
                assert!(!ready.join("\n").contains(placeholder));
                assert!(ready.iter().any(|row| row == " › draft 草稿"), "{ready:?}");
                let mut empty = test_app();
                empty.host.language = language;
                empty.initialized = true;
                let empty = screen_rows(&empty, width, height);
                assert!(
                    empty.iter().any(|row| row == &format!(" › {placeholder}")),
                    "{empty:?}"
                );
                let logo = ready
                    .iter()
                    .position(|row| row.contains(crate::renderer::expected_mark(&app)[0]))
                    .unwrap();
                let guide = ready
                    .iter()
                    .position(|row| row.contains(language.text("tui.welcome.start")))
                    .unwrap();
                assert_eq!(logo == guide, width >= 74, "{}", ready.join("\n"));
            }
        }
    }
}

#[test]
fn ready_draft_header_and_grapheme_deletion_match_the_visible_state() {
    let mut app = test_app();
    assert!(screen_rows(&app, 60, 18)[0].contains("初始化"));
    app.initialized = true;
    assert!(screen_rows(&app, 60, 18)[0].contains("就绪"));
    app.push_input_text("中文e\u{301}👩‍💻");
    app.backspace_input();
    assert_eq!(app.input(), "中文e\u{301}");
    app.backspace_input();
    assert_eq!(app.input(), "中文");
    app.push_input_text("\n中");
    app.backspace_input();
    app.backspace_input();
    assert_eq!(app.input(), "中文");
    assert!(app.projection().is_none());
}

#[test]
fn footer_uses_one_row_and_prioritizes_status_in_both_languages() {
    for language in [Language::ZhCn, Language::EnUs] {
        let mut app = test_app();
        app.host.language = language;
        app.initialized = true;
        app.status = language.text("tui.ready").to_string();
        for width in [32, 100] {
            let rows = screen_rows(&app, width, 24);
            let footer = rows.last().unwrap();
            assert!(
                footer.trim_start().starts_with(language.text("tui.ready")),
                "{footer}"
            );
            assert_eq!(footer.matches("/help").count(), 1, "{footer}");
            assert!(rows[22].trim().is_empty(), "{:?}", rows[22]);
            app.status = "连接失败 connection failed".to_string();
            let rows = screen_rows(&app, width, 24);
            assert!(rows[23].contains("连接失败 connection"), "{:?}", rows[23]);
            app.status = language.text("tui.ready").to_string();
        }
    }
}

#[test]
fn wheel_reading_stays_detached_until_reaching_latest() {
    let mut app = test_app();
    assert_eq!(app.transcript_offset(100), 100);
    app.scroll_lines(false, 4);
    assert_eq!(app.transcript_offset(120), 96);
    app.scroll_lines(true, 4);
    assert_eq!(app.transcript_offset(120), 100);
    app.scroll_lines(true, 24);
    assert_eq!(app.transcript_offset(140), 140);
}

#[test]
fn transcript_renders_user_lines_and_markdown_without_repeating_run_activities() {
    let mut app = test_app();
    let mut projection = waiting_projection("pendingPlan", serde_json::Value::Null);
    projection.run.as_mut().unwrap().status = "completed".into();
    for (index, (role, content)) in [
        ("user", "第一行\n\n**原样保留**"),
        ("assistant", "## 能力\n\n- **读文件**\n- 跑测试\n\n完成"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("message:{index}");
        projection.messages.push(serde_json::from_value(json!({"messageId":id,"role":role,"content":content,"filesystemReferences":[],"pluginSelections":[],"sequence":index + 1,"createdAt":"now"})).unwrap());
        projection.timeline.push(serde_json::from_value(json!({"kind":"message","timelineId":format!("timeline:{index}"),"sequence":index + 1,"messageId":id})).unwrap());
    }
    projection.activities.push(serde_json::from_value(json!({"activityId":"run:test","kind":"run","status":"completed","label":"Agent run","runId":"run:test","sequence":1})).unwrap());
    app.projection = Some(projection);
    let before = app.projection.clone();
    app.appearance.palette = crate::mascot::Palette::Mono;
    for width in [60, 120] {
        let rows = screen_rows(&app, width, 30);
        let text = rows.join("\n");
        assert!(text.contains("✓ 本轮完成"), "{text}");
        assert!(
            text.contains("你：第一行\n\n         **原样保留**"),
            "{text}"
        );
        assert!(
            text.contains("Achbit：能力\n\n         • 读文件\n         • 跑测试"),
            "{text}"
        );
        assert!(!text.contains("**读文件**"));
        assert!(!text.contains("run [completed]"));
        assert!(!text.contains("⠋"));
    }
    assert_eq!(app.projection, before);
}

#[test]
fn compact_role_and_two_row_brand_in_a_terminal_buffer() {
    let mut app = test_app();
    let mut projection = waiting_projection("pendingPlan", serde_json::Value::Null);
    projection.messages.push(serde_json::from_value(json!({"messageId":"q","role":"user","content":"二维问题","filesystemReferences":[],"pluginSelections":[],"sequence":1,"createdAt":"now"})).unwrap());
    projection.timeline.push(
        serde_json::from_value(
            json!({"kind":"message","timelineId":"tq","sequence":1,"messageId":"q"}),
        )
        .unwrap(),
    );
    app.projection = Some(projection);
    for width in [32, 90] {
        let rows = screen_rows(&app, width, 20);
        assert!(
            rows.iter().any(|line| line.contains("你：二维问题")),
            "{rows:?}"
        );
        assert!(
            rows[0].contains(crate::renderer::expected_mark(&app)[0])
                && rows[1].contains(crate::renderer::expected_mark(&app)[1])
        );
    }
}

#[test]
fn transcript_keeps_decisions_once_in_their_recorded_position() {
    let mut app = test_app();
    let mut projection = waiting_projection("pendingPlan", serde_json::Value::Null);
    projection.run.as_mut().unwrap().status = "completed".into();
    for (id, role, content, sequence) in [
        ("request", "user", "检查项目", 1),
        ("followup", "user", "停止检查", 8),
        ("answer", "assistant", "已停止，没有修改文件", 10),
    ] {
        projection.messages.push(
            serde_json::from_value(json!({
                "messageId":id,"role":role,"content":content,"filesystemReferences":[],
                "pluginSelections":[],"sequence":sequence,"createdAt":"now"
            }))
            .unwrap(),
        );
    }
    for (id, kind, status, label, sequence) in [
        ("approval:read", "approval", "completed", "读取目录权限", 3),
        ("tool:read", "tool", "completed", "目录已读取", 2),
        ("approval:write", "approval", "denied", "修改目录权限", 5),
        (
            "question:scope",
            "interaction",
            "completed",
            "选择检查范围",
            6,
        ),
    ] {
        projection.activities.push(
            serde_json::from_value(json!({
                "activityId":id,"kind":kind,"status":status,"label":label,
                "runId":"run:test","callId":id,"sequence":sequence
            }))
            .unwrap(),
        );
    }
    projection.timeline = serde_json::from_value(json!([
        {"kind":"message","timelineId":"request","sequence":1,"messageId":"request"},
        {"kind":"toolGroup","timelineId":"read","sequence":3,"providerRequestId":"provider:read",
            "activityIds":["approval:read","tool:read"]},
        {"kind":"toolGroup","timelineId":"write","sequence":5,"providerRequestId":"provider:write",
            "activityIds":["approval:write","question:scope"]},
        {"kind":"message","timelineId":"followup","sequence":8,"messageId":"followup"},
        {"kind":"message","timelineId":"answer","sequence":10,"messageId":"answer"}
    ]))
    .unwrap();
    app.projection = Some(projection);
    let before = app.projection.clone();
    let plain = app.renderer().render_plain(&app);
    for text in [plain, screen_rows(&app, 120, 40).join("\n")] {
        let labels = [
            "检查项目",
            "读取目录权限",
            "目录已读取",
            "修改目录权限",
            "选择检查范围",
            "停止检查",
            "已停止，没有修改文件",
        ];
        let mut previous = 0;
        for label in labels {
            assert_eq!(text.matches(label).count(), 1, "{label}: {text}");
            let position = text.find(label).unwrap();
            assert!(position >= previous, "{label}: {text}");
            previous = position;
        }
        assert!(text.contains("授权 读取目录权限 [已完成]"), "{text}");
        assert!(text.contains("授权 修改目录权限 [已拒绝]"), "{text}");
        assert!(text.contains("交互 选择检查范围 [已完成]"), "{text}");
        let final_reply = text.find("已停止，没有修改文件").unwrap();
        assert!(!text[final_reply..].contains("权限"), "{text}");
    }
    assert_eq!(app.projection, before);
}

#[test]
fn interrupted_approval_returns_a_stop_action_at_eof_even_before_run_waiting() {
    let mut app = test_app();
    let mut projection = crate::conversation_input::fixtures::approval_projection(&["one"]);
    projection.run.as_mut().unwrap().status = "running".into();
    app.projection = Some(projection.clone());
    assert!(app.is_run_pending());
    projection.run.as_mut().unwrap().approval_recovery =
        Some(achbit_kernel_client::ApprovalRecovery::Stop);
    app.projection = Some(projection);
    assert!(!app.is_run_pending());
    assert!(crate::renderer::working_indicator(&app, 0).is_none());
    assert!(app.action_required().unwrap().contains("/cancel"));
}

#[test]
fn spinner_follows_shared_status_and_stops_on_waiting_or_disconnect() {
    use crate::renderer::working_indicator;
    let mut app = test_app();
    app.appearance.motion = true;
    let mut projection = waiting_projection("pendingPlan", serde_json::Value::Null);
    projection.run.as_mut().unwrap().status = "running".into();
    app.projection = Some(projection);
    let before = app.projection.clone();
    assert!(working_indicator(&app, 0).unwrap().contains("⠋ 运行中"));
    assert!(working_indicator(&app, 1).unwrap().contains("⠙ 运行中"));
    app.appearance.motion = false;
    assert_eq!(working_indicator(&app, 0), working_indicator(&app, 9));
    assert!(working_indicator(&app, 9).unwrap().contains("• 运行中"));
    app.appearance.motion = true;
    assert!(screen_rows(&app, 60, 22)
        .join("\n")
        .contains("/cancel 停止"));
    assert_eq!(app.projection, before);
    for status in [
        "waiting",
        "completed",
        "failed",
        "cancelled",
        "indeterminate",
        "releaseFailed",
    ] {
        app.projection
            .as_mut()
            .unwrap()
            .run
            .as_mut()
            .unwrap()
            .status = status.into();
        assert!(working_indicator(&app, 0).is_none(), "{status}");
    }
    app.projection
        .as_mut()
        .unwrap()
        .run
        .as_mut()
        .unwrap()
        .status = "releasing".into();
    assert!(working_indicator(&app, 0).unwrap().contains("正在结束"));
    app.connection_error = Some("刷新共享投影失败".into());
    assert!(working_indicator(&app, 1).is_none());
}

#[test]
fn working_line_tracks_only_current_tools_and_provider_stage() {
    use crate::renderer::working_indicator;
    let mut app = test_app();
    let mut projection = waiting_projection("pendingPlan", serde_json::Value::Null);
    projection.run.as_mut().unwrap().status = "running".into();
    projection.assistant_draft = Some(
        serde_json::from_value(json!({
            "runId": "run:test", "turnId": "request:test", "blocks": [],
            "activity": {"phase": "reasoning", "purpose": "conversation", "startedAt": "1"}
        }))
        .unwrap(),
    );
    app.projection = Some(projection.clone());
    assert!(working_indicator(&app, 0).unwrap().contains("正在推理"));
    let tool = |name: &str, run: &str, state: &str| {
        serde_json::from_value(json!({
            "activityId": name, "kind": "tool", "label": name, "runId": run, "status": state, "sequence": 1
        })).unwrap()
    };
    projection.activities = vec![
        tool("read", "run:test", "active"),
        tool("edit", "run:test", "active"),
        tool("build", "run:test", "requested"),
        tool("finished", "run:test", "completed"),
        tool("unrelated", "old", "active"),
    ];
    app.projection = Some(projection.clone());
    let status = working_indicator(&app, 1).unwrap();
    assert!(
        status.contains("2 项执行中 · 1 项待执行 · edit"),
        "{status}"
    );
    assert!(!status.contains("正在推理"));
    let mut pending = Vec::new();
    for id in ["one", "two"] {
        let mut call = tool(id, "run:test", "requested");
        call.call_id = Some(id.into());
        projection.activities.push(call);
        pending.push(serde_json::from_value(json!({
            "runId": "run:test", "callId": id, "approvalId": id, "sequence": 1, "createdAt": "1",
            "preview": {"summary": id, "effects": [], "logicalTargets": []}
        })).unwrap());
    }
    projection.pending_approvals = Some(pending);
    app.projection = Some(projection.clone());
    let parallel = working_indicator(&app, 1).unwrap();
    assert!(parallel.contains("2 项待授权"), "{parallel}");
    assert!(parallel.contains("1 项待执行"), "{parallel}");
    projection.pending_approvals = None;
    projection.activities.truncate(1);
    app.projection = Some(projection.clone());
    assert!(working_indicator(&app, 1)
        .unwrap()
        .contains("运行中 · read"));
    projection.activities.clear();
    let draft = projection.assistant_draft.as_mut().unwrap();
    draft.activity.as_mut().unwrap().phase = "generatingOutput".into();
    app.projection = Some(projection.clone());
    assert!(working_indicator(&app, 2).unwrap().contains("正在回答"));
    projection.assistant_draft.as_mut().unwrap().run_id = "old".into();
    app.projection = Some(projection);
    assert!(!working_indicator(&app, 2).unwrap().contains("正在回答"));
}

#[test]
fn streaming_markdown_updates_without_a_journal_revision_change() {
    let mut app = test_app();
    let mut projection = waiting_projection("pendingPlan", serde_json::Value::Null);
    projection.run.as_mut().unwrap().status = "running".into();
    projection.assistant_draft = Some(serde_json::from_value(json!({"runId":"run:test","turnId":"request:test","blocks":[{"kind":"finalMessage","streamId":"stream:test","content":"## 草稿\n\n第一段"}]})).unwrap());
    app.projection = Some(projection);
    app.appearance.palette = crate::mascot::Palette::Mono;
    assert!(screen_rows(&app, 80, 24)
        .join("\n")
        .contains("Achbit：草稿\n\n         第一段"));
    if let achbit_kernel_client::AssistantDraftBlockProjection::FinalMessage { content, .. } =
        &mut app
            .projection
            .as_mut()
            .unwrap()
            .assistant_draft
            .as_mut()
            .unwrap()
            .blocks[0]
    {
        content.push_str("\n\n- 第二段");
    }
    assert!(screen_rows(&app, 80, 24).join("\n").contains("• 第二段"));
}

#[tokio::test]
async fn bilingual_views_translate_shell_text_and_keep_original_content() {
    for (language, help, context, tasks, reply, error_label) in [
        (
            Language::ZhCn,
            "AC 命令",
            "上下文",
            "任务",
            "等待回答",
            "当前没有失败诊断",
        ),
        (
            Language::EnUs,
            "AC commands",
            "Context",
            "Tasks",
            "Awaiting reply",
            "No failure diagnostics",
        ),
    ] {
        let mut app = test_app();
        app.host.language = language;
        app.status = language.text("tui.ready").to_string();
        app.projection = Some(waiting_projection(
            "pendingInteraction",
            json!({
                "interactionId":"interaction:test","runId":"run:test","callId":"call:test",
                "status":"pending","kind":"question","prompt":"Provider 原文 {0}","options":[],"allowFreeform":true,
                "sequence":1,"createdAt":"now"
            }),
        ));
        app.projection
            .as_mut()
            .unwrap()
            .run
            .as_mut()
            .unwrap()
            .waiting_reason = Some("userInput".into());
        app.push_input_text("用户 original input {0}");
        let screen = screen_rows(&app, 90, 24).join("\n");
        assert!(screen.contains(reply), "{screen}");
        assert!(screen.contains("Provider 原文 {0}"), "{screen}");
        assert!(screen.contains("用户 original input {0}"), "{screen}");
        app.submit_line("/help").await;
        assert!(app.detail_preview().unwrap().contains(help));
        app.submit_line("/error").await;
        assert!(app.detail_preview().unwrap().contains(error_label));
        app.submit_line("/context").await;
        assert!(screen_rows(&app, 90, 24).join("\n").contains(context));
        app.submit_line("/tasks").await;
        assert!(screen_rows(&app, 90, 24).join("\n").contains(tasks));
        let projection = app.projection().unwrap();
        let unknown = app.contextual_input_command(projection, "/bad").unwrap();
        assert_eq!(unknown["type"], "message.submit");
        assert_eq!(unknown["text"], "/bad");
        assert_eq!(
            projection.pending_interaction.as_ref().unwrap().prompt,
            "Provider 原文 {0}"
        );
    }
}

fn reading_app() -> TuiApp {
    reading_app_after(&[])
}

fn reading_app_after(earlier_replies: &[&str]) -> TuiApp {
    let mut app = test_app();
    let mut projection = waiting_projection("pendingPlan", serde_json::Value::Null);
    projection.run.as_mut().unwrap().status = "completed".into();
    let text = (0..80)
        .map(|n| format!("T{n:04} {}", "中英文 mixed ".repeat(6)))
        .collect::<Vec<_>>()
        .join("\n\n");
    for (id, content) in earlier_replies
        .iter()
        .copied()
        .chain([text.as_str()])
        .enumerate()
    {
        let sequence = id + 1;
        projection.messages.push(
            serde_json::from_value(json!({
                "messageId":format!("m{id}"),"role":"assistant","content":content,
                "filesystemReferences":[],"pluginSelections":[],"sequence":sequence,"createdAt":"now"
            }))
            .unwrap(),
        );
        projection.timeline.push(
            serde_json::from_value(json!({
                "kind":"message","timelineId":format!("t{id}"),"sequence":sequence,"messageId":format!("m{id}")
            }))
            .unwrap(),
        );
    }
    app.projection = Some(projection);
    app
}

#[test]
fn tiny_terminal_recovers_to_the_latest_reply() {
    let app = reading_app();
    for (width, height) in [(24, 8), (8, 4), (4, 1), (2, 1), (1, 1)] {
        screen_rows(&app, width, height);
    }
    assert!(screen_rows(&app, 100, 24).join("\n").contains("T0079"));
}

#[test]
fn detached_reader_keeps_the_same_passage_after_reflow() {
    assert_passage_after_reflow(reading_app());
}

#[test]
fn reflowing_a_table_does_not_displace_later_passages() {
    let mut app = reading_app();
    let table = format!(
        "|{}\n|{}\n{}\n",
        "Col|".repeat(9),
        "---|".repeat(9),
        format!("|{}\n", "123|".repeat(9)).repeat(3)
    );
    app.projection.as_mut().unwrap().messages[0]
        .content
        .insert_str(0, &table);
    assert_passage_after_reflow(app);
}

#[test]
fn reflowing_short_replies_does_not_count_avatar_padding() {
    let short = "short reply ".repeat(6);
    assert_passage_after_reflow(reading_app_after(&[short.as_str(); 12]));
}

#[test]
fn empty_first_reply_can_reflow_from_the_first_row() {
    let mut app = reading_app_after(&[""]);
    screen_rows(&app, 120, 34);
    app.scroll_lines(false, u16::MAX);
    assert!(screen_rows(&app, 46, 23).join("\n").contains("T0000"));
}

#[test]
fn reflowing_math_does_not_displace_later_passages() {
    let digits = "1234567890".repeat(6);
    for formula in [format!("$${digits}$$"), format!("left ${digits}$ right")] {
        assert_passage_after_reflow(reading_app_after(&[formula.as_str(); 12]));
    }
}

#[test]
fn fitting_the_whole_transcript_preserves_the_detached_position() {
    let mut app = reading_app();
    screen_rows(&app, 120, 34);
    app.scroll_lines(false, 68);
    let before = screen_rows(&app, 120, 34);
    let full = screen_rows(&app, 160, 200).join("\n");
    assert!(full.contains("T0000") && full.contains("T0079"));
    assert_eq!(screen_rows(&app, 120, 34), before);
}

#[test]
fn scrolling_from_a_clamped_view_starts_at_the_visible_row() {
    let mut app = test_app();
    app.transcript_offset(100);
    app.scroll_lines(false, 30);
    assert_eq!(app.transcript_offset(20), 20);
    assert_eq!(app.transcript_offset(100), 70);
    assert_eq!(app.transcript_offset(20), 20);
    app.scroll_lines(false, 3);
    assert_eq!(app.transcript_offset(100), 17);
}

fn assert_passage_after_reflow(mut app: TuiApp) {
    screen_rows(&app, 120, 34);
    app.scroll_lines(false, 68);
    let before = screen_rows(&app, 120, 34);
    let anchor = before
        .iter()
        .flat_map(|row| row.split_whitespace())
        .find(|s| s.starts_with("T00"))
        .unwrap();
    for _ in 0..3 {
        let narrow = screen_rows(&app, 46, 23).join("\n");
        assert!(narrow.contains(anchor), "lost {anchor}: {narrow}");
        assert_eq!(screen_rows(&app, 120, 34), before);
    }
    app.scroll_lines(true, u16::MAX);
    assert!(screen_rows(&app, 46, 23).join("\n").contains("T0079"));
}

#[tokio::test]
async fn decision_without_a_session_shows_local_feedback() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    for language in [Language::ZhCn, Language::EnUs] {
        let mut app = test_app();
        app.host.language = language;
        app.initialized = true;
        app.push_input_text("/decision");
        assert!(
            app.terminal_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 80)
                .await
        );
        assert!(app.projection().is_none());
        assert!(app.input().is_empty());
        assert!(screen_rows(&app, 100, 22)
            .join("\n")
            .contains(language.text("tui.sessionNotInitialized")));
    }
}

#[test]
fn both_help_pages_cover_the_completion_catalog() {
    for language in [Language::ZhCn, Language::EnUs] {
        let help = language.text("tui.commandHelp");
        for (name, _, _) in COMMANDS {
            assert!(
                help.match_indices(name)
                    .any(|(i, _)| !help[i + name.len()..]
                        .starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '-')),
                "Missing {name}"
            );
        }
    }
}
