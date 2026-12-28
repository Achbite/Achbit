use super::*;
use achbit_kernel_client::ApprovalProjection;
use serde_json::{json, Value};

fn projection() -> SessionProjection {
    serde_json::from_value(json!({
        "schemaVersion": achbit_kernel_client::SESSION_PROJECTION_VERSION, "permissionOverrides":{}, "effectivePermissions":null, "shellAuthorizations":[],
        "sessionId": "session:test", "revision": 1,
        "display": {"creationTitle":"CLI display"},
        "workspaceBindings": [], "sessionDirectoryIndexes": [],
        "timeline": [], "messages": [], "queuedInputs": [], "narratives": [], "plans": [], "interactions": [],
        "contextCompositions": [], "tokenUsageHistory": [], "activities": [], "artifacts": [], "deliverables": [],
        "tokenUsage": {"providerCallCount":0,"reportedCallCount":0,"inputTokens":0,"outputTokens":0,
            "cacheReadInputTokens":0,"cacheMissInputTokens":0,"cacheAvailable":false,"cacheComplete":false},
        "totalTokenUsage": {"providerCallCount":0,"reportedCallCount":0,"inputTokens":0,"outputTokens":0,
            "cacheReadInputTokens":0,"cacheMissInputTokens":0,"cacheAvailable":false,"cacheComplete":false},
        "run": {"runId":"run:test","profileId":"profile:test","workspaceBindings":[],"status":"running"}
    })).unwrap()
}

#[test]
fn unexecuted_tools_report_the_explicit_reason() {
    for (status, disposition, expected) in [
        (
            "rejected",
            json!({"reason":"approvalRequired"}),
            "未执行：读取需要额外授权",
        ),
        ("cancelled", json!({"reason":"cancelled"}), "未执行：已取消"),
        (
            "rejected",
            json!({"reason":"dependencyFailed","predecessorCallId":"call:earlier"}),
            "未执行：前序调用未成功",
        ),
    ] {
        let activity = serde_json::from_value(json!({"activityId":"tool:pending", "kind":"tool", "status":status,
            "label":"fs.write", "runId":"run:test", "callId":"call:pending", "sequence":1, "notExecuted":disposition})).unwrap();
        let mut output = Vec::new();
        render_tool_activity(&mut output, &projection(), &activity).unwrap();
        assert!(String::from_utf8(output).unwrap().contains(expected));
    }
}

#[test]
fn approval_review_keeps_the_exact_operation_without_requesting_human_input() {
    let mut p = projection();
    let mut approval: ApprovalProjection = serde_json::from_value(json!({
        "approvalId":"approval:test", "runId":"run:test", "callId":"call:test", "sequence":2,"createdAt":"now",
        "preview":{"summary":"Inspect project", "effects":["process"],"logicalTargets":["."],"approvalReviewer":"agent",
            "operation":{"toolName":"bash","arguments":{"command":"git status"},"workspaceRoot":"/project","executionScope":"workspace"},
            "fileAccess":{"read":["/references"],"write":[]}}
    })).unwrap();
    assert_eq!(
        approval.preview.operation.as_ref().unwrap().arguments["command"],
        "git status"
    );
    assert!(approval.is_model_reviewing(p.run.as_ref()));
    let mut out = Vec::new();
    render_approval(&mut out, &approval, ApprovalAction::Reviewing).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("模型正在审查执行权限"));
    assert!(
        text.contains("git status") && text.contains("/project") && text.contains("/references")
    );
    assert!(!text.contains("/reply") && !text.contains("需要你批准"));
    p.run.as_mut().unwrap().status = "waiting".into();
    assert!(approval.is_model_reviewing(p.run.as_ref()));
    approval.preview.review = Some(json!({"decision":"ask", "reason":"Please confirm the scope"}));
    for status in ["running", "waiting"] {
        p.run.as_mut().unwrap().status = status.into();
        assert!(!approval.is_model_reviewing(p.run.as_ref()));
    }
    let mut out = Vec::new();
    render_approval(&mut out, &approval, ApprovalAction::Reply("/reply")).unwrap();
    assert!(String::from_utf8(out).unwrap().contains("/reply 1"));
}

#[test]
fn terminal_approval_cli_only_displays_addressable_operations_and_their_own_options() {
    let p = crate::conversation_input::fixtures::approval_projection(&["model", "one", "two"]);
    let mut out = Vec::new();
    render_action_required_if_any(&mut out, &p).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(!text.contains("Operation model") && !text.contains("/reply 1"));
    for id in ["one", "two"] {
        assert!(
            text.contains(&format!("Operation {id}"))
                && text.contains(&format!("/reply --approval approval:{id} 2"))
        );
    }
}

