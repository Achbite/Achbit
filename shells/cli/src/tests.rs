use super::*;
use crate::conversation_input::fixtures::{pending_decisions, waiting_projection};

#[test]
fn session_management_rejects_implicit_or_conflicting_targets() {
    let parse = |words: &[&str]| Args::parse(words.iter().map(|s| s.to_string()).collect());
    for bad in [
        &["delete"][..],
        &["delete", "--yes"],
        &["delete", "--last", "--yes"],
        &["delete", "--session", "session:a", "session:b", "--yes"],
        &["delete", "--session", "session:a", "--session", "session:b"],
        &["delete", "session:a", "-C", "."],
        &["delete", "session:x/background", "--yes"],
        &["delete", "1", "--yes"],
        &["rename", "session:a", " "],
        &["move", "session:a", "maybe"],
        &["resume", "--last", "session:x"],
        &["fork", "--last", "--session", "session:x"],
        &["config", "set", "mcp.servers", "secret"],
        &["config", "list", "--yes"],
        &["config", "list", "--session", "session:a"],
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
    assert!(matches!(
        parse(&["delete", "--yes", "Exact title"]).unwrap().command,
        Command::Manage(manage::Change {
            operation: manage::Operation::Delete { yes: true },
            ..
        })
    ));
    assert_eq!(
        parse(&["fork", "--last"]).unwrap().command,
        Command::Fork("--last".into())
    );
    assert_eq!(
        parse(&["resume", "--last"]).unwrap().session_id.as_deref(),
        Some("--last")
    );
    assert_eq!(
        parse(&["sessions", "--json"]).unwrap().command,
        Command::ListJson
    );
    assert_eq!(parse(&["new", "--json"]).unwrap().command, Command::NewJson);
}

#[test]
fn branch_requires_session_and_reply_and_never_rebinds() {
    let parse = |args: &[&str]| Args::parse(args.iter().map(|s| s.to_string()).collect());
    assert_eq!(
        parse(&["branch", "--session", "session:a", "message:1"])
            .unwrap()
            .command,
        Command::Branch {
            message_id: "message:1".into()
        }
    );
    assert!(parse(&["branch", "message:1"]).is_err());
    assert!(parse(&["branch", "--session", "session:a"]).is_err());
    assert!(parse(&[
        "branch",
        "-C",
        "/tmp",
        "--session",
        "session:a",
        "message:1"
    ])
    .is_err());
}

#[test]
fn session_commands_parse_without_rebinding_existing_workspaces() {
    let parse = |args: &[&str]| Args::parse(args.iter().map(|value| value.to_string()).collect());
    assert_eq!(parse(&["sessions"]).unwrap().command, Command::Sessions);
    let new = parse(&["new", "-C", "/project"]).unwrap();
    assert_eq!(new.command, Command::Chat);
    assert!(new.session_id.is_none());
    assert_eq!(
        parse(&["resume", "session:known"])
            .unwrap()
            .session_id
            .as_deref(),
        Some("session:known")
    );
    for args in [
        &["resume", "1"][..],
        &["resume", "session:x", "-C", "/other"],
        &["new", "--session", "session:x"],
        &["sessions", "--session", "session:x"],
    ] {
        assert!(parse(args).is_err());
    }
}

#[tokio::test]
async fn long_focus_upload_preserves_the_task_and_existing_references() {
    use achbit_kernel_client::KernelClientConfig;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = HttpKernelClient::new(
        KernelClientConfig::new(format!("http://{}", listener.local_addr().unwrap()))
            .with_host_shell_token(format!("achost_{}", "01".repeat(32))),
    )
    .unwrap();
    let task = "完整保留中文任务🙂\n".repeat(2000);
    assert!(task.len() > 32 * 1024);
    let existing = json!({
        "referenceId":"reference:existing", "workspaceId":"workspace:existing",
        "logicalPath":"notes.txt", "displayName":"notes.txt", "kind":"file",
        "mediaType":"text/plain", "byteLength":12,
    });
    let uploaded = json!({
        "referenceId":"reference:uploaded", "workspaceId":"workspace:uploaded",
        "logicalPath":"user-input.txt", "displayName":"完整任务", "kind":"file",
        "mediaType":"text/plain", "byteLength":task.len(), "source":"pastedText",
    });
    let mut command = achbit_kernel_client::focus_command(
        "session:focus",
        "command:focus",
        &task,
        None,
        &[],
        &[],
    );
    command["filesystemReferences"] = json!([existing.clone()]);
    let server = async {
        for operation in ["input-resources/command:focus", "commands"] {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0_u8; 4096];
            let (start, length) = loop {
                let count = socket.read(&mut buffer).await.unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&buffer[..count]);
                if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..end]);
                    assert!(headers.starts_with(&format!(
                        "POST /api/conversation/sessions/session:focus/{operation} HTTP/1.1"
                    )));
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
            let body = &request[start..start + length];
            let response = if operation != "commands" {
                assert_eq!(body, task.as_bytes(), "upload keeps the complete original task");
                json!({"ok":true, "data":{"text":"", "reference":uploaded}})
            } else {
                let submitted: Value = serde_json::from_slice(body).unwrap();
                assert_eq!(submitted["type"], "context.focus");
                assert_eq!(submitted["commandId"], "command:focus");
                assert_eq!(submitted["sessionId"], "session:focus");
                assert_eq!(submitted["filesystemReferences"], json!([existing, uploaded]));
                let accepted = submitted["task"].as_str().is_some_and(|task| !task.trim().is_empty());
                json!({"ok":true, "data":{
                    "schemaVersion":"achbit.command-reply.v3", "commandId":"command:focus",
                    "sessionId":"session:focus", "revision":1,
                    "status":if accepted { "accepted" } else { "rejected" },
                    "error":if accepted { Value::Null } else {
                        json!({"code":"conversation_command_invalid", "message":"Focus task must not be empty."})
                    },
                }})
            }.to_string();
            socket.write_all(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                response.len(),
            ).as_bytes()).await.unwrap();
        }
    };
    let (_, reply) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            server,
            client.submit_conversation_command("session:focus", &command)
        )
    })
    .await
    .expect("owned upload and command exchange finishes");
    let reply = reply.unwrap();
    assert_eq!(reply.status, "accepted");
    assert!(reply.error.is_none());
}

