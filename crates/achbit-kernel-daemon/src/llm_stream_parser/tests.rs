use super::*;

#[test]
fn anthropic_native_replay_keeps_multiple_signatures_redaction_and_call_order() {
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Anthropic);
    let mut send = |value: Value| parser.ingest_payload(value.to_string().as_bytes()).unwrap();
    let expected = json!([
        {"type":"thinking","thinking":"first","signature":"sig-a"},
        {"type":"text","text":"Inspect files."},
        {"type":"redacted_thinking","data":"opaque-redacted"},
        {"type":"tool_use","id":"call-a","name":"read","input":{"path":"a"}},
        {"type":"thinking","thinking":"second","signature":"sig-b"},
        {"type":"tool_use","id":"call-b","name":"inspect","input":{}}
    ]);
    for (index, block) in expected.as_array().unwrap().iter().enumerate() {
        let mut initial = block.clone();
        if block["type"] == "thinking" {
            initial["signature"] = json!("");
        }
        if index == 3 {
            initial["input"] = json!({});
        }
        send(json!({"type":"content_block_start","index":index,"content_block":initial}));
        if block["type"] == "thinking" {
            send(
                json!({"type":"content_block_delta","index":index,"delta":{"type":"signature_delta","signature":block["signature"]}}),
            );
        }
        if index == 3 {
            send(
                json!({"type":"content_block_delta","index":index,"delta":{"type":"input_json_delta","partial_json":"{ \"path\": \"a\" }"}}),
            );
        }
        send(json!({"type":"content_block_stop","index":index}));
    }
    send(json!({"type":"message_delta","delta":{"stop_reason":"tool_use"}}));
    send(json!({"type":"message_stop"}));
    let result = parser.finalize_for_request("request:native").unwrap();
    assert_eq!(
        json!(result.output.provider_replay.unwrap().content),
        expected
    );
    assert!(result.output.reasoning_signature.is_none());
    assert_eq!(result.output.content, "Inspect files.");
    assert_eq!(result.output.tool_calls.len(), 2);
    assert_eq!(result.output.tool_calls[0].arguments, "{ \"path\": \"a\" }");
    assert_eq!(result.output.tool_calls[1].arguments, "{}");
}

#[test]
fn anthropic_native_replay_rejects_unrepresentable_input_instead_of_salvaging_it() {
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Anthropic);
    for value in [
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"c","name":"edit","input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{unfinished"}}),
    ] {
        parser.ingest_payload(value.to_string().as_bytes()).unwrap();
    }
    let error = parser
        .ingest_payload(br#"{"type":"content_block_stop","index":0}"#)
        .unwrap_err();
    assert_eq!(error.code, "provider_tool_arguments_unrepresentable");
    let mut incomplete = ProviderStreamAccumulator::new(ProviderStreamKind::Anthropic);
    incomplete.ingest_payload(br#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"text","signature":"opaque"}}"#).unwrap();
    incomplete
        .ingest_payload(br#"{"type":"message_stop"}"#)
        .unwrap();
    assert_eq!(
        incomplete.finalize().unwrap_err().code,
        "provider_native_block_incomplete"
    );
}

#[test]
fn anthropic_tool_input_deltas_reject_missing_or_non_text_fragments() {
    for delta in [
        json!({"type":"input_json_delta"}),
        json!({"type":"input_json_delta","partial_json":null}),
        json!({"type":"input_json_delta","partial_json":42}),
    ] {
        let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Anthropic);
        parser.ingest_payload(br#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"call:bad","name":"read","input":{}}}"#).unwrap();
        let event = json!({"type":"content_block_delta","index":0,"delta":delta});
        let error = parser
            .ingest_payload(event.to_string().as_bytes())
            .unwrap_err();
        assert_eq!(error.code, "provider_native_delta_invalid");
    }
}

#[test]
fn anthropic_text_and_thinking_deltas_preserve_block_content() {
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Anthropic);
    for event in [
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":"first"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":" second"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"thinking","thinking":"reason"}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"thinking_delta","thinking":" more"}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"signature_delta","signature":"opaque"}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"signature_delta","signature":"-signature"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_stop"}),
    ] {
        parser.ingest_payload(event.to_string().as_bytes()).unwrap();
    }
    let output = parser.finalize().unwrap().output;
    assert_eq!(output.content, "first second");
    assert_eq!(output.reasoning.as_deref(), Some("reason more"));
    assert_eq!(
        json!(output.provider_replay.unwrap().content),
        json!([
            {"type":"text","text":"first second"},
            {"type":"thinking","thinking":"reason more","signature":"opaque-signature"}
        ])
    );
}

