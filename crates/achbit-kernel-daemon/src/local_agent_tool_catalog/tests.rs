use super::*;
use crate::local_agent_mcp::{quoted_path_arg, FIXTURE_PYTHON};
use achbit_kernel_runtime::executors::EmptySecretProvider;

#[test]
fn image_read_description_retains_the_same_directory_and_file_access_contract() {
    for read_images in [false, true] {
        let installed = Box::new(
            BuiltinToolProvider::prepare(
                KernelExecutorConfig {
                    read_images,
                    ..Default::default()
                },
                Arc::new(EmptySecretProvider),
                false,
            )
            .unwrap(),
        )
        .install()
        .unwrap();
        let read = installed
            .tools
            .iter()
            .find(|tool| tool.name == "fs.read")
            .unwrap();
        assert!(read.description.contains("bound workspace directory"));
        assert!(read
            .description
            .contains("External files use file-read permission"));
        assert_eq!(
            read.description.contains("returned as model images"),
            read_images
        );
    }
}

#[test]
fn browser_service_arguments_are_optional_but_supplied_values_are_validated() {
    let input = json!({"action":"start", "command":"example-server", "directory":"/project", "url":"http://127.0.0.1:8080"});
    assert!(browser_targets("browser.service", &input).is_ok());
    for args in [json!([]), json!(["--port", "8080"])] {
        let mut input = input.clone();
        input["args"] = args;
        assert!(browser_targets("browser.service", &input).is_ok());
    }
    for args in [json!(null), json!("--port 8080"), json!([1])] {
        let mut input = input.clone();
        input["args"] = args;
        assert!(browser_targets("browser.service", &input).is_err());
    }
}

#[test]
fn task_selection_removes_dispatch_bindings_and_can_run_without_extensions_or_shell() {
    for names in [vec!["fs.read".to_owned()], vec![]] {
        let selection = ToolSelection {
            kernel: Some(names.clone()),
            controls: Some(vec![]),
            plugins: false,
        };
        let catalog = ToolCatalogSnapshot::prepare(
            "extension:task",
            KernelExecutorConfig::default(),
            Arc::new(EmptySecretProvider),
            McpRuntime::default(),
            false,
            crate::local_agent_product_tools::test_product_tools(),
            &selection,
        )
        .unwrap();
        let view = catalog.provider_view();
        let visible = view.as_array().unwrap();
        assert_eq!(visible.len(), names.len());
        for name in [
            "bash",
            "powershell",
            "process",
            "fs.write",
            "fs.edit",
            "plugin.search",
            "container",
        ] {
            assert!(
                catalog.binding_for_name(name).is_err(),
                "{name} must have no execution binding"
            );
        }
        if !names.is_empty() {
            assert_eq!(visible[0]["name"], "fs.read");
            assert!(catalog.binding_for_name("fs.read").is_ok());
            let binding = visible[0]["toolBindingRef"].as_str().unwrap();
            assert!(catalog.binding(binding, "fs.write").is_err());
        }
        catalog.dispose().unwrap();
    }
}

#[test]
fn process_start_declares_only_installed_execution_targets() {
    let shell = if cfg!(windows) { "powershell" } else { "bash" };
    for names in [vec!["process".into()], vec!["process".into(), shell.into()]] {
        let selection = ToolSelection {
            kernel: Some(names.clone()),
            plugins: false,
            ..Default::default()
        };
        let catalog = ToolCatalogSnapshot::prepare(
            "extension:process-selection",
            KernelExecutorConfig::default(),
            Arc::new(EmptySecretProvider),
            McpRuntime::default(),
            false,
            crate::local_agent_product_tools::test_product_tools(),
            &selection,
        )
        .unwrap();
        let view = catalog.provider_view();
        let process = view
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "process")
            .unwrap();
        let properties = &process["inputSchema"]["properties"];
        if names.len() == 1 {
            assert_eq!(
                properties["action"]["enum"],
                json!(["wait", "status", "cancel"])
            );
            assert!(properties.get("tool").is_none());
            assert!(!process["description"].as_str().unwrap().contains("start"));
        } else {
            assert_eq!(properties["tool"]["enum"], json!([shell]));
        }
        catalog.dispose().unwrap();
    }
}

