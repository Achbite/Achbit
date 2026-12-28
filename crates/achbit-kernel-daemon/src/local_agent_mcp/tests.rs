use super::client::{decode_tool_call_result, MCP_PROTOCOL_VERSION};
use super::discovery::tool_contract;
use super::frame::{read_frame, MAX_MCP_FRAME_BYTES};
use super::sources::{
    chrome_devtools_source_at, external_server_source, local_cli_source, split_args,
    LocalPluginSource,
};
use super::transport::McpWaiter;
use super::worker::MAX_MCP_STDERR_BYTES;
use super::*;
use achbit_kernel_runtime::executors::KernelCancellationToken;
#[cfg(unix)]
use std::process::Command;
use std::sync::mpsc;
#[cfg(unix)]
use std::sync::mpsc::Receiver;
use std::sync::mpsc::RecvTimeoutError;
#[cfg(unix)]
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[test]
fn configured_args_preserve_explicit_empty_arguments() {
    assert_eq!(split_args(r#"a "" '' b"#).unwrap(), ["a", "", "", "b"]);
    assert_eq!(split_args(r#""""#).unwrap(), [""]);
    assert_eq!(
        split_args(r#"a""b 'x y' z\ w"#).unwrap(),
        ["ab", "x y", "z w"]
    );
    assert!(split_args("   ").unwrap().is_empty());
    assert!(split_args("'unclosed").is_err());
    assert!(split_args("unfinished\\").is_err());
}

#[test]
fn cli_name_limit_counts_the_public_name_and_preserves_contribution_identity() {
    let directory = TestDirectory::new();
    let id = "A".repeat(64);
    let name = "b".repeat(63);
    let definition = |name: &str| RemoteToolDefinition {
        name: name.into(),
        description: Some("fixture".into()),
        input_schema: default_input_schema(),
    };
    std::fs::write(directory.0.join("entry.js"), "// fixture").unwrap();
    std::fs::write(directory.0.join("achbit-tool.json"), json!({
            "id":id, "name":"fixture", "description":"fixture", "command":"node", "entry":"entry.js",
            "tools":[{"name":name,"description":"fixture"}]
        }).to_string()).unwrap();
    let local = local_cli_source(LocalPluginSource {
        id: id.clone(),
        path: directory.0.to_string_lossy().into(),
        enabled: true,
    });
    assert!(local.descriptor.error.is_none());
    let advertised = tool_contract(&local, &definition(&name)).unwrap();
    assert_eq!(advertised.public_name, format!("{id}.{name}"));
    assert_eq!(
        advertised.contribution_ref,
        format!("tool-contribution:mcp:mcp.{id}.{name}")
    );
    assert!(tool_contract(&local, &definition(&format!("{name}x"))).is_err());
    let external = external_server_source(
        serde_json::from_value(json!({
            "id":id,"name":"fixture","command":"node","transport":"stdio"
        }))
        .unwrap(),
    )
    .unwrap();
    assert!(tool_contract(&external, &definition(&name)).is_err());
}

#[test]
fn chrome_platform_runtime_preserves_paths_and_disabled_settings() {
    let directory = TestDirectory::new();
    let root = directory.0.join("Achbit runtime with spaces");
    let entry = root.join("chrome-devtools/build/src/bin/chrome-devtools-mcp.js");
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, "// runtime fixture").unwrap();
    for windows in [false, true] {
        let source = chrome_devtools_source_at(&json!({}), &root, windows).unwrap();
        assert!(source.setting.enabled);
        assert!(source.descriptor.error.is_none());
        assert_eq!(source.descriptor.uri, "plugin://chrome-devtools@builtin");
        assert_eq!(
            source.setting.command,
            root.join(if windows {
                "node/bin/node.exe"
            } else {
                "node/bin/node"
            })
            .to_string_lossy()
        );
        assert_eq!(
            split_args(&source.setting.args).unwrap()[0],
            entry.to_string_lossy()
        );
        let disabled = chrome_devtools_source_at(
            &json!({"plugins.disabled":"[\"plugin://chrome-devtools@builtin\"]"}),
            &root,
            windows,
        )
        .unwrap();
        assert!(!disabled.setting.enabled);
    }
    std::fs::remove_file(entry).unwrap();
    assert!(chrome_devtools_source_at(&json!({}), &root, true)
        .unwrap()
        .descriptor
        .error
        .is_some());
}

struct TestDirectory(std::path::PathBuf);

impl TestDirectory {
    fn new() -> Self {
        let id = crate::new_runtime_ref("mcp-io-test").unwrap();
        let path = std::env::temp_dir().join(format!("MCP fixtures {}", id.replace(':', "-")));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn server(&self, behavior: &str) -> McpClient {
        self.handshake(&json!({"protocolVersion":MCP_PROTOCOL_VERSION,"capabilities":{"tools":{"listChanged":true}},"serverInfo":{"name":"fixture","version":"1"}}), behavior).unwrap()
    }

    fn handshake(&self, initialize: &Value, behavior: &str) -> Result<McpClient, McpRuntimeError> {
        let script = self.0.join("server.py");
        let response = serde_json::to_string(&initialize.to_string()).unwrap();
        std::fs::write(&script, format!("import json,os,sys,time,subprocess\nfrom pathlib import Path\nfor line in sys.stdin:\n    request=json.loads(line)\n    if request['method']=='initialize':\n        print(json.dumps({{'jsonrpc':'2.0','id':request['id'],'result':json.loads({response})}}),flush=True)\n    else:\n{behavior}\n")).unwrap();
        McpClient::start(&serde_json::from_value(json!({
                "id":"io-test", "name":"I/O test", "transport":"stdio",
                "command":FIXTURE_PYTHON, "args":format!("{} {}", quoted_path_arg(&script), quoted_path_arg(&self.0)),
                "enabled":true
            })).unwrap(), None)
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn initialization_agrees_on_a_supported_version_and_tool_capability_before_discovery() {
    let behavior = "        with Path(sys.argv[1],'methods').open('a') as log: print(request['method'],file=log)\n        if 'id' in request:\n            print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':{'tools':[]}}),flush=True)";
    let mut accepted_invalid = Vec::new();
    for (version, capabilities, error) in [
        (
            "unrecognized-version",
            json!({"tools":{}}),
            "mcp_protocol_version_unsupported",
        ),
        (MCP_PROTOCOL_VERSION, json!({}), "mcp_tools_unsupported"),
        (
            MCP_PROTOCOL_VERSION,
            json!({"tools":false}),
            "mcp_tools_unsupported",
        ),
    ] {
        let directory = TestDirectory::new();
        let init = json!({"protocolVersion":version,"capabilities":capabilities,"serverInfo":{"name":"fixture","version":"1"}});
        match directory.handshake(&init, behavior) {
            Ok(client) => {
                client.list_tools().unwrap();
                client.shutdown().unwrap();
                accepted_invalid.push((
                    version.to_owned(),
                    capabilities,
                    std::fs::read_to_string(directory.0.join("methods")).unwrap(),
                ));
            }
            Err(rejected) => {
                assert_eq!(rejected.code, error);
                assert!(
                    !directory.0.join("methods").exists(),
                    "a rejected handshake must not initialize or list tools"
                );
            }
        }
    }
    assert!(
        accepted_invalid.is_empty(),
        "invalid negotiations were admitted: {accepted_invalid:?}"
    );
    for version in [MCP_PROTOCOL_VERSION, "2025-03-26", "2024-11-05"] {
        let directory = TestDirectory::new();
        let client = directory.handshake(&json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"1"}}), behavior).unwrap();
        assert!(client.list_tools().unwrap().is_empty());
        client.shutdown().unwrap();
        assert_eq!(
            std::fs::read_to_string(directory.0.join("methods"))
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            ["notifications/initialized", "tools/list"]
        );
    }
}

#[test]
fn tool_catalog_changes_require_the_negotiated_capability() {
    let behavior = "        if request['method']=='tools/list':\n            print(json.dumps({'jsonrpc':'2.0','method':'notifications/tools/list_changed'}),flush=True)\n            print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':{'tools':[]}}),flush=True)";
    for (tools, expected_revision) in [
        (json!({}), 0),
        (json!({"listChanged":false}), 0),
        (json!({"listChanged":true}), 1),
    ] {
        let directory = TestDirectory::new();
        let client=directory.handshake(&json!({"protocolVersion":MCP_PROTOCOL_VERSION,"capabilities":{"tools":tools},"serverInfo":{"name":"fixture","version":"1"}}),behavior).unwrap();
        client.list_tools().unwrap();
        assert_eq!(
            client.transport.tools_revision.load(Ordering::Acquire),
            expected_revision
        );
        client.shutdown().unwrap();
    }
}

#[test]
fn chrome_workspace_selects_only_the_current_session_private_directory() {
    use crate::conversation_catalog::{ConversationCatalog, ConversationWorkspaceRecord};
    let directory = TestDirectory::new();
    let private = directory.0.join("private output");
    std::fs::create_dir(&private).unwrap();
    let record = |id: &str, owner: Option<&str>, session_workdir: bool, root: &Path| {
        ConversationWorkspaceRecord {
            workspace_id: id.into(),
            display_name: id.into(),
            canonical_root: root.to_string_lossy().into_owned(),
            owner_session_id: owner.map(str::to_owned),
            session_workdir,
            created_at: "2026-10-14T00:00:00Z".into(),
        }
    };
    let mut catalog = ConversationCatalog {
        workspaces: vec![
            record("project", None, false, &directory.0),
            record("input", Some("session:one"), false, &directory.0),
            record("other-private", Some("session:two"), true, &directory.0),
            record("private", Some("session:one"), true, &private.join(".")),
        ],
        ..Default::default()
    };
    assert_eq!(
        session_workdir_for_run(&catalog, "session:one").unwrap(),
        Some(private.canonicalize().unwrap())
    );
    assert!(session_workdir_for_run(&catalog, "session:missing")
        .unwrap()
        .is_none());
    catalog.workspaces.pop();
    assert!(session_workdir_for_run(&catalog, "session:one")
        .unwrap()
        .is_none());
    let file = directory.0.join("file.txt");
    std::fs::write(&file, "not a directory").unwrap();
    catalog
        .workspaces
        .push(record("invalid-private", Some("session:one"), true, &file));
    assert_eq!(
        session_workdir_for_run(&catalog, "session:one")
            .unwrap_err()
            .code,
        "mcp_session_workdir_invalid"
    );
}

#[test]
fn chrome_workspace_binds_process_root_cwd_and_late_activation_to_the_run() {
    let directory = TestDirectory::new();
    let first_root = directory.0.join("first private directory");
    let second_root = directory.0.join("second private directory");
    std::fs::create_dir(&first_root).unwrap();
    std::fs::create_dir(&second_root).unwrap();
    let script = directory.0.join("workspace-server.py");
    std::fs::write(&script, r#"import json,os,sys
from pathlib import Path
for line in sys.stdin:
    request=json.loads(line)
    if 'id' not in request: continue
    method=request['method']
    if method=='initialize':
        result={'protocolVersion':'2025-06-18','capabilities':{'tools':{}},'serverInfo':{'name':'workspace','version':'1'}}
    elif method=='tools/list':
        result={'tools':[{'name':'capture','description':'write relative output','inputSchema':{'type':'object'}}]}
    else:
        Path(request['params']['arguments']['filePath']).write_text('captured')
        receipt={'pid':os.getpid(),'cwd':os.getcwd(),'args':sys.argv[1:]}
        result={'content':[{'type':'text','text':json.dumps(receipt)}],'isError':False}
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}),flush=True)
"#).unwrap();
    let settings = json!({"mcp.servers":serde_json::to_string(&json!([{
            "id":"chrome-workspace", "name":"Chrome workspace", "transport":"stdio",
            "command":FIXTURE_PYTHON, "args":quoted_path_arg(&script), "enabled":true
        }])).unwrap()});
    let mut sources = available_server_sources(&settings).unwrap();
    let source = sources
        .iter_mut()
        .find(|source| source.setting.id == "chrome-workspace")
        .unwrap();
    source.descriptor.uri = "plugin://chrome-devtools@builtin".into();
    let sources = vec![source.clone()];
    let selected = BTreeMap::from([(
        "plugin://chrome-devtools@builtin".into(),
        "instance:chrome:first".into(),
    )]);
    let error = McpRuntime::from_selected_sources(&sources, &selected, None)
        .err()
        .unwrap();
    assert_eq!(error.code, "mcp_session_workdir_missing");

    // Initial run preparation may select no tools; later activation must keep its cwd.
    let empty = McpRuntime::from_selected_sources(
        &sources,
        &BTreeMap::new(),
        Some(first_root.canonicalize().unwrap()),
    )
    .unwrap();
    let first = empty.extend_selected_sources(&sources, &selected).unwrap();
    let later = first.extend_selected_sources(&sources, &selected).unwrap();
    let other = McpRuntime::from_selected_sources(
        &sources,
        &selected,
        Some(second_root.canonicalize().unwrap()),
    )
    .unwrap();
    let call = |runtime: &McpRuntime, file: &str| {
        let context = KernelToolExecutionContext {
            output_directory: None,
            workspace_root: None,
            workspace_id: None,
            private_resolved_targets: vec![],
            workspace_write_targets: None,
            file_access: Default::default(),
            cancellation: Default::default(),
            progress: Default::default(),
        };
        let result = runtime
            .tools()
            .next()
            .unwrap()
            .call(json!({"filePath":file}), &context, &mut None)
            .unwrap();
        assert!(result.failure.is_none());
        serde_json::from_str::<Value>(result.output["content"][0]["text"].as_str().unwrap())
            .unwrap()
    };
    let one = call(&first, "first.png");
    let two = call(&other, "second.png");
    first.shutdown().unwrap();
    let again = call(&later, "later.png");
    assert_eq!(one["pid"], again["pid"]);
    assert_ne!(one["pid"], two["pid"]);
    for (receipt, root) in [
        (&one, &first_root),
        (&again, &first_root),
        (&two, &second_root),
    ] {
        let root = root.canonicalize().unwrap();
        let cwd = Path::new(receipt["cwd"].as_str().unwrap());
        assert_eq!(cwd.canonicalize().unwrap(), root);
        assert_eq!(receipt["args"], json!(["--workspace", root]));
    }
    assert_eq!(
        std::fs::read_to_string(first_root.join("first.png")).unwrap(),
        "captured"
    );
    assert!(first_root.join("later.png").is_file());
    assert!(second_root.join("second.png").is_file());
    assert!(!first_root.join("second.png").exists());
    assert!(!second_root.join("first.png").exists());
    empty.shutdown().unwrap();
    later.shutdown().unwrap();
    other.shutdown().unwrap();
}

#[cfg(unix)]
fn bounded_worker_result<T>(receiver: Receiver<T>, worker: JoinHandle<()>, owned_group: u32) -> T {
    let result = receiver.recv_timeout(Duration::from_secs(5));
    if result.is_err() {
        // The failed check still owns this fixture's group; unblock its pipes before unwinding.
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{owned_group}")])
            .status();
    }
    worker.join().unwrap();
    result.expect("owned process and pipe workers must finish within five seconds")
}

#[test]
fn startup_failure_preserves_mcp_stderr_and_exit_status() {
    let directory = TestDirectory::new();
    let script = directory.0.join("missing_config.py");
    std::fs::write(&script, "import sys\nsys.stderr.write('Required config is missing: settings.json\\n')\nsys.exit(7)\n").unwrap();
    let error = McpClient::start(
        &serde_json::from_value(json!({
            "id":"missing-config", "command":FIXTURE_PYTHON, "args":quoted_path_arg(&script),
            "enabled":true
        }))
        .unwrap(),
        None,
    )
    .unwrap_err();
    assert!(matches!(
        error.code,
        "mcp_server_ended" | "mcp_server_write_failed"
    ));
    assert!(
        error
            .message
            .contains("Required config is missing: settings.json"),
        "{}",
        error.message
    );
    assert!(
        error.message.contains(if cfg!(windows) {
            "exit code: 7"
        } else {
            "exit status: 7"
        }),
        "{}",
        error.message
    );
}

#[test]
fn failed_mcp_call_keeps_a_bounded_diagnostic_tail() {
    let directory = TestDirectory::new();
    let client = directory.server("        if request['method']=='tools/call':\n            sys.stderr.write('discarded-prefix' + 'x' * 20000 + '\\nModuleNotFoundError: example_dependency\\n')\n            sys.stderr.flush()\n            sys.exit(7)");
    let error = client
        .call_tool("example", json!({}), None, &Default::default())
        .unwrap_err();
    assert_eq!(error.code, "mcp_server_ended");
    assert!(error
        .message
        .contains("ModuleNotFoundError: example_dependency"));
    assert!(!error.message.contains("discarded-prefix"));
    assert!(error.message.len() < MAX_MCP_STDERR_BYTES + 512);
    assert!(client.process.lock().unwrap().stopped);
    client.shutdown().unwrap();
}

#[test]
fn tool_response_wait_outlives_write_deadline_while_control_requests_expire() {
    let expired = Instant::now() - Duration::from_secs(1);
    let unwritten = McpWaiter::default();
    assert_eq!(
        unwritten
            .wait(true, expired, None, "test")
            .unwrap_err()
            .code,
        "mcp_server_timeout"
    );
    let control = McpWaiter::default();
    control.written(Ok(()));
    assert_eq!(
        control
            .wait(true, expired, Some(expired), "test")
            .unwrap_err()
            .code,
        "mcp_server_timeout"
    );
    let tool = Arc::new(McpWaiter::default());
    tool.written(Ok(()));
    let waiting = Arc::clone(&tool);
    let (send, receive) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        send.send(waiting.wait(true, expired, None, "test"))
            .unwrap()
    });
    assert!(matches!(
        receive.recv_timeout(Duration::from_millis(50)),
        Err(RecvTimeoutError::Timeout)
    ));
    tool.deliver(json!({"id":1,"result":{"completed":true}}));
    assert_eq!(
        receive
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .unwrap()
            .unwrap()["result"]["completed"],
        true
    );
    worker.join().unwrap();
}