#[test]
fn reasoning_usage_is_a_reported_output_subset_not_an_extra_token_total() {
    let mut chat = ProviderStreamAccumulator::new(ProviderStreamKind::OpenAiCompatible);
    chat.ingest_payload(br#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":6,"completion_tokens_details":{"reasoning_tokens":4}}}"#).unwrap();
    chat.ingest_payload(b"[DONE]").unwrap();
    let usage = chat.finalize().unwrap().completion.usage.unwrap();
    assert_eq!(usage.output_tokens, 6);
    assert_eq!(usage.reasoning_output_tokens, Some(4));
    for (value, expected) in [
        (None, None),
        (Some(Value::Null), None),
        (Some(json!(0)), Some(0)),
        (Some(json!(4)), Some(4)),
    ] {
        let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Responses);
        let mut event = json!({"type":"response.completed","response":{"usage":{"input_tokens":10,"output_tokens":6}}});
        if let Some(value) = value {
            event["response"]["usage"]["output_tokens_details"] = json!({"reasoning_tokens":value});
        }
        parser.ingest_payload(event.to_string().as_bytes()).unwrap();
        let usage = parser.finalize().unwrap().completion.usage.unwrap();
        assert_eq!(usage.output_tokens, 6);
        assert_eq!(usage.reasoning_output_tokens, expected);
    }
    let mut invalid = ProviderStreamAccumulator::new(ProviderStreamKind::Responses);
    invalid.ingest_payload(br#"{"type":"response.completed","response":{"usage":{"input_tokens":10,"output_tokens":6,"output_tokens_details":{"reasoning_tokens":7}}}}"#).unwrap();
    assert_eq!(
        invalid.finalize().unwrap_err().code,
        "provider_usage_invalid"
    );
}

#[test]
fn provider_input_normalization_is_shared_by_completion_and_usage_observation() {
    let cases = [
        (ProviderStreamKind::OpenAiCompatible, vec![
            json!({"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":30,"completion_tokens":6,"prompt_tokens_details":{"cached_tokens":18}}}).to_string(),
            "[DONE]".into(),
        ]),
        (ProviderStreamKind::Responses, vec![
            json!({"type":"response.completed","response":{"usage":{"input_tokens":30,"output_tokens":6,"input_tokens_details":{"cached_tokens":18,"cache_write_tokens":7}}}}).to_string(),
        ]),
        (ProviderStreamKind::Anthropic, vec![
            json!({"type":"message_start","message":{"usage":{"input_tokens":5,"cache_read_input_tokens":18,"cache_creation_input_tokens":7}}}).to_string(),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}).to_string(),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ok"}}).to_string(),
            json!({"type":"content_block_stop","index":0}).to_string(),
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":6}}).to_string(),
            json!({"type":"message_stop"}).to_string(),
        ]),
    ];
    let expected = Some(ProviderUsage {
        input_tokens: 30,
        output_tokens: 6,
        reasoning_output_tokens: None,
        cache_read_input_tokens: Some(18),
        cache_miss_input_tokens: Some(12),
    });
    for (kind, events) in cases {
        let mut parser = ProviderStreamAccumulator::new(kind);
        for event in events {
            parser.ingest_payload(event.as_bytes()).unwrap();
        }
        assert_eq!(parser.observed_usage().unwrap().usage, expected, "{kind:?}");
        assert_eq!(
            parser.finalize().unwrap().completion.usage,
            expected,
            "{kind:?}"
        );
    }
}