#[test]
fn process_targets_follow_selected_plugin_bindings() {
    let root = std::env::temp_dir().join(format!("background-catalog-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let script = root.join("server.py");
    std::fs::write(&script, r#"import json,sys
for line in sys.stdin:
    r=json.loads(line)
    if 'id' not in r: continue
    if r['method']=='initialize': out={'protocolVersion':'2025-06-18','capabilities':{'tools':{}},'serverInfo':{'name':'background','version':'1'}}
    elif r['method']=='tools/list': out={'tools':[{'name':'work','description':'Independent work','inputSchema':{'type':'object','properties':{}}}]}
    else: out={'content':[{'type':'text','text':'done'}]}
    print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':out}),flush=True)
"#).unwrap();
    let settings = json!({"mcp.servers":serde_json::to_string(&json!([{
            "id":"background", "name":"Background", "transport":"stdio", "command":FIXTURE_PYTHON,
            "args":quoted_path_arg(&script), "enabled":true
        }])).unwrap()});
    let runtime = McpRuntime::from_selected_sources(
        &crate::local_agent_mcp::available_server_sources(&settings).unwrap(),
        &BTreeMap::from([(
            "plugin://background@mcp".into(),
            "instance:background".into(),
        )]),
        None,
    )
    .unwrap();
    let catalog = ToolCatalogSnapshot::prepare(
        "extension:background",
        KernelExecutorConfig::default(),
        Arc::new(EmptySecretProvider),
        runtime,
        false,
        crate::local_agent_product_tools::test_product_tools(),
        &ToolSelection {
            kernel: Some(vec!["process".into(), "fs.read".into()]),
            plugins: true,
            ..Default::default()
        },
    )
    .unwrap();
    let view = catalog.provider_view();
    let process = view
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "process")
        .unwrap();
    assert_eq!(
        process["inputSchema"]["properties"]["tool"]["enum"],
        json!(["mcp.background.work"])
    );
    assert!(catalog
        .binding_for_name("mcp.background.work")
        .unwrap()
        .supports_background());
    assert!(!catalog
        .binding_for_name("fs.read")
        .unwrap()
        .supports_background());
    assert!(!catalog
        .binding_for_name("process")
        .unwrap()
        .supports_background());
    catalog.dispose().unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn managed_mcp_cancellation_preserves_cancelled_and_business_failure_outcomes() {
    use achbit_kernel_runtime::executors::KernelCancellationToken;
    use std::net::{TcpListener, TcpStream};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    struct Fixture {
        root: std::path::PathBuf,
        jobs: crate::managed_processes::Jobs,
        catalog: Option<Arc<ToolCatalogSnapshot>>,
        ready: std::net::SocketAddr,
        ready_thread: Option<std::thread::JoinHandle<()>>,
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self
                .jobs
                .release_run("session:mcp-cancel", "run:mcp-cancel");
            if let Some(catalog) = &self.catalog {
                let _ = catalog.dispose();
            }
            let _ = TcpStream::connect(self.ready);
            if let Some(thread) = self.ready_thread.take() {
                let _ = thread.join();
            }
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let ready = listener.local_addr().unwrap();
    let (sent, received) = std::sync::mpsc::channel();
    let ready_thread = std::thread::spawn(move || {
        if listener.accept().is_ok() {
            let _ = sent.send(());
        }
    });
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let mut fixture = Fixture {
        root: std::env::temp_dir()
            .join(format!("managed-mcp-cancel-{}-{stamp}", std::process::id())),
        jobs: Default::default(),
        catalog: None,
        ready,
        ready_thread: Some(ready_thread),
    };
    std::fs::create_dir(&fixture.root).unwrap();
    let script = fixture.root.join("server.py");
    std::fs::write(&script, r#"import json,socket,sys
for line in sys.stdin:
    request=json.loads(line)
    if 'id' not in request: continue
    method=request['method']
    if method=='initialize':
        result={'protocolVersion':'2025-06-18','capabilities':{'tools':{}},'serverInfo':{'name':'cancel','version':'1'}}
    elif method=='tools/list':
        result={'tools':[{'name':'work','description':'Background work','inputSchema':{'type':'object','properties':{'behavior':{'type':'string','enum':['failure','wait']}}}}]}
    elif request['params']['arguments']['behavior']=='failure':
        result={'isError':True,'content':[{'type':'text','text':'original business failure'}],'structuredContent':{'error':{'code':'fixture_business_failure','message':'original business failure'}}}
    else:
        socket.create_connection(('127.0.0.1',int(sys.argv[1]))).close()
        sys.stdin.read()
        break
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}),flush=True)
"#).unwrap();
    let settings = json!({"mcp.servers":serde_json::to_string(&json!([{
            "id":"cancel", "name":"Cancel", "transport":"stdio", "command":FIXTURE_PYTHON,
            "args":format!("{} {}", quoted_path_arg(&script), ready.port()), "enabled":true
        }])).unwrap()});
    let runtime = McpRuntime::from_selected_sources(
        &crate::local_agent_mcp::available_server_sources(&settings).unwrap(),
        &BTreeMap::from([("plugin://cancel@mcp".into(), "instance:cancel".into())]),
        None,
    )
    .unwrap();
    let catalog = ToolCatalogSnapshot::prepare(
        "extension:cancel",
        KernelExecutorConfig::default(),
        Arc::new(EmptySecretProvider),
        runtime,
        false,
        crate::local_agent_product_tools::test_product_tools(),
        &ToolSelection {
            kernel: Some(vec!["process".into()]),
            plugins: true,
            ..Default::default()
        },
    )
    .unwrap();
    fixture.catalog = Some(Arc::clone(&catalog));
    let start = |job: &str, behavior: &str| {
        let binding = catalog.binding_for_name("mcp.cancel.work").unwrap();
        let input = binding.canonicalize(json!({"behavior":behavior})).unwrap();
        let lease = binding.begin_attempt().unwrap();
        let invocation_id = format!("attempt:{job}");
        fixture.jobs.start(json!({"jobId":job, "sessionId":"session:mcp-cancel", "runId":"run:mcp-cancel",
                "callId":format!("call:{job}"), "attemptId":invocation_id, "toolName":"mcp.cancel.work",
                "command":"mcp.cancel.work", "targets":[]}), move |cancellation, progress| {
                let _lease = lease;
                binding.invoke(&invocation_id, input, KernelToolExecutionContext {
                    output_directory: None, workspace_root: None, workspace_id: None,
                    private_resolved_targets: vec![], workspace_write_targets: None,
                    file_access: Default::default(), cancellation, progress,
                }, &mut None).map_err(|error| format!("{}: {}", error.code, error.message))
            }).unwrap()
    };
    start("job:failure", "failure");
    let failed = fixture
        .jobs
        .control(
            "session:mcp-cancel",
            "run:mcp-cancel",
            "job:failure",
            "wait",
            Some(5),
            &KernelCancellationToken::default(),
        )
        .unwrap();
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["error"]["code"], "fixture_business_failure");
    assert_eq!(failed["error"]["message"], "original business failure");
    start("job:cancel", "wait");
    received
        .recv_timeout(Duration::from_secs(5))
        .expect("MCP tool reached its blocking execution");
    let cancelled = fixture
        .jobs
        .control(
            "session:mcp-cancel",
            "run:mcp-cancel",
            "job:cancel",
            "cancel",
            Some(5),
            &KernelCancellationToken::default(),
        )
        .unwrap();
    assert_eq!(cancelled["status"], "cancelled", "{cancelled}");
    assert_eq!(cancelled["error"]["code"], "tool_execution_cancelled");
    assert!(cancelled["error"]["message"]
        .as_str()
        .unwrap()
        .contains("request was cancelled"));
    assert!(!fixture.jobs.has_active_work().unwrap());
    fixture
        .jobs
        .release_run("session:mcp-cancel", "run:mcp-cancel")
        .unwrap();
    catalog.dispose().unwrap();
}

#[test]
fn inactive_plugin_setup_does_not_break_the_recipe_or_create_a_binding() {
    let root = tempfile::tempdir().unwrap();
    let gui = Arc::new(Mutex::new(crate::GuiState::open_at(root.path()).unwrap()));
    let runtime = crate::host_runtime::HostRuntime::default();
    let host = runtime.plugin_host(gui);
    // No disabled registrations remain after the last successful enable.
    let prepare = |child, host, controls, extra: &str| {
        let selection = ToolSelection {
            kernel: Some(vec![
                "plugin.search".into(),
                "plugin.enable".into(),
                extra.into(),
            ]),
            controls,
            ..Default::default()
        };
        let product = Arc::try_unwrap(crate::local_agent_product_tools::test_product_tools())
            .ok()
            .unwrap()
            .with_plugin_settings(json!({}), child)
            .with_plugin_host(host, &selection);
        ToolCatalogSnapshot::prepare(
            "extension:conditional-setup",
            KernelExecutorConfig::default(),
            Arc::new(EmptySecretProvider),
            McpRuntime::default(),
            false,
            Arc::new(product),
            &selection,
        )
    };
    let catalog = prepare(false, Some(host.clone()), None, "fs.read").unwrap();
    assert!(catalog.binding_for_name("plugin.search").is_ok());
    assert!(catalog.binding_for_name("fs.read").is_ok());
    assert!(catalog.binding_for_name("plugin.enable").is_err());
    assert!(catalog.binding_for_name("plugin.install").is_err());
    assert_eq!(catalog.provider_view().as_array().unwrap().len(), 2);
    catalog.dispose().unwrap();
    for result in [
        prepare(true, Some(host.clone()), None, "fs.read"),
        prepare(false, Some(host.clone()), Some(vec![]), "fs.read"),
        prepare(false, None, None, "fs.read"),
        prepare(false, Some(host), None, "missing.tool"),
    ] {
        assert_eq!(result.err().unwrap().code, "task_tool_unavailable");
    }
}

#[test]
fn unknown_task_tools_fail_preparation_instead_of_silent_removal() {
    let selection = ToolSelection {
        kernel: Some(vec!["missing.tool".into()]),
        ..Default::default()
    };
    let result = ToolCatalogSnapshot::prepare(
        "extension:task",
        KernelExecutorConfig::default(),
        Arc::new(EmptySecretProvider),
        McpRuntime::default(),
        false,
        crate::local_agent_product_tools::test_product_tools(),
        &selection,
    );
    assert!(result.is_err());
    assert_eq!(result.err().unwrap().code, "task_tool_unavailable");
}

#[test]
fn documents_are_selected_extensions_while_process_is_core() {
    for selected in [false, true] {
        let mut product = crate::local_agent_product_tools::test_product_tools();
        if selected {
            Arc::get_mut(&mut product).unwrap().document_instance = Some((
                "plugin-instance:documents".into(),
                crate::local_agent_cli::NativeExecutable::documents()
                    .unwrap()
                    .unwrap(),
            ));
        }
        let catalog = ToolCatalogSnapshot::prepare(
            "extension:documents",
            KernelExecutorConfig::default(),
            Arc::new(EmptySecretProvider),
            McpRuntime::default(),
            false,
            product,
            &ToolSelection::default(),
        )
        .unwrap();
        let view = catalog.provider_view();
        let tools = view.as_array().unwrap();
        assert!(tools.iter().any(|tool| tool["name"] == "fs.read"));
        assert!(tools.iter().any(|tool| tool["name"] == "process"
            && tool["origin"] == "coreBuiltin"
            && tool.get("pluginUri").is_none()));
        assert!(!tools
            .iter()
            .any(|tool| matches!(tool["name"].as_str(), Some("doc.read" | "doc.search"))));
        let renderer = tools.iter().find(|tool| tool["name"] == "document.render");
        assert_eq!(renderer.is_some(), selected);
        if let Some(renderer) = renderer {
            let binding = catalog.binding_for_name("document.render").unwrap();
            for (format, path, starts) in [
                ("html", "test.html", false),
                ("markdown", "test.md", false),
                ("pdf", "test.pdf", true),
            ] {
                let input = binding
                    .canonicalize(json!({"path":path,"format":format,"content":"hello"}))
                    .unwrap();
                assert_eq!(binding.starts_document_process(&input), starts);
            }
            assert_eq!(renderer["origin"], "extension");
            assert_eq!(renderer["pluginUri"], "plugin://documents@builtin");
            assert_eq!(renderer["possibleEffects"], json!(["workspaceMutation"]));
        }
        catalog.dispose().unwrap();
    }
}

#[test]
fn guide_launch_depends_on_the_executable_bound_to_this_request() {
    use crate::local_agent_cli::{NativeBinding, NativeExecutable};
    use achbit_host_connection::plugin_artifact::NativePlugin;
    let dir = tempfile::tempdir().unwrap();
    for selected in [false, true] {
        let mut product = crate::local_agent_product_tools::test_product_tools();
        if selected {
            let installed = NativeExecutable {
                executable: dir.path().join("program"),
                binding: NativeBinding::Installed {
                    plugin: NativePlugin::Documents,
                    generation: 0,
                    sha256: "a".repeat(64),
                    _lease: crate::managed_plugins::ReaderLease::acquire(dir.path().to_owned())
                        .unwrap(),
                },
            };
            Arc::get_mut(&mut product).unwrap().document_instance =
                Some(("plugin-instance:documents".into(), installed));
        }
        let catalog = ToolCatalogSnapshot::prepare(
            "guide",
            KernelExecutorConfig::default(),
            Arc::new(EmptySecretProvider),
            McpRuntime::default(),
            false,
            product,
            &ToolSelection::default(),
        )
        .unwrap();
        let binding = catalog.binding_for_name("skill.read").unwrap();
        let input = binding
            .canonicalize(json!({"name":"achbit-documents","path":"SKILL.md"}))
            .unwrap();
        assert_eq!(binding.starts_document_process(&input), selected);
        catalog.dispose().unwrap();
    }
}

fn document_context(
    target: &std::path::Path,
    archive: Option<std::path::PathBuf>,
) -> KernelToolExecutionContext {
    KernelToolExecutionContext {
        output_directory: archive,
        workspace_root: Some(target.parent().unwrap().to_str().unwrap().into()),
        workspace_id: Some("workspace:docs".into()),
        private_resolved_targets: vec![target.to_str().unwrap().into()],
        workspace_write_targets: None,
        file_access: Default::default(),
        cancellation: Default::default(),
        progress: Default::default(),
    }
}

#[test]
fn document_archive_failure_keeps_the_written_file_and_original_error() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("workspace/report.md");
    let blocker = root.path().join("not-a-directory");
    std::fs::write(&blocker, "block archive").unwrap();
    let io_error = std::fs::create_dir_all(&blocker).unwrap_err().to_string();
    let catalog = ToolCatalogSnapshot::from_providers(
        "extension:docs",
        vec![Box::new(DocumentToolProvider {
            instance: "plugin-instance:docs".into(),
            renderer: crate::local_agent_cli::NativeExecutable::documents()
                .unwrap()
                .unwrap(),
        })],
    )
    .unwrap();
    let binding = catalog.binding_for_name("document.render").unwrap();
    let content = "# 已保存\n";
    for (archive, code, message) in [
        (
            None,
            "artifact_storage_unavailable",
            "Document archive is unavailable.",
        ),
        (Some(blocker), "artifact_archive_failed", io_error.as_str()),
    ] {
        let input = binding
            .canonicalize(json!({"path":"report.md", "format":"markdown", "content":content}))
            .unwrap();
        let run = binding.invoke(
            "attempt:doc",
            input,
            document_context(&target, archive),
            &mut None,
        );
        assert_eq!(std::fs::read(&target).unwrap(), content.as_bytes());
        let run = run
            .expect("a successful write must have an execution result even if its archive failed");
        assert_eq!(run.outcome, KernelToolExecutionOutcome::Failed);
        let error = run.error.unwrap();
        assert_eq!(
            (error.code.as_str(), error.message.as_str()),
            (code, message)
        );
        assert_eq!(run.output["saved"], true);
        assert_eq!(run.output["workspaceId"], "workspace:docs");
        assert_eq!(run.output["path"], "report.md");
        assert_eq!(run.output["sizeBytes"], content.len());
        assert!(run.output.get("artifacts").is_none());
        assert!(run.output.get("fileChanges").is_none());
    }
    catalog.dispose().unwrap();
}