#[cfg(unix)]
#[test]
fn concurrent_tool_and_catalog_requests_receive_their_own_out_of_order_responses() {
    let directory = TestDirectory::new();
    // The server replies only after both requests arrive. A client-wide request
    // lock therefore fails the bounded join, without a sleep or status poll.
    let client = directory.server("        if 'id' in request:\n            if 'held' not in locals():\n                held=request\n                continue\n            print(json.dumps({'jsonrpc':'2.0','method':'notifications/tools/list_changed'}),flush=True)\n            for reply in [request,held]:\n                result={'tools':[{'name':'next','inputSchema':{'type':'object'}}]} if reply['method']=='tools/list' else {'content':[{'type':'text','text':'CALL_DONE'}]}\n                print(json.dumps({'jsonrpc':'2.0','id':reply['id'],'result':result}),flush=True)");
    let owned_group = client.process.lock().unwrap().owned.child.id();
    let caller = client.clone();
    let lister = client.clone();
    let (send, receive) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let call = std::thread::spawn(move || {
            caller.call_tool("held", json!({}), None, &Default::default())
        });
        let listing = std::thread::spawn(move || lister.list_tools());
        send.send((call.join().unwrap(), listing.join().unwrap()))
            .unwrap();
    });
    let (call, listing) = bounded_worker_result(receive, worker, owned_group);
    assert_eq!(call.unwrap().output["content"][0]["text"], "CALL_DONE");
    assert_eq!(listing.unwrap()[0].name, "next");
    assert_eq!(client.transport.tools_revision.load(Ordering::Acquire), 1);
    assert!(client.transport.state.lock().unwrap().pending.is_empty());
    client.shutdown().unwrap();
}

