use super::*;
use serde_json::json;

#[test]
fn terminal_approval_tui_displays_commands_for_each_human_route_only() {
    let p = crate::conversation_input::fixtures::approval_projection(&["model", "one", "two"]);
    for text in [
        decision_details(Language::EnUs, Some(&p)),
        decision_lines(Language::EnUs, Some(&p), u16::MAX)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    ] {
        assert!(!text.contains("Operation model") && !text.contains("/reply 1"));
        for id in ["one", "two"] {
            assert!(
                text.contains(&format!("Operation {id}"))
                    && text.contains(&format!("/reply --approval approval:{id} 2"))
            );
        }
    }
}

#[test]
fn terminal_approval_recovery_preserves_the_operation_and_replaces_only_actions() {
    let mut p = crate::conversation_input::fixtures::approval_projection(&["one"]);
    p.pending_approvals.as_mut().unwrap()[0]
        .preview
        .authorization_scope = Some("sessionBrowser".into());
    for locale in [Language::EnUs, Language::ZhCn] {
        let browser_hint = locale.text("tui.browserAuthorizationScope");
        p.run.as_mut().unwrap().approval_recovery = None;
        assert!(decision_details(locale, Some(&p)).contains(browser_hint));
        p.run.as_mut().unwrap().approval_recovery =
            Some(achbit_kernel_client::ApprovalRecovery::Reassess);
        assert_eq!(run_label(locale, Some(&p)), locale.text("tui.waiting"));
        for display in [
            decision_details(locale, Some(&p)),
            decision_lines(locale, Some(&p), u16::MAX)
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        ] {
            assert!(
                display.contains("Operation one")
                    && display.contains("/reassess")
                    && display.contains("/cancel"),
                "{display}"
            );
            assert!(
                !display.contains("/reply")
                    && display.contains(locale.text("agent.approval.reassess"))
            );
            assert!(!display.contains(browser_hint));
            assert!(!display.contains(locale.text("tui.inputQueuedHint")));
        }
    }
}

#[test]
fn model_review_and_user_decision_have_distinct_actions_and_exact_details() {
    let mut projection: SessionProjection = serde_json::from_value(json!({
        "schemaVersion":achbit_kernel_client::SESSION_PROJECTION_VERSION,"sessionId":"session:test","revision":1,
        "display":{"creationTitle":"Review"},"workspaceBindings":[],"sessionDirectoryIndexes":[],"messages":[],"queuedInputs":[],
        "narratives":[],"timeline":[],"plans":[],"interactions":[],"contextCompositions":[],"tokenUsageHistory":[],"activities":[],"artifacts":[],"deliverables":[],
        "permissionOverrides":{},"effectivePermissions":null,"shellAuthorizations":[],
        "tokenUsage":{"providerCallCount":0,"reportedCallCount":0,"inputTokens":0,"outputTokens":0,"cacheReadInputTokens":0,"cacheMissInputTokens":0,"cacheAvailable":false,"cacheComplete":false},
        "totalTokenUsage": {"providerCallCount":0,"reportedCallCount":0,"inputTokens":0,"outputTokens":0,"cacheReadInputTokens":0,"cacheMissInputTokens":0,"cacheAvailable":false,"cacheComplete":false},
        "run":{"runId":"run:test","profileId":"profile:test","workspaceBindings":[],"status":"running"},
        "pendingApproval":{"approvalId":"approval:test","runId":"run:test","callId":"call:test","sequence":2,"createdAt":"now",
            "preview":{"summary":"Inspect","effects":["process"],"logicalTargets":["."],"approvalReviewer":"agent",
                "operation":{"toolName":"bash","arguments":{"command":"git status"},"workspaceRoot":"/project","executionScope":"workspace"},
                "fileAccess":{"read":["/references"],"write":[]}}}
    })).unwrap();
    let reviewing = decision_details(Language::ZhCn, Some(&projection));
    assert!(reviewing.contains("模型正在审查"));
    assert!(
        reviewing.contains("git status")
            && reviewing.contains("/project")
            && reviewing.contains("/references")
    );
    assert!(!reviewing.contains("/reply"));
    projection.run.as_mut().unwrap().status = "waiting".into();
    assert!(!decision_details(Language::ZhCn, Some(&projection)).contains("/reply"));
    projection.pending_approval.as_mut().unwrap().preview.review =
        Some(json!({"decision":"ask","reason":"Scope needs confirmation"}));
    for status in ["waiting", "running"] {
        projection.run.as_mut().unwrap().status = status.into();
        let handoff = decision_details(Language::ZhCn, Some(&projection));
        assert!(handoff.contains("/reply") && handoff.contains("Scope needs confirmation"));
    }
}

#[test]
fn terminal_approval_github_login_keeps_the_operation_and_reply_in_both_languages() {
    let mut p = crate::conversation_input::fixtures::waiting_projection(
        "pendingApproval",
        json!({
            "approvalId":"approval:test","callId":"call:test","runId":"run:test","sequence":2,"createdAt":"now",
            "preview":{"summary":"Run github.search: https://api.github.com","reviewPolicy":{"githubConnection":true},
                "effects":["network"],"logicalTargets":["https://api.github.com"],
                "operation":{"toolName":"github.search","arguments":{"query":"original {0}"}}}
        }),
    );
    let command = "achbit-cli plugins github login";
    for (language, instruction) in [
        (Language::ZhCn, "连接 GitHub"),
        (Language::EnUs, "Connect GitHub"),
    ] {
        let details = decision_details(language, Some(&p));
        assert!(details.contains("original {0}"));
        for text in [
            details,
            decision_lines(language, Some(&p), u16::MAX)
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        ] {
            assert!(text.contains("github.search") && text.contains("/reply"));
            assert!(text.contains(instruction), "{text}");
            assert_eq!(text.matches(command).count(), 1);
        }
    }
    p.run.as_mut().unwrap().approval_recovery =
        Some(achbit_kernel_client::ApprovalRecovery::Reassess);
    let recovered = decision_details(Language::ZhCn, Some(&p));
    assert!(recovered.contains("original {0}") && recovered.contains("github.search"));
    assert!(recovered.contains("/reassess") && !recovered.contains(command));
    p.run.as_mut().unwrap().approval_recovery = None;
    let legacy = format!("Warning {{0}}. Run {command} on the Host.");
    p.pending_approval.as_mut().unwrap().preview.summary = legacy.clone();
    let details = decision_details(Language::ZhCn, Some(&p));
    assert!(details.contains(&legacy));
    assert_eq!(details.matches(command).count(), 1);
}