#[test]
fn client_repair_single_invocation_lists_a_run_bound_stop_command() {
    let mut p = crate::conversation_input::fixtures::approval_projection(&["one"]);
    for recovery in ["reassess", "stop", "retry"] {
        p.run.as_mut().unwrap().approval_recovery =
            Some(serde_json::from_value(json!(recovery)).unwrap());
        let mut out = Vec::new();
        render_action_required_if_any(&mut out, &p).unwrap();
        let rendered = String::from_utf8(out).unwrap();
        let mut chat = Vec::new();
        CliRenderState::default()
            .interactive(true)
            .render_action_required(&mut chat, &p)
            .unwrap();
        let chat = String::from_utf8(chat).unwrap();
        assert_eq!(chat.contains("/cancel"), recovery != "retry");
        assert!(!chat.contains("achbit-cli"));
        let message =
            crate::session::contextual_input_command(&p, "/cancel", None, &[], None).unwrap();
        assert_eq!(message["type"], "message.submit");
        let error =
            crate::session::contextual_input_command(&p, "/reply 1", None, &[], None).unwrap_err();
        for text in [rendered, error] {
            assert_eq!(
                text.lines()
                    .any(|line| line == "achbit-cli --session session:test cancel run:test"),
                recovery != "retry",
                "{text}"
            );
            assert_eq!(text.contains("/reassess"), recovery != "stop");
            assert!(!text.lines().any(|line| line.starts_with("/cancel")));
        }
    }
}

#[test]
fn client_repair_recovery_commands_preserve_only_safe_host_selectors() {
    let mut args = crate::Args::parse(vec![
        "--api".into(),
        "http://127.0.0.1:4777".into(),
        "--host-data-dir".into(),
        "/test/Host data".into(),
        "--no-auto-start-kernel".into(),
        "--session".into(),
        "session:test".into(),
        "ask".into(),
        "private message".into(),
    ])
    .unwrap();
    assert_eq!(args.recovery_cli().unwrap(), "achbit-cli --api http://127.0.0.1:4777 --host-data-dir '/test/Host data' --no-auto-start-kernel");
    for api in [
        "http://localhost:4777/?private=value",
        "http://user:password@localhost:4777",
    ] {
        args.api = Some(api.into());
        assert!(args.recovery_cli().is_none());
    }
    let mut p = crate::conversation_input::fixtures::approval_projection(&["one"]);
    p.run.as_mut().unwrap().run_id = format!("{}:run:abc:2", p.session_id);
    let text = recovery_hint(&p, achbit_kernel_client::ApprovalRecovery::Reassess, false);
    assert!(
        text.contains(&format!("cancel {}:run:abc:2", p.session_id)),
        "{text}"
    );
    p.run.as_mut().unwrap().run_id = "session:other:run:abc:2".into();
    let text = recovery_hint(&p, achbit_kernel_client::ApprovalRecovery::Stop, false);
    assert!(!text.contains("session:other"));
    p.run.as_mut().unwrap().run_id = "run:test; echo other".into();
    let text = recovery_hint(&p, achbit_kernel_client::ApprovalRecovery::Stop, false);
    assert!(!text.contains("echo other") && !text.contains("achbit-cli"));
}

#[test]
fn terminal_approval_recovery_shows_history_without_stale_reply_actions() {
    let mut p = crate::conversation_input::fixtures::approval_projection(&["one", "two"]);
    p.pending_approvals.as_mut().unwrap()[0]
        .preview
        .authorization_scope = Some("sessionBrowser".into());
    let mut live = Vec::new();
    render_action_required_if_any(&mut live, &p).unwrap();
    let browser_hint = crate::language().text("cli.sessionBrowser");
    assert!(String::from_utf8(live).unwrap().contains(browser_hint));
    for (status, may_continue) in [("stop", false), ("reassess", true)] {
        p.run.as_mut().unwrap().approval_recovery =
            Some(serde_json::from_value(json!(status)).unwrap());
        let mut out = Vec::new();
        render_action_required_if_any(&mut out, &p).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Operation one") && text.contains("Operation two"));
        assert!(text.contains("/cancel") && !text.contains("/reply"));
        assert_eq!(text.contains("/reassess"), may_continue);
        assert!(!text.contains(browser_hint));
    }
    let run = p.run.as_mut().unwrap();
    run.status = "cancelled".into();
    run.approval_recovery = Some(achbit_kernel_client::ApprovalRecovery::Retry);
    p.pending_approval = None;
    p.pending_approvals = None;
    let mut retry = Vec::new();
    render_action_required_if_any(&mut retry, &p).unwrap();
    let text = String::from_utf8(retry).unwrap();
    assert!(text.contains(crate::language().text("agent.approval.retry")));
    assert!(text.contains("/reassess") && !text.contains("/cancel") && !text.contains("/reply"));
}