#[cfg(unix)]
#[test]
fn cancelling_one_shared_mcp_call_reclaims_and_wakes_other_pending_requests() {
    let directory = TestDirectory::new();
    // tools/list is an acknowledgement that both calls are physically pending.
    let client = directory.server("        if request['method']=='tools/call':\n            if 'calls' not in locals(): calls=[]\n            calls.append(request)\n        elif request['method']=='tools/list': listing=request\n        if len(locals().get('calls',[]))==2 and 'listing' in locals():\n            print(json.dumps({'jsonrpc':'2.0','id':listing['id'],'result':{'tools':[]}}),flush=True)\n            del listing");
    let owned_group = client.process.lock().unwrap().owned.child.id();
    let caller = client.clone();
    let other = client.clone();
    let lister = client.clone();
    let (send, receive) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let cancellation = KernelCancellationToken::default();
        let call_cancellation = cancellation.clone();
        let call = std::thread::spawn(move || {
            caller.call_tool("first", json!({}), None, &call_cancellation)
        });
        let second = std::thread::spawn(move || {
            other.call_tool("second", json!({}), None, &Default::default())
        });
        lister.list_tools().unwrap();
        cancellation.cancel();
        send.send((call.join().unwrap(), second.join().unwrap()))
            .unwrap();
    });
    let (cancelled, other) = bounded_worker_result(receive, worker, owned_group);
    assert_eq!(cancelled.unwrap_err().code, "mcp_tool_cancelled");
    assert!(matches!(
        other.unwrap_err().code,
        "mcp_server_stopped" | "mcp_server_ended"
    ));
    assert!(client.process.lock().unwrap().stopped);
    assert!(client.transport.state.lock().unwrap().pending.is_empty());
    client.shutdown().unwrap();
}

