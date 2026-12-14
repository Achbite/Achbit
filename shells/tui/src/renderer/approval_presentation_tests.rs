use super::*;
use serde_json::json;

#[test]
fn terminal_approval_tui_displays_commands_for_each_human_route_only() {
    let p = crate::conversation_input::fixtures::approval_projection(&["model", "one", "two"]);
    for text in [
        decision_details(Language::EnUs, Some(&p)),
        decision_lines(Language::EnUs, Some(&p))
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