#[test]
fn archived_document_survives_a_later_change_fact_error() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("workspace/report.md");
    let archive = root.path().join("archive");
    let content = "Written first.";
    let input =
        documents::prepare(json!({"path":"report.md","format":"markdown","content":content}))
            .unwrap();
    let mut saved = documents::render(
        &input,
        DocumentContext {
            invocation_id: "attempt:doc",
            workspace_id: "workspace:docs",
            target: &target,
            renderer: std::path::Path::new("unused"),
            cancelled: &|| false,
        },
    )
    .unwrap();
    let mut context = document_context(&target, Some(archive.clone()));
    // Exercise the fact builder's real missing-binding error, after a real archive copy.
    context.workspace_id = None;
    let error = archive_saved_document(
        "attempt:doc",
        &context,
        &target,
        &input.path,
        json!({"exists":false}),
        &mut saved,
    )
    .unwrap_err();
    assert_eq!(error.code, "file_change_failed");
    assert_eq!(
        error.message,
        achbit_kernel_abi::KernelError::MissingWorkspaceBinding.to_string()
    );
    assert_eq!(saved["saved"], true);
    assert_eq!(saved["artifacts"][0]["contentMode"], "fixed");
    assert_eq!(
        saved["artifacts"][0]["uri"],
        "artifact://artifact:attempt:doc"
    );
    assert_eq!(
        saved["artifacts"][0]["contentRef"],
        json!(archive.join("report.md"))
    );
    assert!(saved.get("fileChanges").is_none());
    std::fs::write(&target, "Changed after archive.").unwrap();
    assert_eq!(
        std::fs::read(archive.join("report.md")).unwrap(),
        content.as_bytes()
    );
}