#[test]
fn source_references_are_append_only_links_with_missing_source_notice() {
    let references = serde_json::from_value(json!({"citations":[{"url":"https://example.test/docs","title":"Reference"}],"unresolved":true})).unwrap();
    let mut out = b"Original text with source marker\n".to_vec();
    render_source_references(&mut out, Some(&references)).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.starts_with("Original text with source marker\n"));
    assert!(text.contains("[Reference](<https://example.test/docs>)"));
    assert!(text.contains("部分引用来源未返回"));
    let mut projection = projection();
    projection.messages.push(serde_json::from_value(json!({"messageId":"message:sources", "role":"assistant", "content":"Original text with source marker", "sequence":1, "createdAt":"now", "filesystemReferences":[], "pluginSelections":[], "sourceReferences":{"citations":[{"url":"https://example.test/docs","title":"Reference"}],"unresolved":true}})).unwrap());
    projection.timeline.push(serde_json::from_value(json!({"kind":"message", "timelineId":"timeline:sources", "sequence":1, "messageId":"message:sources"})).unwrap());
    projection.messages.push(serde_json::from_value(json!({"messageId":"message:repaired", "role":"assistant", "content":"Earlier repaired answer", "sequence":3, "createdAt":"now", "filesystemReferences":[], "pluginSelections":[]})).unwrap());
    projection.timeline.insert(0, serde_json::from_value(json!({"kind":"message", "timelineId":"timeline:repaired", "sequence":0, "messageId":"message:repaired"})).unwrap());
    let mut plain = Vec::new();
    render_final_message(&mut plain, &projection, 0).unwrap();
    assert_eq!(String::from_utf8(plain).unwrap(), text);
}

fn plan(revision: u64, status: &str, sequence: u64) -> Value {
    json!({"planId":"plan:test","revision":revision,"runId":"run:test","callId":"call:plan",
        "title":format!("审核方案 {revision}"),"summary":"方案正文只输出一次",
        "steps":[{"stepId":"step:one","title":"执行并验证","details":"第一行\n第二行"}],
        "mutationManifest":[],"status":status,"sequence":sequence,"createdAt":"now","updatedAt":"now"})
}

fn add_plan(p: &mut SessionProjection, revision: u64, status: &str, sequence: u64) {
    p.plans
        .push(serde_json::from_value(plan(revision, status, sequence)).unwrap());
    p.timeline.push(serde_json::from_value(json!({"kind":"plan","timelineId":format!("plan:{revision}"),
        "sequence":sequence,"providerRequestId":"request:plan","planId":"plan:test","revision":revision})).unwrap());
}

fn narrative(p: &mut SessionProjection, id: &str, sequence: u64, content: &str) {
    p.narratives.push(
        serde_json::from_value(
            json!({"narrativeId":id,"runId":"run:test","providerRequestId":id,
        "content":content,"sequence":sequence,"createdAt":"now"}),
        )
        .unwrap(),
    );
    p.timeline.push(
        serde_json::from_value(
            json!({"kind":"narrative","timelineId":id,"sequence":sequence,
        "providerRequestId":id,"narrativeId":id,"streamId":id}),
        )
        .unwrap(),
    );
}

fn tool(p: &mut SessionProjection) {
    p.activities.push(serde_json::from_value(json!({"activityId":"tool:one","kind":"tool","status":"active",
        "label":"write","runId":"run:test","callId":"call:write","sequence":20,
        "tool":{"operation":"fs.write","recordId":"record:one","resources":[],"fileChanges":[{
            "workspaceId":"workspace:test","path":"result.txt","kind":"create",
            "before":{"exists":false},"after":{"exists":true,"contentRef":"content:one","sizeBytes":8}}]}})).unwrap());
    p.timeline.push(
        serde_json::from_value(
            json!({"kind":"toolGroup","timelineId":"tools:one","sequence":20,
        "providerRequestId":"request:write","activityIds":["tool:one"]}),
        )
        .unwrap(),
    );
    p.file_change_rounds.push(
        serde_json::from_value(json!({"runId":"run:test","recordIds":["record:one"]})).unwrap(),
    );
}

fn draft(p: &mut SessionProjection, content: &str) {
    p.assistant_draft = Some(serde_json::from_value(json!({"runId":"run:test","turnId":"turn:final",
        "blocks":[{"kind":"finalMessage","streamId":"stream:final","outputIndex":0,"content":content}]})).unwrap());
}

