use super::*;

#[test]
fn gemini_signature_roundtrips_from_stream_to_next_tool_request() {
    let mut parser = crate::llm_stream_parser::ProviderStreamAccumulator::new(
        ProviderStreamKind::OpenAiCompatible,
    );
    parser
        .ingest_payload(
            json!({"choices":[{"delta":{"tool_calls":[{
        "index":0, "id":"native-call", "function":{"name":"read", "arguments":"{}"},
        "extra_content":{"google":{"thought_signature":"opaque-signature"}}
    }]},"finish_reason":"tool_calls"}]})
            .to_string()
            .as_bytes(),
        )
        .unwrap();
    parser.ingest_payload(b"[DONE]").unwrap();
    let output = parser.finalize().unwrap().output;
    assert_eq!(
        output.tool_calls[0].thought_signature.as_deref(),
        Some("opaque-signature")
    );
    let call: LocalProviderToolCall = serde_json::from_value(json!({
        "callId":"call:read", "providerCallId":output.tool_calls[0].id,
        "name":"read", "input":{}, "thoughtSignature":output.tool_calls[0].thought_signature
    }))
    .unwrap();
    let wire = openai_tool_call(&call);
    assert_eq!(
        wire.pointer("/extra_content/google/thought_signature")
            .unwrap(),
        "opaque-signature"
    );
    assert_eq!(wire["function"]["arguments"], "{}");
}