struct DesktopStatus(bool);
impl crate::desktop_tools::DesktopExecutor for DesktopStatus {
    fn call(&self, binding: &Value, input: &Value) -> Result<Value, String> {
        assert_eq!(
            binding,
            &json!({"hostInstanceId":"desktop:test","sessionId":"session:test","runId":"run:test"})
        );
        assert_eq!(input, &json!({"action":"computer:status"}));
        if !self.0 {
            return Err("native helper unavailable".into());
        }
        Ok(
            json!({"ok":true,"data":{"platform":"native-test","permissions":{"accessibility":true}}}),
        )
    }
    fn stop(&self) -> Result<(), String> {
        Ok(())
    }
}

fn desktop_status(ready: bool) -> crate::desktop_tools::DesktopRun {
    crate::desktop_tools::DesktopHost::for_test("desktop:test", Arc::new(DesktopStatus(ready)))
        .run("session:test", "run:test")
}

#[tokio::test]
async fn native_catalog_uses_independent_desktop_and_gui_capabilities() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    for (case, capture, computer) in [(1, false, true), (2, true, true), (3, true, false)] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let host_id = format!("acinstance_{case:064x}");
        let token = format!("achost_{case:064x}");
        let registration = json!({
            "hostInstanceId": host_id, "endpoint": address.to_string(),
            "callbackToken": token, "remove": false,
        });
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            // Registration and catalog installation each query the same Host.
            for _ in 0..2 {
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline, "Host request timed out");
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("Host accept: {error}"),
                    }
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = String::new();
                BufReader::new(&stream).read_line(&mut request).unwrap();
                let request: Value = serde_json::from_str(&request).unwrap();
                assert_eq!(request["input"]["action"], "hostStatus");
                assert_eq!(request["token"], token);
                writeln!(
                    stream,
                    "{}",
                    json!({"ok":true,"data":{
                        "binding":request["binding"], "ready":true,
                        "captureAvailable":capture,
                    }})
                )
                .unwrap();
            }
        });
        let registered = crate::browser_tools::register(axum::Json(
            serde_json::from_value(registration.clone()).unwrap(),
        ))
        .await;
        let mut product = crate::local_agent_product_tools::test_product_tools();
        let config = Arc::get_mut(&mut product).unwrap();
        config.browser_binding = Some(json!({"hostInstanceId":host_id,"windowLabel":"main"}));
        config.computer_use_instance = Some(format!("plugin-instance:computer-use-{case}"));
        config.desktop = Some(desktop_status(computer));
        let catalog = ToolCatalogSnapshot::from_providers(
            "extension-generation:browser-capabilities",
            vec![Box::new(ProductToolProvider(product))],
        );
        let mut removal = registration;
        removal["remove"] = json!(true);
        let removed =
            crate::browser_tools::register(axum::Json(serde_json::from_value(removal).unwrap()))
                .await;
        server.join().unwrap();
        assert_eq!(registered.0["ok"], true);
        assert_eq!(removed.0["ok"], true);
        let catalog = catalog.unwrap();
        let view = catalog.provider_view();
        for (name, expected) in [
            ("browser.open", true),
            ("browser.page", true),
            ("browser.service", true),
            ("browser.observe", capture),
            ("browser.capture", capture),
            ("computer.control", computer),
        ] {
            let tool = view
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap();
            assert_eq!(
                tool["availability"],
                if expected { "callable" } else { "blocked" },
                "{name}"
            );
            assert_eq!(
                tool.get("availabilityReason").is_some(),
                !expected,
                "{name}"
            );
            if !expected {
                assert!(!tool["availabilityReason"]["message"]
                    .as_str()
                    .unwrap()
                    .is_empty());
            }
            if name == "computer.control" && expected {
                assert_eq!(tool["runtimeStatus"]["permissions"]["accessibility"], true);
            }
        }
        catalog.dispose().unwrap();
    }
}