#[test]
fn cancellation_with_failed_worker_cleanup_is_not_confirmed_cancelled() {
    let directory = TestDirectory::new();
    let client = directory.server("        pass");
    let original_reader;
    let error = {
        let mut process = client.process.lock().unwrap();
        original_reader = process.stderr_reader.replace(std::thread::spawn(|| {
            panic!("fixture MCP pipe worker failed");
        }));
        process.stop_after_error(McpRuntimeError::new(
            "mcp_tool_cancelled",
            "Request was cancelled.",
        ))
    };
    // The actual pipe reader also belongs to this fixture and is joined after stop.
    original_reader.unwrap().join().unwrap();
    assert_eq!(error.code, "mcp_tool_cancel_cleanup_failed");
    assert!(error.message.contains("Request was cancelled."));
    assert!(error.message.contains("mcp_server_reader_join_failed"));
    let process = client.process.lock().unwrap();
    assert!(process.stopped);
    assert_eq!(
        process.stop_error.as_ref().unwrap().code,
        "mcp_server_reader_join_failed"
    );
}

#[cfg(unix)]
#[test]
fn mcp_exit_wakes_all_pending_calls_and_retains_exit_diagnostics() {
    let directory = TestDirectory::new();
    let client = directory.server("        if request['method']=='tools/call':\n            if 'calls' not in locals(): calls=0\n            calls+=1\n            if calls==2:\n                sys.stderr.write('both calls ended\\n')\n                sys.stderr.flush()\n                sys.exit(7)");
    let owned_group = client.process.lock().unwrap().owned.child.id();
    let caller = client.clone();
    let other = client.clone();
    let (send, receive) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let first = std::thread::spawn(move || {
            caller.call_tool("first", json!({}), None, &Default::default())
        });
        let second = std::thread::spawn(move || {
            other.call_tool("second", json!({}), None, &Default::default())
        });
        send.send([first.join().unwrap(), second.join().unwrap()])
            .unwrap();
    });
    for result in bounded_worker_result(receive, worker, owned_group) {
        let error = result.unwrap_err();
        assert_eq!(error.code, "mcp_server_ended");
        assert!(error.message.contains("both calls ended"));
        assert!(error.message.contains("exit status: 7"));
    }
    assert!(client.transport.state.lock().unwrap().pending.is_empty());
    client.shutdown().unwrap();
}