#[test]
fn anthropic_incomplete_input_is_unknown_not_ordinary_input_disguised_as_total() {
    for (read, write) in [(None, None), (Some(18), None), (None, Some(7))] {
        let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Anthropic);
        let mut usage = json!({"input_tokens":5});
        if let Some(read) = read {
            usage["cache_read_input_tokens"] = json!(read);
        }
        if let Some(write) = write {
            usage["cache_creation_input_tokens"] = json!(write);
        }
        for event in [
            json!({"type":"message_start","message":{"usage":usage}}),
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":6}}),
            json!({"type":"message_stop"}),
        ] {
            parser.ingest_payload(event.to_string().as_bytes()).unwrap();
        }
        assert_eq!(parser.observed_usage().unwrap().usage, None);
        assert_eq!(parser.finalize().unwrap().completion.usage, None);
    }
    assert_eq!(
        anthropic_usage(0, 0, Some(0), Some(0)).unwrap(),
        Some(ProviderUsage {
            input_tokens: 0,
            output_tokens: 0,
            reasoning_output_tokens: None,
            cache_read_input_tokens: Some(0),
            cache_miss_input_tokens: Some(0),
        })
    );
    assert!(anthropic_usage(u64::MAX, 0, Some(0), Some(1)).is_err());
    assert!(anthropic_usage(u64::MAX, 0, Some(1), Some(0)).is_err());
}

