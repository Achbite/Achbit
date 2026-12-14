use super::*;
#[test]
fn upstream_service_details_reach_rust_shells() {
    let error: ConversationError = serde_json::from_value(json!({
        "code":"provider_error", "message":"Try again later.",
        "diagnostics":{"source":"providerTransport", "phase":"response",
            "category":"provider", "retryable":false, "causes":[],
            "providerError":{"code":"server_is_overloaded", "type":"service_unavailable_error",
                "retryDirective":"NO_MORE_RETRY", "retryAt":1_795_000_000_000u64}},
    }))
    .unwrap();
    let details = error.diagnostics.unwrap().provider_error.unwrap();
    assert_eq!(details.code.as_deref(), Some("server_is_overloaded"));
    assert_eq!(details.r#type.as_deref(), Some("service_unavailable_error"));
    assert_eq!(details.retry_directive.as_deref(), Some("NO_MORE_RETRY"));
    assert_eq!(details.retry_at, Some(1_795_000_000_000));
}

#[test]
fn optional_transport_details_preserve_old_errors_and_new_attempts() {
    let old: ConversationError = serde_json::from_value(
        serde_json::json!({"code":"provider_transport_failed","message":"Failed"}),
    )
    .unwrap();
    assert!(old.diagnostics.is_none());
    let attempt: ProviderAttemptProjection = serde_json::from_value(serde_json::json!({
        "providerRequestId":"request:1", "providerAttemptId":"attempt:1", "attempt":1,
        "purpose":"agent", "phase":"failed", "runId":"run:1", "updatedAt":"2026-09-16T00:00:00Z",
        "error":{"code":"provider_transport_failed","message":"Failed", "diagnostics":{
            "source":"providerTransport","phase":"send","category":"network","retryable":true,
            "isConnect":true,"causes":[{"message":"Connection reset","osCode":104,"kind":"ConnectionReset"}]
        }}
    })).unwrap();
    assert_eq!(
        attempt.error.unwrap().diagnostics.unwrap().causes[0].os_code,
        Some(104)
    );
}