#[test]
fn desktop_without_gui_is_callable_and_embedded_browser_is_explicitly_blocked() {
    let mut product = crate::local_agent_product_tools::test_product_tools();
    let config = Arc::get_mut(&mut product).unwrap();
    config.computer_use_instance = Some("plugin-instance:computer-use".into());
    config.desktop = Some(desktop_status(true));
    let catalog = ToolCatalogSnapshot::from_providers(
        "extension-generation:desktop",
        vec![Box::new(ProductToolProvider(product))],
    )
    .unwrap();
    let view = catalog.provider_view();
    let mut names = std::collections::BTreeSet::new();
    for tool in view
        .as_array()
        .unwrap()
        .iter()
        .filter(|tool| tool["pluginUri"] == "plugin://computer-use@builtin")
    {
        names.insert(tool["name"].as_str().unwrap());
        if tool["name"] == "computer.control" {
            assert_eq!(tool["availability"], "callable");
            assert_eq!(tool["runtimeStatus"]["platform"], "native-test");
        } else {
            assert_eq!(tool["availability"], "blocked");
            assert_eq!(
                tool["availabilityReason"]["code"],
                "gui_browser_unavailable"
            );
            assert_eq!(
                tool["availabilityReason"]["message"],
                "This run has no GUI window for embedded browser tools."
            );
        }
    }
    for name in [
        "computer.control",
        "browser.open",
        "browser.page",
        "browser.service",
        "browser.observe",
        "browser.capture",
    ] {
        assert!(names.contains(name), "missing {name}");
    }
    catalog.dispose().unwrap();
}