fn commit(p: &mut SessionProjection, content: &str) {
    p.messages.push(serde_json::from_value(json!({"messageId":"message:final","runId":"run:test",
        "role":"assistant","content":content,"filesystemReferences":[],"pluginSelections":[],"sequence":38,"createdAt":"now"})).unwrap());
    p.timeline.push(
        serde_json::from_value(
            json!({"kind":"message","timelineId":"message:final","sequence":38,
        "messageId":"message:final","streamId":"stream:final","outputIndex":0}),
        )
        .unwrap(),
    );
}

#[test]
fn queued_input_changes_and_tool_errors_remain_visible() {
    let mut p = projection();
    p.queued_inputs.push(serde_json::from_value(json!({
        "commandId":"command:q", "messageId":"message:q", "runId":"run:test", "text":"补充🙂",
        "filesystemReferences":[], "pluginSelections":[], "sequence":1, "createdAt":"now", "status":"queued"
    })).unwrap());
    let mut state = CliRenderState::default();
    let mut out = Vec::new();
    state.render(&mut out, &p).unwrap();
    state.render(&mut out, &p).unwrap();
    p.queued_inputs[0].status = "notApplied".into();
    state.render(&mut out, &p).unwrap();
    let activity = serde_json::from_value(json!({"activityId":"tool:error", "kind":"tool", "status":"failed",
        "label":"fs.read", "runId":"run:test", "callId":"call:error", "sequence":2,
        "tool":{"operation":"fs.read", "resources":[], "error":{"code":"fs_read_failed", "message":"original failure"},
            "projectionError":{"code":"tool_error_diagnostics_invalid", "message":"Original record retained."}}})).unwrap();
    render_tool_activity(&mut out, &p, &activity).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert_eq!(text.matches("已排队: 补充🙂").count(), 1);
    assert_eq!(text.matches("未执行: 补充🙂").count(), 1);
    assert!(text.contains("fs_read_failed: original failure"));
    assert!(text.contains("tool_error_diagnostics_invalid: Original record retained."));
}

#[test]
fn item_identity_preserves_nonmonotonic_order_and_later_updates() {
    let mut p = projection();
    narrative(&mut p, "narrative:old", 15, "已看过的过程");
    add_plan(&mut p, 1, "published", 12);
    let mut state = CliRenderState::after(&p);
    let mut out = Vec::new();
    p.plans[0].status = "confirmed".into();
    p.plans[0].sequence = 17;
    state.render(&mut out, &p).unwrap();
    state.render(&mut out, &p).unwrap();
    tool(&mut p);
    state.render(&mut out, &p).unwrap();
    p.activities[0].status = "completed".into();
    p.plans[0].status = "completed".into();
    p.plans[0].sequence = 34;
    state.render(&mut out, &p).unwrap();
    // This item becomes visible after a larger sequence has already rendered.
    narrative(&mut p, "narrative:late", 23, "后到的真实过程");
    state.render(&mut out, &p).unwrap();
    state.render(&mut out, &p).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(!text.contains("已看过的过程"));
    assert!(!text.contains("方案正文只输出一次"));
    assert_eq!(text.matches("后到的真实过程").count(), 1);
    assert_eq!(
        text.matches("Plan 状态 · revision 1 · completed").count(),
        1
    );
    assert_eq!(text.matches("工具 fs.write [active]").count(), 1);
    assert_eq!(text.matches("工具 fs.write [completed]").count(), 1);
    assert!(!text.contains("本轮修改"));
}