#[tokio::test]
async fn conversation_title_uses_tool_free_stream_records_usage_and_keeps_failures() {
    use axum::{
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
        routing::post,
        Json, Router,
    };
    use std::sync::Mutex;

    let received = Arc::new(Mutex::new(Vec::new()));
    let captured = received.clone();
    let server = Router::new().route("/chat/completions", post(move |headers: HeaderMap, Json(body): Json<Value>| {
        let captured = captured.clone();
        async move {
            let mut requests = captured.lock().unwrap();
            requests.push((headers, body));
            if requests.len() == 3 {
                return (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error":{"message":"title quota exhausted","code":"quota"}}))).into_response();
            }
            let title = if requests.len() == 1 { " 文件读取性能分析 " } else { "读取\n分析" };
            let chunk = json!({"model":"fixture-model","choices":[{"index":0,"delta":{"content":title},"finish_reason":"stop"}],
                "usage":{"prompt_tokens":12,"completion_tokens":5}});
            ([("content-type", "text/event-stream")], format!("data: {chunk}\n\ndata: [DONE]\n\n")).into_response()
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    let directory = std::env::temp_dir().join(
        crate::new_runtime_ref("title-test")
            .unwrap()
            .replace(':', "-"),
    );
    let path = directory.join("usage.sqlite3");
    let store = Arc::new(crate::model_usage::UsageStore::open(&path).unwrap());
    let mut profile = test_profile("openaiCompatible");
    profile.base_url = Some(format!("http://{address}"));
    profile.api_key = Some("title-test-key".into());
    profile.reasoning_effort = Some("high".into());
    profile.hosted_web_search = Some("native".into());
    let client = reqwest::Client::builder()
        .no_proxy()
        .retry(reqwest::retry::never())
        .build()
        .unwrap();
    let mut results = Vec::new();
    for number in 0..3 {
        let request_id = format!("title:{number}");
        let mut usage = store.begin(&profile, &json!({"sessionId":"session:title","requestId":request_id,"purpose":"conversationTitle"})).unwrap();
        results.push(
            generate_conversation_title(
                &client,
                &profile,
                "session:title",
                &request_id,
                "整理读取工具耗时统计",
                &mut usage,
            )
            .await,
        );
    }
    task.abort();
    let _ = task.await;
    drop(store);
    let records = {
        let database = rusqlite::Connection::open(&path).unwrap();
        let mut query = database
            .prepare("SELECT record FROM provider_usage ORDER BY started_at,id")
            .unwrap();
        query
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|row| serde_json::from_str::<Value>(&row.unwrap()).unwrap())
            .collect::<Vec<_>>()
    };
    std::fs::remove_dir_all(&directory).unwrap();
    assert_eq!(results[0].as_ref().unwrap(), "文件读取性能分析");
    assert_eq!(
        results[1].as_ref().unwrap_err().code,
        "conversation_title_invalid"
    );
    let error = results[2].as_ref().unwrap_err();
    assert_eq!(error.http_status, Some(429));
    assert!(error.safe_message().contains("title quota exhausted"));
    let requests = received.lock().unwrap();
    assert_eq!(requests.len(), 3, "failed title requests must not retry");
    for (headers, request) in requests.iter() {
        assert_eq!(headers["x-achbit-session-id"], "session:title");
        assert_eq!(headers["x-achbit-request-purpose"], "conversationTitle");
        assert!(request.get("tools").is_none());
        assert_eq!(
            request["max_tokens"], 512,
            "reasoning budget remains within the original profile limit"
        );
        assert_eq!(request["reasoning_effort"], "low");
        assert_eq!(request["messages"][1]["content"], "整理读取工具耗时统计");
    }
    assert_eq!(profile.reasoning_effort.as_deref(), Some("high"));
    assert_eq!(records.len(), 3);
    for record in &records {
        assert!(record["completedAt"].as_u64().unwrap() >= record["startedAt"].as_u64().unwrap());
        assert!(record["durationMs"].as_f64().unwrap() > 0.0);
    }
    let success = records
        .iter()
        .find(|record| record["requestId"] == "title:0")
        .unwrap();
    assert_eq!(success["purpose"], "conversationTitle");
    assert_eq!(success["sessionId"], "session:title");
    assert_eq!(success["inputTokens"], 12);
    assert_eq!(success["outputTokens"], 5);
    assert_eq!(success["runId"], Value::Null);
}

#[test]
fn upstream_http_errors_keep_details_and_header_directives_without_retrying() {
    let body = br#"{"error":{"code":"server_is_overloaded","type":"service_unavailable_error","message":"Try again later.","headers":{"x-retry-metadata":"BODY_DIRECTIVE"}}}"#;
    let failure = provider_http_failure(
        503,
        body,
        Some(&crate::provider_transport::RetryAdvice::read(|name| {
            (name == "x-retry-metadata").then_some("NO_MORE_RETRY")
        })),
        None,
    );
    assert_eq!(
        failure["message"],
        "Provider returned HTTP 503: Try again later."
    );
    assert_eq!(failure["diagnostics"]["category"], "provider");
    assert_eq!(failure["diagnostics"]["retryable"], false);
    assert_eq!(
        failure["diagnostics"]["providerError"],
        json!({
            "code":"server_is_overloaded", "type":"service_unavailable_error",
            "retryDirective":"NO_MORE_RETRY", "httpStatus":503,
        })
    );
    assert!(crate::provider_transport::valid_diagnostics(
        &failure["diagnostics"]
    ));
    let failure = provider_http_failure(502, b"upstream unavailable", None, None);
    assert_eq!(failure["message"], "Provider returned HTTP 502.");
    assert_eq!(failure["diagnostics"]["category"], "provider");
    assert_eq!(
        failure["diagnostics"]["providerError"],
        json!({"httpStatus":502})
    );
}

#[test]
fn upstream_http_errors_keep_vendor_status_and_numeric_code() {
    for (status, body, expected) in [
        (
            529,
            r#"{"error":{"type":"overloaded_error","message":"Overloaded"}}"#,
            json!({"httpStatus":529,"type":"overloaded_error"}),
        ),
        (
            503,
            r#"{"error":{"code":503,"status":"UNAVAILABLE","message":"High demand"}}"#,
            json!({"httpStatus":503,"code":"503","status":"UNAVAILABLE"}),
        ),
        (
            429,
            r#"{"error":{"code":"insufficient_quota","message":"Quota exceeded"}}"#,
            json!({"httpStatus":429,"code":"insufficient_quota"}),
        ),
        (
            402,
            r#"{"error":{"message":"Insufficient Balance"}}"#,
            json!({"httpStatus":402}),
        ),
    ] {
        let failure = provider_http_failure(status, body.as_bytes(), None, None);
        assert_eq!(failure["diagnostics"]["providerError"], expected);
        assert_eq!(failure["diagnostics"]["retryable"], false);
        assert!(crate::provider_transport::valid_diagnostics(
            &failure["diagnostics"]
        ));
    }
}

#[tokio::test]
async fn probe_send_failure_keeps_native_cause_without_credentials() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let failure = failed_loopback_probe(format!("http://{address}/v1?key=probe-secret")).await;
    assert_eq!(failure.code, "provider_transport_failed");
    let message = failure.safe_message();
    assert!(message.contains("[send]"));
    #[cfg(windows)]
    let refused = "os error 10061"; // WSAECONNREFUSED, regardless of the OS language.
    #[cfg(not(windows))]
    let refused = "Connection refused";
    assert!(message.contains(refused), "{message}");
    assert!(!message.contains("probe-secret"));
}

#[tokio::test]
async fn probe_body_failure_keeps_the_read_phase_and_original_cause() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "probe did not connect"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("accept probe: {error}"),
            }
        };
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut request = Vec::new();
        let mut bytes = [0; 4096];
        let request_length = loop {
            let read = socket.read(&mut bytes).unwrap();
            assert_ne!(read, 0);
            request.extend_from_slice(&bytes[..read]);
            if let Some(end) = request.windows(4).position(|chunk| chunk == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&request[..end]);
                let length: usize = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse().unwrap())
                    })
                    .unwrap();
                break end + 4 + length;
            }
        };
        while request.len() < request_length {
            let read = socket.read(&mut bytes).unwrap();
            assert_ne!(read, 0);
            request.extend_from_slice(&bytes[..read]);
        }
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 64\r\nConnection: close\r\n\r\ndata: ").unwrap();
    });
    let failure = failed_loopback_probe(format!("http://{address}/v1?key=probe-secret")).await;
    server.join().unwrap();
    assert_eq!(failure.code, "provider_transport_failed");
    let message = failure.safe_message();
    assert!(message.contains("[responseBody]"));
    assert!(
        message.contains("end of file before message length reached"),
        "{message}"
    );
    assert!(!message.contains("probe-secret"));
}