#[test]
fn anthropic_cumulative_usage_replaces_reported_counts_and_preserves_omitted_fields() {
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Anthropic);
    parser.ingest_payload(br#"{"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1,"cache_read_input_tokens":18,"cache_creation_input_tokens":7}}}"#).unwrap();
    assert_eq!(
        parser.observed_usage().unwrap().usage,
        Some(ProviderUsage {
            input_tokens: 30,
            output_tokens: 1,
            reasoning_output_tokens: None,
            cache_read_input_tokens: Some(18),
            cache_miss_input_tokens: Some(12),
        })
    );
    parser.ingest_payload(br#"{"type":"message_delta","usage":{"input_tokens":8,"output_tokens":4,"cache_read_input_tokens":20,"cache_creation_input_tokens":9}}"#).unwrap();
    parser.ingest_payload(br#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"input_tokens":null,"output_tokens":6,"cache_read_input_tokens":null}}"#).unwrap();
    parser
        .ingest_payload(br#"{"type":"message_stop"}"#)
        .unwrap();
    let observed = parser.observed_usage().unwrap();
    assert_eq!(observed.cache_write_tokens, Some(9));
    assert_eq!(
        observed.usage,
        Some(ProviderUsage {
            input_tokens: 37,
            output_tokens: 6,
            reasoning_output_tokens: None,
            cache_read_input_tokens: Some(20),
            cache_miss_input_tokens: Some(17),
        })
    );
    assert_eq!(parser.finalize().unwrap().completion.usage, observed.usage);
}

#[test]
fn anthropic_missing_cache_counts_only_become_known_when_reported() {
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Anthropic);
    parser.ingest_payload(br#"{"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1,"cache_read_input_tokens":null,"cache_creation_input_tokens":null}}}"#).unwrap();
    assert_eq!(parser.observed_usage().unwrap().usage, None);
    parser
        .ingest_payload(
            br#"{"type":"message_delta","usage":{"output_tokens":3,"cache_read_input_tokens":0}}"#,
        )
        .unwrap();
    assert_eq!(parser.observed_usage().unwrap().usage, None);
    parser.ingest_payload(br#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":6,"cache_creation_input_tokens":7}}"#).unwrap();
    parser
        .ingest_payload(br#"{"type":"message_stop"}"#)
        .unwrap();
    assert_eq!(
        parser.finalize().unwrap().completion.usage,
        Some(ProviderUsage {
            input_tokens: 12,
            output_tokens: 6,
            reasoning_output_tokens: None,
            cache_read_input_tokens: Some(0),
            cache_miss_input_tokens: Some(12),
        })
    );
}

#[test]
fn anthropic_cumulative_usage_still_rejects_invalid_counts() {
    for field in [
        "input_tokens",
        "output_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
    ] {
        let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Anthropic);
        let mut event = json!({"type":"message_delta","usage":{}});
        event["usage"][field] = json!(-1);
        assert_eq!(
            parser
                .ingest_payload(event.to_string().as_bytes())
                .unwrap_err()
                .code,
            "provider_usage_invalid",
            "{field}"
        );
    }
}

#[test]
fn responses_preserves_cache_write_usage_without_inventing_missing_values() {
    for writes in [None, Some(0), Some(12)] {
        let mut details = json!({"cached_tokens":18});
        if let Some(writes) = writes {
            details["cache_write_tokens"] = json!(writes);
        }
        let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Responses);
        parser
            .ingest_payload(
                json!({"type":"response.completed","response":{"usage":{
                    "input_tokens":30,"output_tokens":6,"input_tokens_details":details,
                }}})
                .to_string()
                .as_bytes(),
            )
            .unwrap();
        assert_eq!(parser.observed_usage().unwrap().cache_write_tokens, writes);
        let completed = parser.finalize().unwrap();
        assert_eq!(completed.completion.usage.unwrap().input_tokens, 30);
    }
}

#[test]
fn upstream_stream_failures_preserve_details_without_becoming_protocol_errors() {
    let reported = json!({
        "code":"server_is_overloaded", "type":"service_unavailable_error",
        "message":"Our servers are currently overloaded. Please try again later.",
        "headers":{"x-retry-metadata":"NO_MORE_RETRY", "authorization":"not-public"},
    });
    for payload in [
        json!({"type":"error", "error":reported}),
        json!({"type":"response.failed", "response":{"error":reported}}),
    ] {
        let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Responses);
        let failure = parser
            .ingest_payload(payload.to_string().as_bytes())
            .unwrap_err()
            .into_failure(None, None);
        assert_eq!(failure["message"], reported["message"]);
        assert_eq!(failure["diagnostics"]["category"], "provider");
        assert_eq!(failure["diagnostics"]["retryable"], false);
        assert_eq!(
            failure["diagnostics"]["providerError"],
            json!({
                "code":"server_is_overloaded", "type":"service_unavailable_error",
                "retryDirective":"NO_MORE_RETRY",
            })
        );
        assert!(crate::provider_transport::valid_diagnostics(
            &failure["diagnostics"]
        ));
        assert!(!failure.to_string().contains("not-public"));
    }
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Responses);
    let failure = parser
        .ingest_payload(br#"{"type":"error","code":"server_error","message":"Unavailable"}"#)
        .unwrap_err()
        .into_failure(None, None);
    assert_eq!(
        failure["diagnostics"]["providerError"]["code"],
        "server_error"
    );
    assert_eq!(failure["message"], "Unavailable");

    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Responses);
    let failure = parser.ingest_payload(br#"{"type":"response.incomplete","response":{"incomplete_details":{"reason":"max_output_tokens"}}}"#)
        .unwrap_err().into_failure(None, None);
    assert_eq!(failure["diagnostics"]["category"], "provider");
    assert!(failure["message"]
        .as_str()
        .unwrap()
        .contains("max_output_tokens"));

    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Responses);
    let failure = parser
        .ingest_payload(b"invalid json")
        .unwrap_err()
        .into_failure(None, None);
    assert_eq!(failure["code"], "provider_stream_json_invalid");
    assert!(
        failure.get("diagnostics").is_none(),
        "transport owns local protocol diagnostics"
    );
}

#[test]
fn truncated_chat_and_anthropic_turns_cannot_finalize_even_with_complete_tool_json() {
    for reason in ["length", "max_tokens"] {
        let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::OpenAiCompatible);
        parser.ingest_payload(json!({"choices":[{"delta":{"content":"unfinished", "tool_calls":[{"index":0,"id":"call-1","function":{"name":"fs_read","arguments":"{}"}}]},"finish_reason":reason}]}).to_string().as_bytes()).unwrap();
        parser.ingest_payload(b"[DONE]").unwrap();
        let error = parser
            .finalize_for_request("request:truncated")
            .unwrap_err();
        assert_eq!(error.code, "provider_output_truncated");
        assert!(error.message.contains(reason));
    }
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Anthropic);
    parser
        .ingest_payload(br#"{"type":"message_delta","delta":{"stop_reason":"max_tokens"}}"#)
        .unwrap();
    parser
        .ingest_payload(br#"{"type":"message_stop"}"#)
        .unwrap();
    assert_eq!(
        parser
            .finalize_for_request("request:anthropic")
            .unwrap_err()
            .code,
        "provider_output_truncated"
    );
}

#[test]
fn aggregate_session_stream_preserves_raw_arguments_for_session_admission() {
    for arguments in ["{\"path\":", "", "[]", "{\"path\":\"probe.txt\"}"] {
        let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::OpenAiCompatible);
        parser.ingest_payload(json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-raw","function":{"name":"fs_read","arguments":arguments}}]},"finish_reason":"tool_calls"}]}).to_string().as_bytes()).unwrap();
        parser.ingest_payload(b"[DONE]").unwrap();
        let output = parser.finalize_for_request("request:raw").unwrap().output;
        assert_eq!(output.tool_calls[0].arguments, arguments);
    }
}

#[test]
fn responses_summary_stays_distinct_from_native_reasoning_text() {
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Responses);
    let emissions = parser.ingest_payload(br#"{"type":"response.reasoning_summary_text.delta","output_index":0,"delta":"Display summary."}"#).unwrap();
    assert_eq!(emissions[0].event["kind"], "summary");
    assert_eq!(emissions[0].event["content"], "Display summary.");
    let item = json!({"type":"reasoning", "id":"reasoning:summary", "summary":[{"type":"summary_text","text":"Display summary."}]});
    parser
        .ingest_payload(
            json!({"type":"response.output_item.done","output_index":0,"item":item})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    parser
        .ingest_payload(br#"{"type":"response.completed","response":{}}"#)
        .unwrap();
    let result = parser.finalize_for_request("request:summary").unwrap();
    assert!(result.output.reasoning.is_none());
}

#[test]
fn openai_text_does_not_require_reasoning() {
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::OpenAiCompatible);
    parser
        .ingest_payload(br#"{"choices":[{"delta":{"content":"OK"},"finish_reason":"stop"}]}"#)
        .unwrap();
    parser.ingest_payload(b"[DONE]").unwrap();
    let result = parser.finalize().unwrap();
    assert_eq!(result.output.content, "OK");
    assert!(result.output.reasoning.is_none());
}

#[test]
fn openai_reasoning_is_emitted_incrementally_and_preserved() {
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::OpenAiCompatible);
    let first = parser
        .ingest_payload(br#"{"choices":[{"delta":{"reasoning_content":"inspect "}}]}"#)
        .unwrap();
    let second = parser
        .ingest_payload(
            br#"{"choices":[{"delta":{"reasoning_content":"workspace"},"finish_reason":"tool_calls"}]}"#,
        )
        .unwrap();
    parser.ingest_payload(b"[DONE]").unwrap();

    assert_eq!(
        first[0].event,
        json!({ "type": "reasoning_delta", "content": "inspect " })
    );
    assert_eq!(
        second[0].event,
        json!({ "type": "reasoning_delta", "content": "workspace" })
    );
    assert_eq!(
        parser.finalize().unwrap().output.reasoning.as_deref(),
        Some("inspect workspace")
    );
}

#[test]
fn openai_cache_usage_is_preserved_as_provider_fact() {
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::OpenAiCompatible);
    parser
        .ingest_payload(
            br#"{"choices":[],"usage":{"input_tokens":30,"output_tokens":6,"input_tokens_details":{"cached_tokens":18}}}"#,
        )
        .unwrap();
    parser.ingest_payload(b"[DONE]").unwrap();
    let result = parser.finalize().unwrap();
    assert_eq!(
        result.completion.usage,
        Some(ProviderUsage {
            input_tokens: 30,
            output_tokens: 6,
            reasoning_output_tokens: None,
            cache_read_input_tokens: Some(18),
            cache_miss_input_tokens: Some(12),
        })
    );
}

#[test]
fn provider_cache_fields_must_partition_the_full_input() {
    assert_eq!(
        cache_usage_from_total(30, Some(18), None).unwrap(),
        Some((18, 12))
    );
    assert_eq!(
        cache_usage_from_total(30, None, Some(12)).unwrap(),
        Some((18, 12))
    );
    assert!(cache_usage_from_total(30, Some(18), Some(10)).is_err());
    assert!(cache_usage_from_total(30, Some(18), Some(14)).is_err());
}

#[test]
fn provider_without_native_tool_ids_gets_request_scoped_call_identity() {
    fn call_id(request_id: &str) -> String {
        let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Ollama);
        parser
            .ingest_payload(
                br#"{"message":{"tool_calls":[{"function":{"name":"fs.list","arguments":{"path":"."}}}]},"done":true,"prompt_eval_count":1,"eval_count":1}"#,
            )
            .unwrap();
        parser
            .finalize_for_request(request_id)
            .unwrap()
            .output
            .tool_calls[0]
            .id
            .clone()
    }

    assert_eq!(call_id("request-a"), "provider-tool:request-a:0");
    assert_eq!(call_id("request-b"), "provider-tool:request-b:0");
    assert_ne!(call_id("request-a"), call_id("request-b"));
}

#[test]
fn openai_tool_call_preserves_canonical_name_and_arguments() {
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::OpenAiCompatible);
    parser
        .ingest_payload(
            br#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"fs.read","arguments":"{\"path\":\"README.md\"}"}}]},"finish_reason":"tool_calls"}]}"#,
        )
        .unwrap();
    parser.ingest_payload(b"[DONE]").unwrap();
    let result = parser.finalize().unwrap();
    assert_eq!(result.output.tool_calls[0].name, "fs.read");
    assert_eq!(result.output.tool_calls[0].arguments["path"], "README.md");
}