#[test]
fn live_tool_output_advances_without_a_revision_change_or_repeating_the_prefix() {
    let mut p = projection();
    p.activities.push(serde_json::from_value(json!({
        "activityId":"tool:live", "kind":"tool", "status":"active", "label":"bash",
        "runId":"run:test", "callId":"call:live", "sequence":1, "startedAt":"1789280000000",
        "liveOutput":{"stdout":"开始\n", "stderr":"", "stdoutBytes":7, "stderrBytes":0, "truncated":false}
    })).unwrap());
    p.timeline.push(
        serde_json::from_value(json!({"kind":"toolGroup", "timelineId":"tools:live",
        "sequence":1, "providerRequestId":"request:live", "activityIds":["tool:live"]}))
        .unwrap(),
    );
    let mut state = CliRenderState::default();
    let mut out = Vec::new();
    state.render(&mut out, &p).unwrap();
    let initial_length = out.len();
    state.render(&mut out, &p).unwrap();
    assert_eq!(out.len(), initial_length);
    let live = p.activities[0].live_output.as_mut().unwrap();
    live.stdout.push_str("下一步\n");
    live.stdout_bytes += 10;
    live.stderr = "警告\n".into();
    live.stderr_bytes = 7;
    state.render(&mut out, &p).unwrap();
    let text = String::from_utf8(out.clone()).unwrap();
    assert_eq!(p.revision, 1);
    assert_eq!(text.matches("工具 bash [active]").count(), 1);
    assert_eq!(text.matches("开始").count(), 1);
    assert_eq!(text.matches("下一步").count(), 1);
    assert_eq!(text.matches("警告").count(), 1);
    let live = p.activities[0].live_output.as_mut().unwrap();
    live.stdout = "保留的尾部\n".into();
    live.stdout_bytes = 100_000;
    live.truncated = true;
    state.render(&mut out, &p).unwrap();
    assert!(String::from_utf8(out.clone())
        .unwrap()
        .contains("stdout 最新片段"));
    let terminal_start = out.len();
    p.activities[0].status = "completed".into();
    p.activities[0].live_output = None;
    p.activities[0].tool = Some(serde_json::from_value(json!({
        "operation":"bash", "recordId":"record:live", "resources":[],
        "shell":{"command":"build", "cwd":".", "executionScope":"workspace", "terminal":false,
            "result":{"stdout":"正式结果\n", "stderr":"", "exitCode":0, "success":true,
                "timedOut":false, "truncated":false, "capturedBytes":13, "durationMs":100,
                "environment":{"shell":"/bin/bash", "interactive":false, "executionScope":"workspace",
                    "terminal":false, "pathSource":"hostPlusStandardDeveloperPaths",
                    "writeScope":"authorizedResources", "homeWritable":true, "networkAccess":false}}}
    })).unwrap());
    state.render(&mut out, &p).unwrap();
    state.render(&mut out, &p).unwrap();
    let terminal = String::from_utf8(out[terminal_start..].to_vec()).unwrap();
    assert_eq!(terminal.matches("[completed]").count(), 1);
    assert!(!terminal.contains("实时输出"));
    assert!(!terminal.contains("保留的尾部"));
    assert_eq!(terminal.matches("正式结果").count(), 1);
}

#[test]
fn pending_plan_document_has_one_owner_and_revisions_stay_reviewable() {
    let mut p = projection();
    add_plan(&mut p, 1, "published", 12);
    let mut pending = plan(1, "published", 12);
    pending["responseMode"] = json!("confirmReviseOrCancel");
    p.pending_plan = Some(serde_json::from_value(pending).unwrap());
    let mut state = CliRenderState::default();
    let mut out = Vec::new();
    state.render(&mut out, &p).unwrap();
    state.render_action_required(&mut out, &p).unwrap();
    p.pending_plan = None;
    p.plans[0].status = "revisionRequested".into();
    add_plan(&mut p, 2, "published", 30);
    state.render(&mut out, &p).unwrap();
    state.render(&mut out, &p).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert_eq!(text.matches("审核方案 1").count(), 1);
    assert_eq!(text.matches("审核方案 2").count(), 1);
    assert_eq!(text.matches("输入 /reply 1 或 /reply 确认").count(), 1);
    assert!(text.contains("   第一行\n   第二行"));
    assert!(text.contains("Plan 状态 · revision 1 · revisionRequested"));
}

#[test]
fn citations_use_session_display_text_during_streaming_commit_and_plain_output() {
    let mut p = projection();
    let mut state = CliRenderState::after(&p);
    let mut out = Vec::new();
    let raw = "正文\u{e200}cite\u{e202}turn0search0\u{e201}结束";
    let display = "正文[来源](<https://example.test/docs>)结束";
    p.assistant_draft = Some(
        serde_json::from_value(json!({
            "runId":"run:test", "turnId":"turn:final", "blocks":[{
                "kind":"finalMessage", "streamId":"stream:final", "outputIndex":0,
                "content":raw, "displayContent":"正文"
            }]
        }))
        .unwrap(),
    );
    state.render(&mut out, &p).unwrap();
    assert_eq!(String::from_utf8(out.clone()).unwrap(), "正文");
    commit(&mut p, raw);
    p.messages.last_mut().unwrap().display_content = Some(display.into());
    state.render(&mut out, &p).unwrap();
    p.assistant_draft = None;
    state.render(&mut out, &p).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), format!("{display}\n"));
    let mut plain = Vec::new();
    render_final_message(&mut plain, &p, 0).unwrap();
    assert_eq!(String::from_utf8(plain).unwrap(), format!("{display}\n"));
    assert_eq!(p.messages.last().unwrap().content, raw);
}