#[test]
fn browser_viewport_settings_preserve_workspace_and_page_targets() {
    let viewport = json!({"mode":"fixed","width":1280,"height":800});
    assert_eq!(
        browser_targets(
            "browser.open",
            &json!({"path":"page.html","viewport":viewport})
        )
        .unwrap(),
        vec!["page.html"]
    );
    assert_eq!(
        browser_targets(
            "browser.page",
            &json!({"action":"setViewport","previewId":"preview-1","viewport":{"mode":"adaptive"}})
        )
        .unwrap(),
        vec!["browser:preview-1"]
    );
    for input in [
        json!({"action":"setViewport","previewId":"preview-1"}),
        json!({"action":"setViewport","viewport":viewport}),
        json!({"action":"act","operation":"inspect","previewId":"preview-1","viewport":viewport}),
    ] {
        assert!(browser_targets("browser.page", &input).is_err());
    }
}

#[test]
fn browser_targets_support_coordinates_and_guarded_interface_refresh() {
    for input in [
        json!({"action":"act","previewId":"preview-1","operation":"click","x":12,"y":20}),
        json!({"action":"act","previewId":"preview-1","operation":"click","selector":"#save"}),
        json!({"action":"act","previewId":"preview-1","operation":"scroll","selector":"#panel","y":-40}),
        json!({"action":"refreshInterface"}),
    ] {
        assert!(browser_targets("browser.page", &input).is_ok(), "{input}");
    }
    for input in [
        json!({"action":"act","previewId":"preview-1","operation":"click","x":12}),
        json!({"action":"act","previewId":"preview-1","operation":"click","x":-1,"y":20}),
        json!({"action":"act","previewId":"preview-1","operation":"type","text":"hello"}),
        json!({"action":"act","previewId":"preview-1","operation":"unknown"}),
    ] {
        assert!(browser_targets("browser.page", &input).is_err(), "{input}");
    }
}