#[test]
fn tool_argument_deltas_stream_before_completion_without_changing_final_input() {
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::OpenAiCompatible);
    let mut received = String::new();
    for fragment in ["{\"title\":\"", "Plan", "\",\"steps\":[]}"] {
        let events = parser.ingest_payload(json!({"choices":[{"delta":{"tool_calls":[{
            "index": 2, "id": "call-plan", "function": {"name":"plan_publish", "arguments":fragment}
        }]}}]}).to_string().as_bytes()).unwrap();
        assert!(!parser.source_done());
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event["type"], "tool_call_delta");
        assert_eq!(events[0].event["callIndex"], 2);
        received.push_str(events[0].event["argumentsDelta"].as_str().unwrap());
    }
    parser.ingest_payload(b"[DONE]").unwrap();
    let result = parser.finalize().unwrap();
    assert_eq!(
        result.output.tool_calls[0].arguments,
        serde_json::from_str::<Value>(&received).unwrap()
    );
}

#[test]
fn responses_tool_preview_preserves_native_index_and_rejects_conflicting_completion() {
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Responses);
    let input = json!({"title":"Preview"}).to_string();
    let mut item = json!({"type":"function_call", "id":"item-plan", "call_id":"call-plan", "name":"plan_publish", "arguments":""});
    parser
        .ingest_payload(
            json!({"type":"response.output_item.added", "output_index":3, "item":item})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    let events = parser.ingest_payload(json!({"type":"response.function_call_arguments.delta", "output_index":3, "delta":input}).to_string().as_bytes()).unwrap();
    assert_eq!(events[0].event["outputIndex"], 3);
    assert_eq!(events[0].event["argumentsDelta"], input);
    let mut missing_completion = parser.clone();
    missing_completion
        .ingest_payload(br#"{"type":"response.completed","response":{}}"#)
        .unwrap();
    assert_eq!(
        missing_completion
            .finalize_for_request("request:preview")
            .unwrap_err()
            .code,
        "provider_response_item_terminal_missing"
    );
    let mut conflicting = parser.clone();
    item["arguments"] = json!("{}");
    assert_eq!(
        conflicting
            .ingest_payload(
                json!({"type":"response.output_item.done", "output_index":3, "item":item})
                    .to_string()
                    .as_bytes()
            )
            .unwrap_err()
            .code,
        "provider_tool_call_arguments_conflict"
    );
    item["arguments"] = json!(input);
    let done = parser
        .ingest_payload(
            json!({"type":"response.output_item.done", "output_index":3, "item":item})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    assert!(done
        .iter()
        .all(|event| event.event["type"] != "tool_call_delta"));
    parser
        .ingest_payload(br#"{"type":"response.completed","response":{}}"#)
        .unwrap();
    let result = parser.finalize().unwrap();
    assert_eq!(result.output.tool_calls[0].arguments["title"], "Preview");
}

#[test]
fn anthropic_input_json_delta_emits_tool_preview() {
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Anthropic);
    parser.ingest_payload(br#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"call-plan","name":"plan_publish","input":{}}}"#).unwrap();
    let events = parser.ingest_payload(br#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"title\":\"Plan\"}"}}"#).unwrap();
    assert_eq!(events[0].event["argumentsDelta"], "{\"title\":\"Plan\"}");
    assert!(!parser.source_done());
    parser
        .ingest_payload(br#"{"type":"content_block_stop","index":1}"#)
        .unwrap();
    parser
        .ingest_payload(br#"{"type":"message_stop"}"#)
        .unwrap();
    assert_eq!(
        parser.finalize().unwrap().output.tool_calls[0].arguments["title"],
        "Plan"
    );
}

#[test]
fn responses_hosted_search_is_preserved_with_text_and_cache_usage() {
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Responses);
    let text = parser
        .ingest_payload(
            br#"{"type":"response.output_text.delta","output_index":0,"delta":"Current result."}"#,
        )
        .unwrap();
    let message_item = json!({
        "type": "message",
        "id": "msg_1",
        "role": "assistant",
        "status": "completed",
        "content": [{ "type": "output_text", "text": "Current result.", "annotations": [] }],
    });
    let item = json!({
        "type": "web_search_call",
        "id": "ws_1",
        "status": "completed",
        "action": { "type": "search", "queries": ["current result"] },
    });
    let failed_item = json!({
        "type": "web_search_call",
        "id": "ws_2",
        "status": "failed",
        "action": { "type": "open_page", "url": "https://example.com/unavailable" },
    });
    let item_without_action = json!({
        "type": "web_search_call",
        "id": "ws_3",
        "status": "completed",
    });
    parser
        .ingest_payload(
            json!({
                "type": "response.output_item.done",
                "output_index": 0,
                "item": message_item.clone(),
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
    parser
        .ingest_payload(
            json!({
                "type": "response.output_item.done",
                "output_index": 1,
                "item": item.clone(),
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
    parser
        .ingest_payload(
            json!({
                "type": "response.output_item.done",
                "output_index": 2,
                "item": failed_item.clone(),
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
    let emissions = parser
        .ingest_payload(
            json!({
                "type": "response.output_item.done",
                "output_index": 3,
                "item": item_without_action.clone(),
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
    assert!(emissions.iter().any(|emission| {
        emission.event["type"] == "output_item_completed"
            && emission.event["item"] == item_without_action
    }));
    parser
        .ingest_payload(
            br#"{"type":"response.completed","response":{"usage":{"input_tokens":30,"output_tokens":6,"input_tokens_details":{"cached_tokens":18}}}}"#,
        )
        .unwrap();
    let result = parser.finalize().unwrap();

    assert_eq!(
        text[0].event,
        json!({
            "type": "text_delta",
            "output_index": 0,
            "content": "Current result.",
        })
    );
    assert_eq!(result.output.content, "Current result.");
    assert_eq!(
        result.output.hosted_web_search_calls,
        vec![item.clone(), failed_item.clone(), item_without_action]
    );
    assert_eq!(
        result.completion.usage,
        Some(ProviderUsage {
            input_tokens: 30,
            output_tokens: 6,
            reasoning_output_tokens: None,
            cache_read_input_tokens: Some(18),
            cache_miss_input_tokens: Some(12),
        })
    );
}

#[test]
fn responses_session_stream_preserves_invalid_arguments_until_native_completion() {
    let item = json!({
        "type":"function_call", "call_id":"native:bad", "name":"fs_read",
        "arguments":"{\"path\":", "status":"completed"
    });
    let input = json!({"type":"response.output_item.done","output_index":0,"item":item});
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Responses);
    let emissions = parser.ingest_payload(input.to_string().as_bytes()).unwrap();
    assert_eq!(emissions.len(), 2);
    assert_eq!(emissions[0].event["type"], "tool_call_delta");
    assert_eq!(emissions[0].event["argumentsDelta"], item["arguments"]);
    assert_eq!(emissions[1].event["type"], "output_item_completed");
    assert_eq!(emissions[1].event["item"], item);
    parser.ingest_payload(br#"{"type":"response.completed","response":{"usage":{"input_tokens":30,"output_tokens":6}}}"#).unwrap();
    let result = parser.finalize_for_request("request:session").unwrap();
    assert!(
        result.output.tool_calls.is_empty(),
        "Session owns decoding native calls"
    );
    assert_eq!(result.completion.usage.unwrap().input_tokens, 30);

    let mut incomplete = ProviderStreamAccumulator::new(ProviderStreamKind::Responses);
    incomplete
        .ingest_payload(input.to_string().as_bytes())
        .unwrap();
    assert_eq!(
        incomplete
            .finalize_for_request("request:interrupted")
            .unwrap_err()
            .code,
        "provider_stream_native_terminal_missing"
    );

    let mut probe = ProviderStreamAccumulator::new(ProviderStreamKind::Responses);
    probe.ingest_payload(input.to_string().as_bytes()).unwrap();
    probe
        .ingest_payload(br#"{"type":"response.completed","response":{}}"#)
        .unwrap();
    assert_eq!(
        probe.finalize().unwrap_err().code,
        "provider_tool_call_arguments_invalid"
    );
}

#[test]
fn responses_function_call_requires_native_call_id() {
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Responses);
    let error = parser
        .ingest_payload(
            br#"{"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","name":"fs_read","arguments":"{}"}}"#,
        )
        .expect_err("missing call_id must fail");

    assert_eq!(error.code, "provider_tool_call_invalid");
}

#[test]
fn responses_streamed_content_requires_matching_native_output_item() {
    for payload in [
        br#"{"type":"response.output_text.delta","output_index":0,"delta":"partial"}"#.as_slice(),
        br#"{"type":"response.reasoning_text.delta","output_index":0,"delta":"partial"}"#
            .as_slice(),
    ] {
        let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Responses);
        parser.ingest_payload(payload).unwrap();
        parser
            .ingest_payload(br#"{"type":"response.completed","response":{}}"#)
            .unwrap();

        let error = parser
            .finalize()
            .expect_err("streamed content without a native completed item must fail");
        assert_eq!(error.code, "provider_response_item_terminal_missing");
    }
}

#[test]
fn responses_output_items_are_emitted_in_native_output_index_order() {
    let mut parser = ProviderStreamAccumulator::new(ProviderStreamKind::Responses);
    let items = [
        json!({
            "type": "message",
            "id": "msg_intro",
            "role": "assistant",
            "status": "completed",
            "content": [{ "type": "output_text", "text": "Searching." }],
        }),
        json!({
            "type": "web_search_call",
            "id": "ws_1",
            "status": "completed",
            "action": { "type": "search", "queries": ["current compiler release"] },
        }),
        json!({
            "type": "message",
            "id": "msg_final",
            "role": "assistant",
            "status": "completed",
            "content": [{ "type": "output_text", "text": "Found it." }],
        }),
    ];
    let mut completed_outputs = Vec::new();
    for output_index in [2, 0, 1] {
        let emissions = parser
            .ingest_payload(
                json!({
                    "type": "response.output_item.done",
                    "output_index": output_index,
                    "item": items[output_index].clone(),
                })
                .to_string()
                .as_bytes(),
            )
            .unwrap();
        completed_outputs.extend(emissions.iter().filter_map(|emission| {
            (emission.event.get("type").and_then(Value::as_str) == Some("output_item_completed"))
                .then(|| {
                    Some((
                        emission.event.get("output_index")?.as_i64()?,
                        emission.event.get("item")?.clone(),
                    ))
                })
                .flatten()
        }));
    }
    let terminal_emissions = parser
        .ingest_payload(br#"{"type":"response.completed","response":{}}"#)
        .unwrap();
    completed_outputs.extend(terminal_emissions.iter().filter_map(|emission| {
        (emission.event.get("type").and_then(Value::as_str) == Some("output_item_completed"))
            .then(|| {
                Some((
                    emission.event.get("output_index")?.as_i64()?,
                    emission.event.get("item")?.clone(),
                ))
            })
            .flatten()
    }));

    parser.finalize().unwrap();
    assert_eq!(
        completed_outputs
            .iter()
            .map(|output| output.0)
            .collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    assert_eq!(
        completed_outputs
            .iter()
            .map(|output| output.1.clone())
            .collect::<Vec<_>>(),
        items
    );
}