#[tokio::test]
async fn provider_archive_keeps_raw_stream_wire_request_and_delivered_events() {
    use base64::Engine;
    use std::io::{Read, Write};
    let valid = concat!(
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"检查\"},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"完成\"},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":4}}\n\n",
        "data: [DONE]\n\n"
    ).as_bytes().to_vec();
    for (raw, outcome, retryable) in [
        (valid, "completed", None),
        (b"data: {invalid}\n\n".to_vec(), "failed", Some(false)),
        (b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":null}]}\n\n".to_vec(), "failed", Some(true)),
        (b"data: {\"choices\":".to_vec(), "failed", Some(true)),
        (b"data: {\"error\":{\"code\":\"insufficient_quota\",\"message\":\"Quota exhausted.\"}}\n\n".to_vec(), "failed", Some(false)),
    ] {
        let directory = std::env::temp_dir().join(format!(
            "achbit-provider-archive-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut profile = test_profile("openaiCompatible");
        let address = listener.local_addr().unwrap();
        let with_credentials = outcome == "completed";
        profile.base_url = Some(if with_credentials {
            format!("HtTp://archive-user:archive-pass@{address}/v1/chat/completions?token=archive-query#archive-fragment")
        } else {
            format!("http://{address}/v1")
        });
        profile.api_key = Some("test-provider-key".into());
        let payload = raw.clone();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 4096];
            let (start, length) = loop {
                let count = socket.read(&mut chunk).unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&chunk[..count]);
                if let Some(end) = request.windows(4).position(|p| p == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..end]);
                    if with_credentials {
                        assert!(headers.starts_with("POST /v1/chat/completions?token=archive-query "));
                    }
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
                let count = socket.read(&mut chunk).unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&chunk[..count]);
            }
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", payload.len()).unwrap();
            // Exercise framing across arbitrary byte boundaries, including UTF-8.
            for bytes in payload.chunks(37) {
                socket.write_all(bytes).unwrap();
            }
            request[start..start + length].to_vec()
        });
        let response = local_agent_provider_stream_response(
            crate::provider_transport::ProviderTransport::new()
                .unwrap()
                .client,
            None,
            profile,
            test_codex_context("session:archive"),
            provider_input(json!({
                "messages":[{"role":"user","content":"归档检查"}], "tools":[], "hostedTools":[],
            })),
            "request:archive".into(),
            directory.clone(),
            json!({"sessionId":"session:archive","runId":"run:archive","requestId":"request:archive"}),
            Arc::new(
                crate::model_usage::UsageStore::open(&directory.join("usage.sqlite3")).unwrap(),
            ),
        );
        let delivered = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let wire_request = server.join().unwrap();
        assert_eq!(directory.join("timeline.jsonl.gz").is_file(), outcome == "completed");
        assert_eq!(directory.join("timeline.jsonl").is_file(), outcome == "failed");
        let mut log = String::new();
        achbit_kernel_runtime::execution_archive::timeline_reader(&directory)
            .unwrap()
            .read_to_string(&mut log)
            .unwrap();
        assert!(!log.contains("test-provider-key"));
        for credential in ["archive-user", "archive-pass", "archive-query", "archive-fragment"] {
            assert!(!log.contains(credential));
        }
        let lines: Vec<Value> = log
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        for stage in ["request.started", "response.headers"] {
            let record = lines.iter().find(|line| line["type"] == stage).unwrap();
            assert_eq!(record["data"]["url"], format!("http://{address}/v1/chat/completions"));
        }
        let original: Vec<u8> = lines
            .iter()
            .filter(|line| line["type"] == "response.chunk")
            .flat_map(|line| {
                base64::engine::general_purpose::STANDARD
                    .decode(line["data"]["base64"].as_str().unwrap())
                    .unwrap()
            })
            .collect();
        assert_eq!(original, raw);
        let request_line = lines
            .iter()
            .find(|line| line["type"] == "request.body")
            .unwrap();
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(request_line["data"]["base64"].as_str().unwrap())
                .unwrap(),
            wire_request
        );
        let replay: String = lines
            .iter()
            .filter(|line| line["type"] == "session.event")
            .map(|line| {
                provider_event(
                    "request:archive",
                    None,
                    line["data"]["type"].as_str().unwrap(),
                    line["data"]["data"].clone(),
                )
            })
            .collect();
        assert_eq!(replay.as_bytes(), delivered.as_ref());
        assert_eq!(lines.last().unwrap()["data"]["outcome"], outcome);
        if let Some(retryable) = retryable {
            let failure = &lines.iter().find(|line| line["type"] == "session.event"
                && line["data"]["type"] == "failed").unwrap()["data"]["data"];
            assert!(crate::provider_transport::valid_diagnostics(&failure["diagnostics"]));
            assert_eq!(failure["diagnostics"]["retryable"], retryable, "{failure}");
            if retryable {
                assert_eq!(failure["diagnostics"]["category"], "network");
                assert_eq!(failure["diagnostics"]["causes"][0]["kind"], "UnexpectedEof");
                assert!(matches!(failure["code"].as_str(), Some("provider_stream_incomplete" | "provider_stream_native_terminal_missing")));
            }
        }
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[tokio::test]
async fn stream_idle_wait_restarts_on_a_complete_keepalive_but_not_comments_or_fragments() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::{advance, pause, resume, sleep, timeout};

    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("attempt");
    let log = archive.join("timeline.jsonl");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut profile = test_profile("responses");
    profile.base_url = Some(format!("http://{}/v1", listener.local_addr().unwrap()));
    profile.api_key = Some("fixture".into());
    let response = local_agent_provider_stream_response(
        crate::provider_transport::ProviderTransport::new()
            .unwrap()
            .client,
        Some("attempt:idle".into()),
        profile,
        test_codex_context("session:idle"),
        provider_input(json!({
            "messages":[{"role":"user","content":"test"}], "tools":[], "hostedTools":[],
        })),
        "request:idle".into(),
        archive,
        json!({"sessionId":"session:idle","runId":"run:idle","requestId":"request:idle"}),
        Arc::new(crate::model_usage::UsageStore::open(&temp.path().join("usage.sqlite3")).unwrap()),
    );
    let mut task = tokio::spawn(axum::body::to_bytes(response.into_body(), 1024 * 1024));
    let (mut socket, _) = timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut request = [0; 4096];
    assert!(socket.read(&mut request).await.unwrap() > 0);
    socket
        .write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        )
        .await
        .unwrap();

    // Wait for the transport to consume each write before advancing its clock.
    let mut received = 0;
    for (seconds, wire) in [
        (0, "data: {\"type\":\"response.created\"}\n\n"),
        (240, "event: keepalive\ndata: {\"type\":\"keepalive\"}\n\n"),
        (230, ": keep-alive\n\n"),
        (60, "data: {\"type\":"),
    ] {
        pause();
        advance(Duration::from_secs(seconds)).await;
        resume();
        socket.write_all(wire.as_bytes()).await.unwrap();
        received += wire.len() as u64;
        timeout(Duration::from_secs(5), async {
            loop {
                assert!(
                    !task.is_finished(),
                    "stream timed out before the next event was due"
                );
                let bytes: u64 = std::fs::read_to_string(&log)
                    .unwrap_or_default()
                    .lines()
                    .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                    .filter(|entry| entry["type"] == "response.chunk")
                    .map(|entry| entry["data"]["byteLength"].as_u64().unwrap())
                    .sum();
                if bytes == received {
                    break;
                }
                sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap();
    }
    // 290 s since the complete event, but only milliseconds since the last byte.
    pause();
    assert!(timeout(Duration::from_secs(8), &mut task).await.is_err());
    let delivered = timeout(Duration::from_secs(3), task)
        .await
        .expect("the stream must expire after 300 seconds without a complete event")
        .unwrap()
        .unwrap();
    let lines: Vec<Value> = std::fs::read_to_string(log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let failures: Vec<_> = lines
        .iter()
        .filter(|line| line["type"] == "session.event" && line["data"]["type"] == "failed")
        .collect();
    assert_eq!(failures.len(), 1);
    let failure = &failures[0]["data"]["data"];
    assert_eq!(failure["code"], "provider_stream_read_failed");
    let diagnostics = &failure["diagnostics"];
    assert!(crate::provider_transport::valid_diagnostics(diagnostics));
    assert_eq!(diagnostics["phase"], "responseBody");
    assert_eq!(diagnostics["category"], "network");
    assert_eq!(diagnostics["isTimeout"], true);
    assert_eq!(diagnostics["retryable"], true);
    assert_eq!(lines.last().unwrap()["data"]["outcome"], "failed");
    assert_eq!(
        delivered.as_ref(),
        provider_event(
            "request:idle",
            Some("attempt:idle"),
            "failed",
            failure.clone()
        )
        .as_bytes()
    );
}

#[tokio::test]
async fn provider_usage_failures_preserve_identity_and_archive_delivered_events() {
    use axum::{routing::post, Router};
    use std::sync::atomic::{AtomicUsize, Ordering};

    for stage in ["invalid", "begin", "observe", "finish"] {
        let directory = std::env::temp_dir().join(
            crate::new_runtime_ref("usage-failure")
                .unwrap()
                .replace(':', "-"),
        );
        let path = directory.join("usage.sqlite3");
        let store = Arc::new(crate::model_usage::UsageStore::open(&path).unwrap());
        let trigger = match stage {
            "begin" => Some("BEFORE INSERT ON provider_usage"),
            "observe" => Some("BEFORE UPDATE ON provider_usage WHEN json_extract(NEW.record, '$.inputTokens') IS NOT NULL"),
            "finish" => Some("BEFORE UPDATE ON provider_usage WHEN json_extract(NEW.record, '$.completedAt') IS NOT NULL"),
            _ => None,
        };
        if let Some(trigger) = trigger {
            rusqlite::Connection::open(&path)
                .unwrap()
                .execute_batch(&format!(
                    "CREATE TRIGGER fixture_usage_failure {trigger} BEGIN SELECT RAISE(FAIL, 'fixture usage write denied'); END;"
                ))
                .unwrap();
        }
        let usage = if stage == "invalid" {
            json!({"prompt_tokens":30,"completion_tokens":6,"prompt_cache_hit_tokens":18,"prompt_cache_miss_tokens":10})
        } else {
            json!({"prompt_tokens":30,"completion_tokens":6})
        };
        let chunk = json!({"choices":[{"index":0,"delta":{"content":"done"},"finish_reason":"stop"}],"usage":usage});
        let payload = format!("data: {chunk}\n\ndata: [DONE]\n\n");
        let requests = Arc::new(AtomicUsize::new(0));
        let captured = requests.clone();
        let server = Router::new().route(
            "/chat/completions",
            post(move || {
                let payload = payload.clone();
                captured.fetch_add(1, Ordering::SeqCst);
                async move { ([("content-type", "text/event-stream")], payload) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let mut profile = test_profile("openaiCompatible");
        profile.base_url = Some(format!("http://{address}"));
        profile.api_key = Some("usage-test-key".into());
        let response = local_agent_provider_stream_response(
            crate::provider_transport::ProviderTransport::new()
                .unwrap()
                .client,
            Some("attempt:usage".into()),
            profile,
            test_codex_context("session:usage"),
            provider_input(
                json!({"messages":[{"role":"user","content":"usage check"}],"tools":[],"hostedTools":[]}),
            ),
            "request:usage".into(),
            directory.clone(),
            json!({"sessionId":"session:usage","runId":"run:usage","requestId":"request:usage","providerAttemptId":"attempt:usage"}),
            store.clone(),
        );
        let delivered = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        task.abort();
        let _ = task.await;
        assert_eq!(
            requests.load(Ordering::SeqCst),
            usize::from(stage != "begin"),
            "{stage}"
        );
        let delivered = String::from_utf8(delivered.to_vec()).unwrap();
        let events: Vec<Value> = delivered
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .map(|data| serde_json::from_str(data).unwrap())
            .collect();
        assert!(!events.is_empty(), "{stage}: {delivered}");
        assert!(events
            .iter()
            .all(|event| event["requestId"] == "request:usage"
                && event["providerAttemptId"] == "attempt:usage"));
        assert_eq!(
            events
                .iter()
                .filter(|event| event["type"] == "failed")
                .count(),
            1,
            "{stage}"
        );
        assert!(
            !events.iter().any(|event| event["type"] == "completed"),
            "{stage}"
        );
        let failure = &events.last().unwrap()["data"];
        assert_eq!(events.last().unwrap()["type"], "failed", "{stage}");
        assert_eq!(
            failure["code"],
            if stage == "invalid" {
                "provider_usage_invalid"
            } else {
                "usage_record_failed"
            },
            "{stage}"
        );
        assert_eq!(
            failure["message"],
            if stage == "invalid" {
                "cacheReadInputTokens=18 and cacheMissInputTokens=10 must completely partition inputTokens=30."
            } else {
                "fixture usage write denied"
            },
            "{stage}"
        );
        let archive_path = directory.join("timeline.jsonl");
        assert_eq!(
            failure["diagnostics"]["archivePath"],
            archive_path.to_string_lossy().as_ref(),
            "{stage}"
        );
        let log = std::fs::read_to_string(archive_path).unwrap();
        let lines: Vec<Value> = log
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let replay: String = lines
            .iter()
            .filter(|line| line["type"] == "session.event")
            .map(|line| {
                provider_event(
                    "request:usage",
                    Some("attempt:usage"),
                    line["data"]["type"].as_str().unwrap(),
                    line["data"]["data"].clone(),
                )
            })
            .collect();
        assert_eq!(replay, delivered, "{stage}");
        assert_eq!(lines.last().unwrap()["type"], "archive.closed", "{stage}");
        assert_eq!(
            lines.last().unwrap()["data"]["outcome"],
            "failed",
            "{stage}"
        );
        drop(store);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