#[test]
fn pending_plain_input_queues_while_explicit_reply_keeps_decision_semantics() {
    for (field, decision, command_type, response_field, expected) in pending_decisions() {
        let projection = waiting_projection(field, decision);
        let ordinary =
            contextual_input_command(&projection, "1", Some("profile:next"), &[], None).unwrap();
        assert_eq!(ordinary["type"], "message.submit");
        assert_eq!(ordinary["runId"], "run:test");
        assert_eq!(ordinary["text"], "1");
        assert!(ordinary.get("profileId").is_none());
        let reply = contextual_input_command(&projection, "/reply 1", None, &[], None).unwrap();
        assert_eq!(reply["type"], command_type);
        assert_eq!(reply[response_field], expected);
        if field == "pendingPlan" {
            let revision =
                contextual_input_command(&projection, "/reply clarify scope", None, &[], None)
                    .unwrap();
            assert_eq!(
                revision["response"],
                json!({"kind":"requestRevision","text":"clarify scope"})
            );
        }
    }
}

#[test]
fn unavailable_plugin_selection_preserves_the_catalog_error() {
    let catalog: PluginCatalogProjection = serde_json::from_value(json!({"revision":"catalog:test", "plugins":[{
        "source":"mounted","category":"functional","contributionKind":"mcp","discovery":"default",
        "uri":"plugin://broken@mcp", "displayName":"Broken", "shortDescription":"Broken entry", "activationMediaTypes":[],
        "enabled":false,"available":false,"error":{"code":"plugin_manifest_invalid","message":"manifest parse failed"}
    }]})).unwrap();
    let error = plugin_binding_from_catalog(catalog, &["plugin://broken@mcp".into()])
        .err()
        .unwrap();
    assert!(error.contains("plugin_manifest_invalid"));
    assert!(error.contains("manifest parse failed"));
}

#[test]
fn explicit_host_commands_parse_without_starting_a_conversation() {
    assert_eq!(
        Args::parse(vec!["start-host".into()]).unwrap().command,
        Command::StartHost
    );
    assert_eq!(
        Args::parse(vec!["stop-host".into()]).unwrap().command,
        Command::StopHost
    );
}

#[test]
fn ask_parser_keeps_explicit_workspace_and_message() {
    let args = Args::parse(vec![
        "ask".into(),
        "-C".into(),
        "/tmp/project".into(),
        "解释".into(),
        "代码".into(),
    ])
    .expect("ask parses");
    assert_eq!(args.workspace, Some(PathBuf::from("/tmp/project")));
    assert_eq!(args.command, Command::Ask("解释 代码".to_string()));
}