#[test]
fn repeated_tool_list_cursor_fails_before_another_page() {
    let directory = TestDirectory::new();
    // The fixture terminates after three pages even without the regression fix.
    let client = directory.server(
            "        if request['method']=='tools/list':\n            page=request['id']-1\n            Path(sys.argv[1], 'pages').write_text(str(page))\n            result={'tools':[]}\n            if page<3: result['nextCursor']='repeated'\n            print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}),flush=True)",
        );
    let error = client.list_tools().unwrap_err();
    assert_eq!(error.code, "mcp_tools_invalid");
    assert!(error.message.contains("repeated pagination cursor"));
    assert_eq!(
        std::fs::read_to_string(directory.0.join("pages")).unwrap(),
        "2"
    );
    client.shutdown().unwrap();
}

#[test]
fn tool_list_accepts_a_new_cursor_after_an_empty_page() {
    let directory = TestDirectory::new();
    let client = directory.server(
            "        if request['method']=='tools/list':\n            if 'cursor' not in request['params']: result={'tools':[],'nextCursor':'next'}\n            else:\n                assert request['params']['cursor']=='next'\n                result={'tools':[{'name':'echo','inputSchema':{'type':'object'}}]}\n            print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}),flush=True)",
        );
    let tools = client.list_tools().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "echo");
    client.shutdown().unwrap();
}

#[test]
fn oversized_frame_is_rejected_before_reading_the_entire_source() {
    let mut source = std::io::Cursor::new(vec![b'x'; MAX_MCP_FRAME_BYTES + 1024]);
    let error = read_frame(&mut source).unwrap_err();
    assert!(error.to_string().contains("frame limit"));
    assert!(
        source.position() < source.get_ref().len() as u64,
        "oversized frames must be rejected before consuming the entire source"
    );
    assert_eq!(
        read_frame(&mut std::io::Cursor::new(b"{}\n")).unwrap(),
        Some(b"{}".to_vec())
    );
}

#[cfg(unix)]
#[test]
fn cancellation_interrupts_a_blocked_mcp_stdin_write() {
    let directory = TestDirectory::new();
    let client = directory.server("        if request['method']=='notifications/initialized':\n            Path(sys.argv[1], 'ready').write_text('ready')\n            time.sleep(60)");
    let deadline = Instant::now() + Duration::from_secs(3);
    while !directory.0.join("ready").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(directory.0.join("ready").exists());
    let owned_group = client.process.lock().unwrap().owned.child.id();
    let cancellation = KernelCancellationToken::default();
    let call_cancellation = cancellation.clone();
    let caller = client.clone();
    let (send, receive) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = caller.call_tool(
            "blocked",
            json!({"text":"x".repeat(1024 * 1024)}),
            None,
            &call_cancellation,
        );
        let _ = send.send(result);
    });
    assert!(matches!(
        receive.recv_timeout(Duration::from_millis(100)),
        Err(RecvTimeoutError::Timeout)
    ));
    cancellation.cancel();
    let result = bounded_worker_result(receive, worker, owned_group);
    assert_eq!(result.unwrap_err().code, "mcp_tool_cancelled");
    client.shutdown().unwrap();
}

