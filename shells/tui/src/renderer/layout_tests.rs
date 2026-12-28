use super::*;
use crate::app::TuiHostOptions;
use achbit_kernel_client::{HttpKernelClient, KernelClientConfig};
use ratatui::{backend::TestBackend, Terminal};

#[test]
fn context_target_keeps_overflow_visible_in_both_terminal_views() {
    let mut value = crate::conversation_input::fixtures::projection_value();
    value["contextUsage"] = serde_json::json!({
        "providerRequestId": "request:current", "providerRuntimeRef": "runtime:current",
        "runId": "run:test", "sequence": 1, "updatedAt": "now",
        "inputTokens": 500_000, "outputTokens": 100_000, "contextWindowTokens": 1_000_000
    });
    let render = |sample| {
        let projection = serde_json::from_value(sample).unwrap();
        let lines = context_lines(Language::EnUs, Some(&projection), 12);
        let mut plain = String::new();
        render_context_plain(Language::EnUs, &mut plain, &projection);
        assert_eq!(lines[0].to_string(), plain.lines().next().unwrap());
        (lines, plain)
    };
    let (legacy, plain) = render(value.clone());
    assert!(plain.contains("600,000 / 1,000,000 Token · 60.0%"));
    assert!(legacy[2].to_string().contains("free 400,000"));

    value["contextUsage"]["contextTargetTokens"] = serde_json::json!(512_000);
    let (over, plain) = render(value.clone());
    assert!(plain.contains("600,000 / 512,000 Token · 117.2%"));
    assert_eq!(over[1].spans[1].content, "██");
    assert!(over[1].spans[2].content.is_empty());
    assert!(over[2].to_string().contains("free 0"));
    assert_eq!(
        plain.lines().nth(1).unwrap(),
        format!("[{}{}]", "I".repeat(33), "O".repeat(7))
    );

    value["contextUsage"]["outputTokens"] = serde_json::json!(0);
    for (tokens, expected) in [
        (1, "<1%"),
        (511_999, ">99%"),
        (512_000, "100.0%"),
        (512_001, ">100%"),
    ] {
        value["contextUsage"]["inputTokens"] = serde_json::json!(tokens);
        let (lines, _) = render(value.clone());
        assert!(lines[0].to_string().ends_with(expected), "{tokens}");
    }
}

#[test]
fn tool_details_keep_the_server_name_while_the_timeline_stays_compact() {
    let message = "MCP server docs-{0} timed out after 30 seconds.";
    let activity = serde_json::from_value(serde_json::json!({
        "activityId":"tool:mcp", "kind":"tool", "status":"failed", "label":"mcp",
        "runId":"run:test", "callId":"call:mcp", "sequence":1,
        "tool":{"operation":"read","resources":[],
            "error":{"code":"mcp_server_timeout","message":message}}
    }))
    .unwrap();
    for language in [Language::ZhCn, Language::EnUs] {
        let mut lines = Vec::new();
        push_activity_summary(language, &mut lines, &activity);
        let label = language.text("error.mcp_server_timeout");
        assert!(lines.iter().any(|line| line.to_string().contains(label)));
        assert!(lines.iter().all(|line| !line.to_string().contains(message)));

        let mut details = String::new();
        render_activity_plain(language, &mut details, &activity);
        assert!(details.contains(label));
        assert_eq!(details.matches(message).count(), 1);
    }
}

#[test]
fn unexecuted_tools_report_the_explicit_reason() {
    for (status, disposition, expected) in [
        (
            "rejected",
            serde_json::json!({"reason":"approvalRequired"}),
            "未执行：读取需要额外授权",
        ),
        (
            "cancelled",
            serde_json::json!({"reason":"cancelled"}),
            "未执行：已取消",
        ),
        (
            "rejected",
            serde_json::json!({"reason":"dependencyFailed","predecessorCallId":"call:earlier"}),
            "未执行：前序调用未成功",
        ),
    ] {
        let activity = serde_json::from_value(serde_json::json!({"activityId":"tool:pending", "kind":"tool", "status":status,
            "label":"fs.write", "runId":"run:test", "callId":"call:pending", "sequence":1, "notExecuted":disposition})).unwrap();
        let mut output = String::new();
        render_activity_plain(Language::ZhCn, &mut output, &activity);
        assert!(output.contains(expected));
    }
}

#[test]
fn tool_progress_is_visible_before_the_terminal_snapshot() {
    let mut activity: ActivityProjection = serde_json::from_value(serde_json::json!({
        "activityId":"tool:live", "kind":"tool", "status":"active", "label":"bash",
        "runId":"run:test", "callId":"call:live", "sequence":1, "startedAt":"1",
        "liveOutput":{"stdout":"执行中\n", "stderr":"诊断\n", "stdoutBytes":10, "stderrBytes":7, "truncated":true}
    })).unwrap();
    let mut plain = String::new();
    render_activity_plain(Language::ZhCn, &mut plain, &activity);
    let mut lines = Vec::new();
    push_activity_summary(Language::ZhCn, &mut lines, &activity);
    let styled = lines
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    for output in [&plain, &styled] {
        assert!(output.contains("[执行中]"));
        assert!(output.contains("执行中"));
        assert!(output.contains("诊断"));
    }
    assert!(styled.contains("/tool tool:live"));
    assert!(plain.contains("stdout 10 bytes · stderr 7 bytes"));
    assert!(plain.contains("仅保留最新片段"));
    assert!(plain.contains("已执行"));
    activity.status = "completed".into();
    activity.live_output = None;
    let mut terminal = String::new();
    render_activity_plain(Language::ZhCn, &mut terminal, &activity);
    assert!(terminal.contains("[已完成]"));
    assert!(!terminal.contains("执行中"));
    assert!(!terminal.contains("实时输出"));
    assert!(!terminal.contains("已执行"));
}