#[test]
fn streamed_markdown_is_contiguous_and_committed_tail_precedes_status() {
    let mut p = projection();
    add_plan(&mut p, 1, "confirmed", 17);
    let mut state = CliRenderState::after(&p);
    let mut out = Vec::new();
    let chunks = [
        "## 结果\n\n已",
        "完成。\n\n```cpp\nint n = 1;\n```\n\n不需要",
        "新的计划修订。",
    ];
    draft(&mut p, chunks[0]);
    state.render(&mut out, &p).unwrap();
    p.plans[0].status = "completed".into();
    p.plans[0].sequence = 34;
    let partial = chunks[..2].concat();
    draft(&mut p, &partial);
    state.render(&mut out, &p).unwrap();
    assert_eq!(String::from_utf8(out.clone()).unwrap(), partial);
    let complete = chunks.concat();
    commit(&mut p, &complete);
    // The committed text is authoritative even during a draft handoff.
    state.render(&mut out, &p).unwrap();
    state.render(&mut out, &p).unwrap();
    p.assistant_draft = None;
    state.render(&mut out, &p).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert_eq!(
        text,
        format!("{complete}\nPlan 状态 · revision 1 · completed\n")
    );
}

#[test]
fn retry_renders_a_fresh_answer_even_if_the_poller_skips_a_draft_or_the_retry_notice() {
    for (see_notice, see_second_draft) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        let mut p = projection();
        let mut state = CliRenderState::default();
        let mut out = Vec::new();
        draft(&mut p, "interrupted");
        p.assistant_draft.as_mut().unwrap().provider_attempt_id = Some("attempt:1".into());
        state.render(&mut out, &p).unwrap();
        p.provider_attempts.push(serde_json::from_value(json!({
            "runId":"run:test", "providerRequestId":"turn:final", "providerAttemptId":"attempt:1",
            "attempt":1, "purpose":"agent", "phase":"retryWaiting", "updatedAt":"now",
            "retryAt":"later", "error":{"code":"disconnect","message":"lost connection"}
        })).unwrap());
        p.assistant_draft = None;
        if see_notice {
            state.render(&mut out, &p).unwrap();
        }
        p.provider_attempts.push(serde_json::from_value(json!({
            "runId":"run:test", "providerRequestId":"turn:final", "providerAttemptId":"attempt:2",
            "attempt":2, "purpose":"agent", "phase":"started", "updatedAt":"now"
        })).unwrap());
        if see_second_draft {
            draft(&mut p, "fresh");
            p.assistant_draft.as_mut().unwrap().provider_attempt_id = Some("attempt:2".into());
            state.render(&mut out, &p).unwrap();
        }
        commit(&mut p, "fresh answer");
        p.assistant_draft = None;
        state.render(&mut out, &p).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(
            text.lines().filter(|line| *line == "interrupted").count(),
            1
        );
        assert_eq!(
            text.lines().filter(|line| *line == "fresh answer").count(),
            1
        );
    }
}

#[test]
fn replacing_text_in_the_same_physical_attempt_still_reports_the_original_error() {
    let mut p = projection();
    let mut state = CliRenderState::default();
    let mut out = Vec::new();
    for text in ["original", "rewrite"] {
        draft(&mut p, text);
        p.assistant_draft.as_mut().unwrap().provider_attempt_id = Some("attempt:1".into());
        let result = state.render(&mut out, &p);
        if text == "original" {
            result.unwrap();
        } else {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
        }
    }
}

#[test]
fn changes_are_summarized_once_after_text_on_each_terminal_outcome() {
    for status in ["completed", "failed", "cancelled", "indeterminate"] {
        let mut p = projection();
        tool(&mut p);
        p.activities[0].status = "completed".into();
        let mut state = CliRenderState::default();
        let mut out = Vec::new();
        state.render(&mut out, &p).unwrap();
        state.finish_run(&mut out, &p).unwrap();
        assert!(!String::from_utf8(out.clone()).unwrap().contains("本轮修改"));
        draft(&mut p, "已经写入文件，");
        state.render(&mut out, &p).unwrap();
        commit(&mut p, "已经写入文件，以下为实际结果。");
        p.assistant_draft = None;
        p.run.as_mut().unwrap().status = status.into();
        state.render(&mut out, &p).unwrap();
        state.finish_run(&mut out, &p).unwrap();
        state.finish_run(&mut out, &p).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.matches("本轮修改").count(), 1);
        assert!(text.contains("已经写入文件，以下为实际结果。\n本轮修改"));
        assert!(text.contains("create result.txt · achbit-cli diff"));
    }
}

#[test]
fn terminal_approval_github_login_preserves_the_command_and_raw_operation() {
    let mut approval: ApprovalProjection = serde_json::from_value(json!({
        "approvalId":"approval:test","callId":"call:test","runId":"run:test","sequence":2,"createdAt":"now",
        "preview":{"summary":"Run github.search: https://api.github.com","reviewPolicy":{"githubConnection":true},
            "effects":["network"],"logicalTargets":["https://api.github.com"],
            "operation":{"toolName":"github.search","arguments":{"query":"raw {0}"}}}
    })).unwrap();
    let render = |a: &ApprovalProjection| {
        let mut out = Vec::new();
        render_approval(&mut out, a, ApprovalAction::Reply("/reply")).unwrap();
        String::from_utf8(out).unwrap()
    };
    let command = "achbit-cli plugins github login";
    let text = render(&approval);
    for fact in [
        "连接 GitHub",
        &approval.preview.summary,
        "raw {0}",
        "/reply 1",
    ] {
        assert!(text.contains(fact), "{text}");
    }
    assert_eq!(text.matches(command).count(), 1);
    approval.preview.review_policy = None;
    assert!(!render(&approval).contains(command));
}