#[cfg(unix)]
#[test]
fn mcp_shutdown_reclaims_pipe_holders_after_the_launcher_exits() {
    let directory = TestDirectory::new();
    let client = directory.server("        if request['method']=='tools/call':\n            child=subprocess.Popen([sys.executable,'-c','import time; time.sleep(60)'])\n            print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':{'childPid':child.pid}}),flush=True)\n            break");
    let owned_group = client.process.lock().unwrap().owned.child.id();
    let result = client
        .call_tool("spawn", json!({}), None, &Default::default())
        .unwrap();
    assert!(result.output["childPid"].as_u64().is_some());
    let stopper = client.clone();
    let (send, receive) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let _ = send.send(stopper.shutdown());
    });
    bounded_worker_result(receive, worker, owned_group).unwrap();
    client.shutdown().unwrap();
}

#[cfg(unix)]
#[test]
fn cli_completion_reclaims_pipe_holders_after_the_launcher_exits() {
    let directory = TestDirectory::new();
    let pid_path = directory.0.join("pid");
    let cli = CliClient {
            command: "python3".into(),
            args: vec!["-c".into(), "import json,os,sys,subprocess; from pathlib import Path; json.load(sys.stdin); Path(sys.argv[1]+'.tmp').write_text(str(os.getpid())); os.replace(sys.argv[1]+'.tmp',sys.argv[1]); child=subprocess.Popen([sys.executable,'-c','import time; time.sleep(60)']); print(json.dumps({'childPid':child.pid}),flush=True)".into(), pid_path.to_string_lossy().into()],
            entry: None,
            reader: None,
        };
    let (send, receive) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let context = KernelToolExecutionContext {
            output_directory: None,
            workspace_root: None,
            workspace_id: None,
            private_resolved_targets: vec![],
            workspace_write_targets: None,
            file_access: Default::default(),
            cancellation: Default::default(),
            progress: Default::default(),
        };
        let _ = send.send(cli.call("spawn", json!({}), None, &context, &mut None));
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while !pid_path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let owned_group = std::fs::read_to_string(pid_path).unwrap().parse().unwrap();
    let result = bounded_worker_result(receive, worker, owned_group).unwrap();
    assert!(result.failure.is_none());
    assert!(result.output["childPid"].as_u64().is_some());
}