#[test]
fn ask_parser_keeps_repeatable_filesystem_references() {
    let args = Args::parse(vec![
        "ask".into(),
        "--file".into(),
        "/tmp/report.pdf".into(),
        "--file".into(),
        "/tmp/notes.txt".into(),
        "--directory".into(),
        "/tmp/project".into(),
        "检查引用".into(),
    ])
    .expect("ask references parse");
    assert_eq!(args.files, ["/tmp/report.pdf", "/tmp/notes.txt"]);
    assert_eq!(args.directories, ["/tmp/project"]);
    assert_eq!(args.command, Command::Ask("检查引用".to_string()));
}

#[test]
fn minimal_startup_is_explicit_and_never_rebinds_an_existing_session() {
    assert!(Args::parse(vec!["--minimal".into(), "ask".into(), "explain".into()]).is_ok());
    assert!(Args::parse(vec![
        "--minimal".into(),
        "--session".into(),
        "session:test".into()
    ])
    .is_err());
    assert!(Args::parse(vec![
        "--minimal".into(),
        "read".into(),
        "--session".into(),
        "session:test".into()
    ])
    .is_err());
}

#[test]
fn no_workspace_is_implicit() {
    let args = Args::parse(vec!["ask".into(), "解释".into()]).expect("ask parses");
    assert_eq!(args.workspace, None);
}

#[test]
fn existing_session_rejects_workspace_rebinding() {
    assert!(Args::parse(vec![
        "ask".into(),
        "--session".into(),
        "s".into(),
        "-C".into(),
        "/tmp/project".into(),
        "继续".into(),
    ])
    .is_err());
}

#[test]
fn direct_tool_commands_are_not_exposed() {
    assert!(Args::parse(vec!["tools".into(), "run".into(), "fs.write".into()]).is_err());
}

#[test]
fn open_resource_parser_keeps_workspace_identity_and_logical_path() {
    let args = Args::parse(vec![
        "open-resource".into(),
        "--session".into(),
        "session:test".into(),
        "workspace:test".into(),
        "docs/设计 说明.md".into(),
    ])
    .expect("open-resource parses");
    assert_eq!(args.session_id.as_deref(), Some("session:test"));
    assert_eq!(
        args.command,
        Command::OpenResource {
            workspace_id: "workspace:test".to_string(),
            logical_path: "docs/设计 说明.md".to_string(),
            start_byte: None,
        }
    );
}

#[test]
fn failed_indeterminate_and_cancelled_are_distinct_nonzero_cli_outcomes() {
    assert_eq!(outcome_for_status("failed"), Some(Outcome::Failed));
    assert_eq!(outcome_for_status("releaseFailed"), Some(Outcome::Failed));
    assert_eq!(
        outcome_for_status("indeterminate"),
        Some(Outcome::Indeterminate)
    );
    assert_eq!(outcome_for_status("cancelled"), Some(Outcome::Cancelled));
    assert_ne!(EXIT_RUN_FAILED, 0);
    assert_ne!(EXIT_RUN_INDETERMINATE, 0);
    assert_ne!(EXIT_RUN_CANCELLED, 0);
    assert_ne!(EXIT_RUN_FAILED, EXIT_RUN_INDETERMINATE);
    assert_ne!(EXIT_RUN_FAILED, EXIT_RUN_CANCELLED);
    assert_ne!(EXIT_RUN_INDETERMINATE, EXIT_RUN_CANCELLED);
}

#[test]
fn run_timeout_rejects_invalid_values_only_for_waiting_commands() {
    use session::run_timeout;
    let ask = Command::Ask("hello".into());
    assert_eq!(run_timeout(&ask, Err(env::VarError::NotPresent)), Ok(None));
    for millis in [0, 15000, u64::MAX] {
        assert_eq!(
            run_timeout(&ask, Ok(millis.to_string())),
            Ok(Some(Duration::from_millis(millis)))
        );
    }
    for cmd in [
        ask,
        Command::CancelPlan,
        Command::Ask("/reply yes".into()),
        Command::Ask(" /simloop".into()),
    ] {
        for bad in ["", " 5", "-1", "1.5", "1s", "18446744073709551616"] {
            assert!(run_timeout(&cmd, Ok(bad.into()))
                .unwrap_err()
                .contains("ACHBIT_CLI_RUN_TIMEOUT_MS"));
        }
    }
    for cmd in [
        Command::Sessions,
        Command::Ask("/FULLLOOP".into()),
        Command::Ask("/permissions {}".into()),
        Command::Ask("/revoke id".into()),
    ] {
        assert_eq!(run_timeout(&cmd, Ok("bad".into())), Ok(None));
    }
}