#[test]
fn compact_chat_keeps_one_prompt_and_the_full_record_remains_available() {
    let mut p = projection();
    p.messages.push(
        serde_json::from_value(json!({
            "messageId":"message:input", "role":"user","content":"检查目录 Check the folder",
            "filesystemReferences":[], "pluginSelections":[], "sequence":1, "createdAt":"now"
        }))
        .unwrap(),
    );
    p.timeline.push(
        serde_json::from_value(json!({
            "kind":"message", "timelineId":"first", "sequence":1, "messageId":"message:input"
        }))
        .unwrap(),
    );
    commit(&mut p, "## 结果\n\n`Atlas`");
    p.run.as_mut().unwrap().status = "completed".into();
    let mut chat = vec![];
    render_chat_projection(&mut chat, &p).unwrap();
    let chat = String::from_utf8(chat).unwrap();
    assert_eq!(chat.matches("检查目录 Check the folder").count(), 1);
    assert!(chat.contains("achbit> 检查目录 Check the folder\n\n## 结果\n\n`Atlas`"));
    assert!(!chat.contains("run:test") && !chat.contains("\\n"));
    let mut history = crate::chat_style::ChatBuffer::new(true);
    render_chat_projection(&mut history, &p).unwrap();
    let mut live = crate::chat_style::ChatBuffer::new(true);
    let mut state = CliRenderState::default().interactive(true);
    state.render(&mut live, &p).unwrap();
    state.render(&mut live, &p).unwrap();
    crate::chat_style::summary(&mut live, &p).unwrap();
    assert_eq!(history.bytes, live.bytes);
    let screen = String::from_utf8(history.bytes).unwrap();
    assert_eq!(screen.matches("› ").count(), 1);
    assert_eq!(screen.matches("• ").count(), 1);
    assert_eq!(screen.matches("Check the folder").count(), 1);
    assert_eq!(screen.matches("Atlas").count(), 1);
    let mut full = vec![];
    render_projection(&mut full, &p).unwrap();
    let full = String::from_utf8(full).unwrap();
    assert!(full.contains("run:test:completed") && full.contains("user: 检查目录"));
    assert!(!full.contains('\x1b'));
}

#[test]
fn interactive_approval_keeps_the_scope_and_moves_ids_to_details() {
    let p = crate::conversation_input::fixtures::approval_projection(&["one"]);
    let mut chat = Vec::new();
    render_chat_projection(&mut chat, &p).unwrap();
    let chat = String::from_utf8(chat).unwrap();
    assert!(chat.contains("Operation one") && chat.contains("/reply 1"));
    assert!(chat.contains("F2") && chat.contains("/decision"), "{chat}");
    assert!(!chat.contains("approval:one"), "{chat}");
    let mut details = Vec::new();
    render_action_required_if_any(&mut details, &p).unwrap();
    let details = String::from_utf8(details).unwrap();
    assert!(details.contains("approval:one") && details.contains("run:test"));

    let mut request = p.human_approvals().next().unwrap().clone();
    request.preview.file_access = Some(json!({"write": ["a.txt"]}));
    request.preview.logical_targets = vec!["a.txt".into(), "b.txt".into()];
    let mut output = Vec::new();
    render_approval(&mut output, &request, ApprovalAction::Chat("/reply")).unwrap();
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("write: a.txt") && output.contains("b.txt"));
    assert_eq!(output.matches("a.txt").count(), 1);
    let p = crate::conversation_input::fixtures::approval_projection(&["one", "two"]);
    let mut chat = Vec::new();
    render_chat_projection(&mut chat, &p).unwrap();
    let chat = String::from_utf8(chat).unwrap();
    for id in ["one", "two"] {
        assert!(
            chat.contains(&format!("/reply --approval approval:{id} 1")),
            "{chat}"
        );
    }
}