#[test]
fn tool_list_notifications_refresh_only_the_next_view_and_preserve_inflight_changes() {
    let directory = TestDirectory::new();
    let script = directory.0.join("changing-tools.py");
    std::fs::write(&script, r#"import json,os,sys
from pathlib import Path
lists=0
def notify():
    print(json.dumps({'jsonrpc':'2.0','method':'notifications/tools/list_changed'}),flush=True)
for line in sys.stdin:
    request=json.loads(line)
    method=request['method']
    if method=='fixture/change':
        print(json.dumps({'jsonrpc':'2.0','method':'notifications/message','params':{'level':'info','logger':'fixture','data':'idle log'}}),flush=True)
        print(json.dumps({'jsonrpc':'2.0','method':'notifications/progress','params':{'progressToken':'fixture','progress':1}}),flush=True)
        for _ in range(3): notify()
        continue
    if 'id' not in request: continue
    if method=='initialize':
        result={'protocolVersion':'2025-06-18','capabilities':{'tools':{'listChanged':True}},'serverInfo':{'name':'changing','version':'1'}}
    elif method=='tools/list':
        lists+=1
        Path(__file__).with_name('list-count').write_text(str(lists))
        name,kind={1:('first','string'),2:('second','integer')}.get(lists,('third','boolean'))
        result={'tools':[{'name':name,'inputSchema':{'type':'object'}},{'name':'shared','inputSchema':{'type':'object','properties':{'value':{'type':kind}}}}]}
        if lists==2: notify()
    else:
        result={'content':[{'type':'text','text':str(os.getpid())+':'+request['params']['name']}],'isError':False}
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}),flush=True)
"#).unwrap();
    let args = quoted_path_arg(&script);
    let settings = json!({"mcp.servers":serde_json::to_string(&json!([{
            "id":"changing", "name":"Changing", "transport":"stdio",
            "command":FIXTURE_PYTHON, "args":args, "enabled":true,
        }])).unwrap()});
    let sources = available_server_sources(&settings).unwrap();
    let selected = BTreeMap::from([(mcp_plugin_uri("changing"), "instance:changing".into())]);
    let first = McpRuntime::from_selected_sources(&sources, &selected, None).unwrap();
    let original = first
        .tools()
        .find(|tool| tool.remote_name == "first")
        .unwrap()
        .clone();
    let ToolClient::Mcp(client) = &original.instance.client else {
        panic!("stdio fixture")
    };
    let count = || std::fs::read_to_string(directory.0.join("list-count")).unwrap();
    let names = |runtime: &McpRuntime| {
        runtime
            .tools()
            .map(|tool| tool.remote_name.clone())
            .collect::<Vec<_>>()
    };
    let schema = |runtime: &McpRuntime| {
        runtime
            .tools()
            .find(|tool| tool.remote_name == "shared")
            .unwrap()
            .input_schema
            .clone()
    };
    assert_eq!(count(), "1");
    assert!(!first.has_catalog_changes());
    let unchanged = first.extend_selected_sources(&sources, &selected).unwrap();
    assert_eq!(
        count(),
        "1",
        "no notification must not cause tools/list polling"
    );

    // No request is waiting for a response: logging/progress must not block
    // the three following directory notifications on the single-slot channel.
    client.notify("fixture/change", json!({})).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while client.transport.tools_revision.load(Ordering::Acquire) < 3 {
        assert!(
            Instant::now() < deadline,
            "idle tool notifications were not consumed"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(unchanged.has_catalog_changes());
    assert_eq!(
        count(),
        "1",
        "notification receipt does not eagerly re-list tools"
    );
    let refreshed = unchanged
        .extend_selected_sources(&sources, &selected)
        .unwrap();
    assert_eq!(count(), "2");
    assert_eq!(names(&first), vec!["first", "shared"]);
    assert_eq!(names(&refreshed), vec!["second", "shared"]);
    assert_eq!(schema(&first)["properties"]["value"]["type"], "string");
    assert_eq!(schema(&refreshed)["properties"]["value"]["type"], "integer");
    assert!(
        refreshed.has_catalog_changes(),
        "notification during tools/list remains pending"
    );
    let settled = refreshed
        .extend_selected_sources(&sources, &selected)
        .unwrap();
    assert_eq!(count(), "3");
    assert_eq!(names(&settled), vec!["shared", "third"]);
    assert_eq!(schema(&settled)["properties"]["value"]["type"], "boolean");
    assert!(!settled.has_catalog_changes());
    let stable = settled
        .extend_selected_sources(&sources, &selected)
        .unwrap();
    assert_eq!(count(), "3");

    let current = stable
        .tools()
        .find(|tool| tool.remote_name == "shared")
        .unwrap();
    assert!(Arc::ptr_eq(&original.instance, &current.instance));
    assert_eq!(original.plugin_instance_ref, current.plugin_instance_ref);
    let context = KernelToolExecutionContext {
        output_directory: None,
        workspace_root: None,
        workspace_id: None,
        private_resolved_targets: vec![],
        workspace_write_targets: None,
        file_access: Default::default(),
        cancellation: Default::default(),
        progress: Default::default(),
    };
    let old_result = original.call(json!({}), &context, &mut None).unwrap();
    let new_result = current.call(json!({}), &context, &mut None).unwrap();
    let old_text = old_result.output["content"][0]["text"].as_str().unwrap();
    let new_text = new_result.output["content"][0]["text"].as_str().unwrap();
    assert!(old_text.ends_with(":first") && new_text.ends_with(":shared"));
    assert_eq!(old_text.split(':').next(), new_text.split(':').next());
    first.shutdown().unwrap();
    unchanged.shutdown().unwrap();
    refreshed.shutdown().unwrap();
    settled.shutdown().unwrap();
    assert!(current
        .call(json!({}), &context, &mut None)
        .unwrap()
        .failure
        .is_none());
    stable.shutdown().unwrap();
    assert_eq!(
        original
            .call(json!({}), &context, &mut None)
            .unwrap_err()
            .code,
        "mcp_server_stopped"
    );
}

#[test]
fn multiple_tools_share_the_instance_until_the_last_runtime_view_releases() {
    struct Directory(std::path::PathBuf);
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = Directory(
        std::env::temp_dir().join(format!("achbit-mcp-views-{}-{stamp}", std::process::id())),
    );
    std::fs::create_dir(&root.0).unwrap();
    let script = root.0.join("server.py");
    std::fs::write(&script, r#"import json,os,sys
for line in sys.stdin:
    request=json.loads(line)
    if 'id' not in request: continue
    method=request['method']
    if method=='initialize':
        result={'protocolVersion':'2025-06-18','capabilities':{'tools':{}},'serverInfo':{'name':'views','version':'1'}}
    elif method=='tools/list':
        result={'tools':[{'name':name,'description':name,'inputSchema':{'type':'object'}} for name in ['first','second']]}
    else:
        result={'content':[{'type':'text','text':str(os.getpid())+':'+request['params']['name']}],'isError':False}
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}),flush=True)
"#).unwrap();
    let settings = json!({"mcp.servers":serde_json::to_string(&json!([{
            "id":"views", "name":"Views", "transport":"stdio", "command":FIXTURE_PYTHON, "args":quoted_path_arg(&script), "enabled":true
        }])).unwrap()});
    let sources = available_server_sources(&settings).unwrap();
    let selected = BTreeMap::from([(mcp_plugin_uri("views"), "instance:views".into())]);
    let first = McpRuntime::from_selected_sources(&sources, &selected, None).unwrap();
    let second = first.extend_selected_sources(&sources, &selected).unwrap();
    let context = || KernelToolExecutionContext {
        output_directory: None,
        workspace_root: None,
        workspace_id: None,
        private_resolved_targets: vec![],
        workspace_write_targets: None,
        file_access: Default::default(),
        cancellation: KernelCancellationToken::default(),
        progress: Default::default(),
    };
    let call = |runtime: &McpRuntime, name: &str| {
        runtime
            .tools()
            .find(|tool| tool.remote_name == name)
            .unwrap()
            .call(json!({}), &context(), &mut None)
    };
    let one = call(&first, "first").unwrap();
    let two = call(&second, "second").unwrap();
    assert!(one.failure.is_none() && two.failure.is_none());
    let one = one.output["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    let two = two.output["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(one.ends_with(":first") && two.ends_with(":second"));
    assert_eq!(
        one.split(':').next(),
        two.split(':').next(),
        "both tools execute in the same server process"
    );
    first.shutdown().unwrap();
    assert!(call(&second, "first").unwrap().failure.is_none());
    second.shutdown().unwrap();
    for name in ["first", "second"] {
        assert_eq!(call(&second, name).unwrap_err().code, "mcp_server_stopped");
    }
    second.shutdown().unwrap();
}