#[test]
fn quiet_shell_shows_command_and_tail_without_a_terminal_record() {
    let mut activity: ActivityProjection = serde_json::from_value(serde_json::json!({
        "activityId":"tool:quiet", "kind":"tool", "status":"active", "label":"bash",
        "runId":"run:test", "callId":"call:quiet", "sequence":1, "startedAt":"1",
        "tool":{"operation":"bash","resources":[],"shell":{"command":"sleep 120", "cwd":".","executionScope":"workspace","terminal":false}}
    })).unwrap();
    let render = |activity: &ActivityProjection| {
        let mut lines = Vec::new();
        push_activity_summary(Language::ZhCn, &mut lines, activity);
        lines
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let quiet = render(&activity);
    assert!(quiet.contains("$ sleep 120"));
    assert!(quiet.contains("尚无输出"));
    assert!(quiet.contains("/tool tool:quiet"));
    assert!(tool_progress_details(Language::ZhCn, &activity)[0].contains("已执行"));
    activity.live_output = Some(serde_json::from_value(serde_json::json!({
        "stdout":"hidden\n10%\r20%\r30%\n", "stderr":"diagnostic\n", "stdoutBytes":24,"stderrBytes":11,"truncated":false
    })).unwrap());
    let live = render(&activity);
    assert!(!live.contains("hidden"));
    assert!(live.contains("30%"));
    assert!(live.contains("stderr:"));
    let mut detail = String::new();
    render_activity_plain(Language::ZhCn, &mut detail, &activity);
    assert!(detail.contains("hidden"));
}

#[test]
fn plain_and_terminal_tools_keep_original_error_details() {
    for (status, fields, expected) in [
        (
            "failed",
            serde_json::json!({"tool":{"operation":"fs.read", "resources":[], "error":{"code":"fs_read_failed", "message":"原始读取错误"}}}),
            "fs_read_failed: 原始读取错误",
        ),
        (
            "completed",
            serde_json::json!({"tool":{"operation":"bash", "resources":[], "projectionError":{"code":"bash_projection_environment_invalid", "message":"原始记录保留"}}}),
            "bash_projection_environment_invalid: 原始记录保留",
        ),
        (
            "indeterminate",
            serde_json::json!({"interruption":{"code":"result_unknown", "message":"原始传输错误"}}),
            "result_unknown: 原始传输错误",
        ),
        (
            "rejected",
            serde_json::json!({"inputRejection":{"code":"workspace_target_invalid", "message":"Not a directory",
                "diagnostics":{"source":"kernel", "phase":"prepare", "category":"input", "retryable":false, "causes":[]},
                "issues":[{"path":"$.path", "rule":"path", "message":"invalid path"}]}}),
            "workspace_target_invalid: Not a directory",
        ),
    ] {
        let mut value = serde_json::json!({"activityId":"tool:error", "kind":"tool", "status":status,
            "label":"fs.read", "runId":"run:test", "callId":"call:error", "sequence":1});
        value
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let activity: ActivityProjection = serde_json::from_value(value).unwrap();
        let mut plain = String::new();
        render_activity_plain(Language::ZhCn, &mut plain, &activity);
        let mut lines = Vec::new();
        push_activity_summary(Language::ZhCn, &mut lines, &activity);
        assert!(plain.contains(expected));
        assert!(lines.iter().any(|line| line.to_string().contains(expected)));
    }
    let input = serde_json::from_value(serde_json::json!({"commandId":"command:q", "messageId":"message:q", "runId":"run:q",
        "text":"保留原文🙂", "filesystemReferences":[], "pluginSelections":[], "sequence":1, "createdAt":"now", "status":"notApplied"})).unwrap();
    assert_eq!(
        queued_input_lines(Language::ZhCn, &input),
        vec!["未执行: 保留原文🙂"]
    );
}

#[test]
fn single_column_layout_keeps_long_input_cursor_inside_editor() {
    let client = HttpKernelClient::new(
        KernelClientConfig::new("http://127.0.0.1:1")
            .with_host_shell_token(format!("achost_{}", "01".repeat(32))),
    )
    .unwrap();
    let mut app = TuiApp::new(
        client,
        Renderer::default(),
        TuiHostOptions {
            language: Language::ZhCn,
            workspace_path: None,
            session_id: None,
            plugin_uris: vec![],
        },
    );
    app.push_input_text(&format!("{}\n最后一行", "中文输入 e\u{301} ".repeat(100)));
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| app.renderer().draw(frame, &app))
        .unwrap();
    let contents = format!("{:?}", terminal.backend().buffer());
    assert!(
        contents.contains(crate::renderer::expected_mark(&app)[0])
            && contents.contains(crate::renderer::expected_mark(&app)[1])
    );
    assert!(contents.contains("最后一行"));
    assert!(!contents.contains("本对话暂无任务"));
    let cursor = terminal.get_cursor_position().unwrap();
    assert!(
        cursor.x < 79 && cursor.y >= 18 && cursor.y < 22,
        "{cursor:?}"
    );
}

#[test]
fn transcript_preserves_newlines_and_scrolls_wrapped_rows() {
    for (content, expected) in [
        ("abcdefghijklmnop\n最终正文", "最终正文"),
        ("短行\n\n第二段\n末行", "第二段"),
    ] {
        let document = Document::new(Text::raw(content), 8);
        let mut terminal = Terminal::new(TestBackend::new(8, 1)).unwrap();
        terminal
            .draw(|frame| document.draw(frame, frame.area(), 2))
            .unwrap();
        assert!(format!("{:?}", terminal.backend().buffer()).contains(expected));
    }
}