#[test]
fn main_screen_commits_markdown_once_and_never_replays_terminal_controls() {
    let mut p = projection();
    let mut state = CliRenderState::default().interactive(true);
    let mut screen = crate::chat_style::ChatBuffer::new(true);
    draft(&mut p, "## 结果\n\n检查 ");
    state.render(&mut screen, &p).unwrap();
    state.render_action_required(&mut screen, &p).unwrap();
    assert_eq!(state.preview(), "## 结果\n\n检查 ");
    assert!(screen.bytes.is_empty());
    let text = "## 结果\n\n检查 **atlas-web** \x1b[2J";
    commit(&mut p, text);
    state.render(&mut screen, &p).unwrap();
    state.render(&mut screen, &p).unwrap();
    assert!(state.preview().is_empty());
    writeln!(screen, "tool \x1b[2J").unwrap();
    let transcript = String::from_utf8(screen.bytes).unwrap();
    assert_eq!(transcript.matches("atlas-web").count(), 1);
    assert_eq!(transcript.matches("## 结果").count(), 1);
    assert!(!transcript.contains("\x1b[2J"));
}

#[test]
fn chat_quotes_the_recorded_question_and_only_its_own_choice() {
    let mut p = projection();
    p.run = None;
    for (id, prompt, label) in [
        ("a", "Which columns?", "Only visible columns"),
        ("b", "Which order?", "Page order"),
    ] {
        p.interactions.push(serde_json::from_value(json!({
            "interactionId":id, "runId":"run:test","callId":id, "status":"answered", "response":"same-id",
            "kind":"question", "prompt":prompt, "options":[{"id":"same-id","label":label}],
            "allowFreeform":true,"sequence":1,"createdAt":"now"
        })).unwrap());
        p.activities.push(serde_json::from_value(json!({
            "activityId":id,"kind":"interaction","status":"completed","runId":"run:test","callId":id,
            "sequence":1,"label":prompt
        })).unwrap());
        p.timeline.push(
            serde_json::from_value(
                json!({"kind":"toolGroup","timelineId":format!("tools:{id}"),
            "sequence":1,"providerRequestId":id,"activityIds":[id]}),
            )
            .unwrap(),
        );
        p.messages.push(serde_json::from_value(json!({
            "messageId":id, "role":"user","content":"same-id","replyToInteraction":{"interactionId":id,"prompt":prompt},
            "filesystemReferences":[],"pluginSelections":[],"sequence":2,"createdAt":"now"
        })).unwrap());
        p.timeline.push(
            serde_json::from_value(
                json!({"kind":"message","timelineId":id,"sequence":2,"messageId":id}),
            )
            .unwrap(),
        );
    }
    let mut chat = crate::chat_style::ChatBuffer::new(true);
    render_chat_projection(&mut chat, &p).unwrap();
    let mut live = crate::chat_style::ChatBuffer::new(true);
    let mut state = CliRenderState::default().interactive(true);
    state.render(&mut live, &p).unwrap();
    state.render(&mut live, &p).unwrap();
    assert_eq!(chat.bytes, live.bytes);
    let text = String::from_utf8(chat.bytes).unwrap();
    assert_eq!(text.matches("↪ ").count(), 2);
    assert!(!text.contains("same-id"));
    let mut tail = text.as_str();
    for part in [
        "Re: Which columns?",
        "Only visible columns",
        "Re: Which order?",
        "Page order",
    ] {
        assert_eq!(text.matches(part).count(), 1);
        tail = tail.split_once(part).unwrap().1;
    }
    let mut full = Vec::new();
    render_projection(&mut full, &p).unwrap();
    assert_eq!(
        String::from_utf8(full)
            .unwrap()
            .matches("user: same-id")
            .count(),
        2
    );
}

#[test]
fn chat_keeps_forked_answers_and_does_not_guess_missing_choices() {
    let mut p = projection();
    p.run = None;
    for (id, source) in [
        (
            "fork",
            json!({"branchOrigin":{"sessionId":"session:source","messageId":"fork","sequence":3,
            "tip":false,"question":"Column names?","choice":"Keep original names"}}),
        ),
        (
            "old",
            json!({"replyToInteraction":{"interactionId":"missing","prompt":"Missing list?"}}),
        ),
    ] {
        let mut message = json!({"messageId":id,"role":"user","content":"legacy-id","filesystemReferences":[],
            "pluginSelections":[],"sequence":3,"createdAt":"now"});
        message
            .as_object_mut()
            .unwrap()
            .extend(source.as_object().unwrap().clone());
        p.messages.push(serde_json::from_value(message).unwrap());
        p.timeline.push(
            serde_json::from_value(
                json!({"kind":"message","timelineId":id,"sequence":3,"messageId":id}),
            )
            .unwrap(),
        );
    }
    let mut chat = crate::chat_style::ChatBuffer::new(true);
    render_chat_projection(&mut chat, &p).unwrap();
    let text = String::from_utf8(chat.bytes).unwrap();
    assert!(text.contains("Re: Column names?") && text.contains("Keep original names"));
    assert!(text.contains("Re: Missing list?"));
    assert_eq!(text.matches("legacy-id").count(), 1);
}