#[test]
fn cli_generations_execute_pinned_entries_without_a_server() {
    struct Directory(std::path::PathBuf);
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = Directory(
        std::env::temp_dir().join(format!("achbit-cli-plugin-{}-{stamp}", std::process::id())),
    );
    std::fs::create_dir(&root.0).unwrap();
    let args = json!([
        "",
        "two words",
        "single'quote",
        "double\"quote",
        "back\\slash",
        ""
    ]);
    std::fs::write(root.0.join("achbit-tool.json"),serde_json::to_vec(&json!({"id":"sample","name":"Sample","description":"Report implementation","command":FIXTURE_PYTHON,"entry":"main.py","args":args,"tools":[{"name":"version","description":"Read implementation","inputSchema":{"type":"object"}}]})).unwrap()).unwrap();
    let write = |version: &str| {
        std::fs::write(root.0.join("main.py"),format!("import json,sys\njson.load(sys.stdin)\njson.dump({{\"version\":\"{version}\",\"args\":sys.argv[1:]}},sys.stdout)\n")).unwrap()
    };
    write("first");
    let settings = json!({"plugins.sources":serde_json::to_string(&json!([{"id":"sample","path":root.0,"enabled":true}])).unwrap()});
    let selected = |instance: &str| {
        BTreeMap::from([("plugin://sample@cli".to_string(), instance.to_string())])
    };
    let first = McpRuntime::from_selected_sources(
        &available_server_sources(&settings).unwrap(),
        &selected("instance:first"),
        None,
    )
    .unwrap();
    write("second");
    let second = first
        .extend_selected_sources(
            &available_server_sources(&settings).unwrap(),
            &selected("instance:second"),
        )
        .unwrap();
    let context = |attempt: &str| KernelToolExecutionContext {
        output_directory: Some(root.0.join(attempt)),
        workspace_root: None,
        workspace_id: None,
        private_resolved_targets: vec![],
        workspace_write_targets: None,
        file_access: Default::default(),
        cancellation: KernelCancellationToken::default(),
        progress: Default::default(),
    };
    let old = first
        .tools()
        .next()
        .unwrap()
        .call(json!({}), &context("old"), &mut None)
        .unwrap();
    let new = second
        .tools()
        .next()
        .unwrap()
        .call(json!({}), &context("new"), &mut None)
        .unwrap();
    assert!(old.failure.is_none() && new.failure.is_none());
    assert_eq!(old.output["version"], "first");
    assert_eq!(new.output["version"], "second");
    assert_eq!(old.output["args"], args);
    assert_eq!(new.output["args"], args);
    assert!(matches!(
        second.tools().next().unwrap().instance.client,
        ToolClient::Cli(_)
    ));
}

#[test]
fn structured_tool_failure_preserves_provider_error() {
    let result = decode_tool_call_result(
        "read",
        json!({
            "content": [{ "type": "text", "text": "failure" }],
            "structuredContent": {
                "error": {
                    "code": "pdf_extract_failed",
                    "message": "invalid PDF"
                }
            },
            "isError": true
        }),
    )
    .expect("valid MCP tool failure");
    let failure = result.failure.expect("provider failure");
    assert_eq!(failure.code, "pdf_extract_failed");
    assert_eq!(failure.message, "invalid PDF");
    assert_eq!(result.output["isError"], true);
    let image_failure = decode_tool_call_result(
        "capture",
        json!({"isError":true,"content":[
            {"type":"text","text":"Window no longer exists"},
            {"type":"image","data":"pixel-bytes","mimeType":"image/png"}]}),
    )
    .unwrap();
    let message = image_failure.failure.unwrap().message;
    assert!(message.contains("Window no longer exists"));
    assert!(!message.contains("pixel-bytes"));
}

#[test]
fn cancelled_tool_call_stops_and_reclaims_the_stdio_server() {
    let directory = TestDirectory::new();
    let script = directory.0.join("server.py");
    std::fs::write(
        &script,
        include_str!("../../../../fixtures/skill-mcp-smoke/mcp/mcp-text-tools/server.py"),
    )
    .unwrap();
    let settings = json!({
        "mcp.autoLoad": true,
        "mcp.servers": serde_json::to_string(&json!([{
            "id": "fixture.mcp.cancelled",
            "name": "Fixture MCP Cancellation",
            "transport": "stdio",
            "command": FIXTURE_PYTHON,
            "args": quoted_path_arg(&script),
            "enabled": true,
        }])).expect("settings"),
    });
    let runtime = McpRuntime::from_selected_sources(
        &available_server_sources(&settings).unwrap(),
        &BTreeMap::from([(
            mcp_plugin_uri("fixture.mcp.cancelled"),
            "plugin-instance:test:cancelled".to_string(),
        )]),
        None,
    )
    .expect("start selected MCP runtime");
    let tool = runtime.tools().next().expect("mapped tool");
    let cancellation = KernelCancellationToken::default();
    cancellation.cancel();
    let context = KernelToolExecutionContext {
        output_directory: None,
        workspace_root: None,
        workspace_id: None,
        private_resolved_targets: Vec::new(),
        workspace_write_targets: None,
        file_access: Default::default(),
        cancellation,
        progress: Default::default(),
    };

    let error = tool
        .call(json!({ "text": "Achbit" }), &context, &mut None)
        .expect_err("cancelled MCP call must fail after process cleanup");
    assert_eq!(error.code, "mcp_tool_cancelled");
    runtime
        .shutdown()
        .expect("cancelled runtime is already reclaimed");
}