#[test]
fn default_builtin_provider_exposes_the_registered_basic_tools_and_blocks_web_search() {
    let provider = BuiltinToolProvider::prepare(
        KernelExecutorConfig::default(),
        Arc::new(EmptySecretProvider),
        true,
    )
    .expect("prepare builtin provider");
    let installed = Box::new(provider)
        .install()
        .expect("install builtin provider");
    let mut names = installed
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect::<Vec<_>>();
    names.sort_unstable();

    assert_eq!(
        names,
        [
            "bash",
            "fs.delete",
            "fs.edit",
            "fs.read",
            "fs.write",
            "powershell",
            "process",
            "web.fetch",
            "web.search",
        ]
    );
    for tool in &installed.tools {
        assert!(tool.input_schema["properties"].get("workspaceId").is_none());
    }
    assert_eq!(
        installed
            .tools
            .iter()
            .find(|tool| tool.name == "web.search")
            .expect("web.search contribution")
            .availability,
        ToolAvailability::Blocked
    );
    (installed.dispose)().expect("dispose builtin provider");
}

#[test]
fn web_search_is_callable_with_brave_secret_ref_or_explicit_endpoint() {
    for executor_config in [
        KernelExecutorConfig {
            web_search_endpoint_template: String::new(),
            web_search_auth_header_name: "Authorization".to_string(),
            web_search_auth_secret_ref: "local-secret:brave".to_string(),
            ..Default::default()
        },
        KernelExecutorConfig {
            web_search_endpoint_template: "https://search.example/v1?q={query}&limit={limit}"
                .to_string(),
            web_search_auth_header_name: "Authorization".to_string(),
            web_search_auth_secret_ref: String::new(),
            ..Default::default()
        },
    ] {
        let provider =
            BuiltinToolProvider::prepare(executor_config, Arc::new(EmptySecretProvider), true)
                .expect("prepare builtin provider");
        let installed = Box::new(provider)
            .install()
            .expect("install builtin provider");
        assert_eq!(
            installed
                .tools
                .iter()
                .find(|tool| tool.name == "web.search")
                .expect("web.search contribution")
                .availability,
            ToolAvailability::Callable
        );
        (installed.dispose)().expect("dispose builtin provider");
    }
}

#[test]
fn run_owner_can_disable_kernel_search_before_catalog_snapshot_is_built() {
    let provider = BuiltinToolProvider::prepare(
        KernelExecutorConfig {
            web_search_endpoint_template: String::new(),
            web_search_auth_header_name: "X-Subscription-Token".to_string(),
            web_search_auth_secret_ref: "local-secret:brave".to_string(),
            ..Default::default()
        },
        Arc::new(EmptySecretProvider),
        false,
    )
    .expect("prepare builtin provider");
    let installed = Box::new(provider)
        .install()
        .expect("install builtin provider");

    assert_eq!(
        installed
            .tools
            .iter()
            .find(|tool| tool.name == "web.search")
            .expect("web.search contribution")
            .availability,
        ToolAvailability::Blocked
    );
    (installed.dispose)().expect("dispose builtin provider");
}
