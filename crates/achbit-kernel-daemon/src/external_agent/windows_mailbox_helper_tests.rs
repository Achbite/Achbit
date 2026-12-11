use super::AttemptChannel;
use crate::{collaboration, external_agent::Run};
use achbit_kernel_runtime::{
    file_access::{process_visible_path, FileAccessScope},
    workspace_sandbox::windows::{self, member_stdio},
};
use serde_json::{json, Value};
use std::{path::PathBuf, process::Command, time::Duration};
use tokio::sync::watch;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a matching Windows daemon and a disposable LPAC data root"]
async fn mcp_helper_in_lpac_lists_tools_and_delivers_to_the_project_mailbox() {
    let helper = PathBuf::from(std::env::var_os("ACHBIT_TEST_MEMBER_HELPER").unwrap())
        .canonicalize()
        .unwrap();
    let area = tempfile::tempdir().unwrap();
    let root = area.path().canonicalize().unwrap();
    let workspace = root.join("project");
    let scratch = root.join("scratch");
    let home = root.join("member");
    let local = home.join("local");
    for path in [&workspace, &scratch, &home, &local] {
        std::fs::create_dir(path).unwrap();
    }
    windows::configure(&root.join("sandbox")).unwrap();
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            if let Err(error) = windows::reset() {
                eprintln!("fixture sandbox reset: {error}");
            }
        }
    }
    let _reset = Reset;
    windows::private_temp::prepare(&local, false).unwrap();
    let st = collaboration::tests::Store::new();
    st.run_command(
        json!({"action":"registry.save","expectedRevision":0,
        "entity":{"id":"fixture","kind":"dsh","name":"Test DSH","executable":"dsh"}}),
        false,
    );
    st.save("reader", "native", None, Some("b"));
    st.save("writer", "fixture", Some("reader"), None);
    st.run_command(
        json!({"action":"task.create","projectId":"p","requestId":"run",
        "memberId":"writer","title":"Send a fixture message"}),
        false,
    );
    let job = collaboration::claimed_external(&st.c, &st.s)
        .unwrap()
        .unwrap();
    let (_stop, cancel) = watch::channel(false);
    let run = Run {
        job: &job,
        home: home.clone(),
        catalog: &st.c,
        session: &st.s,
        settings: &root,
        cancel,
    };
    let channel = AttemptChannel::create(&scratch, &run).unwrap();
    let frames = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
            "name":"project_mailbox","arguments":{"action":"message.send","requestId":"mcp-send",
            "to":["reader"],"text":"来自原生助手"}}}),
    ];
    let input = frames.map(|frame| frame.to_string() + "\n").concat();
    let mut command = Command::new(helper);
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    command
        .args(["--collaboration-member", "mcp-files"])
        .arg(process_visible_path(&scratch))
        .current_dir(process_visible_path(&workspace))
        .env_clear()
        .env("SystemRoot", &system)
        .env("WINDIR", &system)
        .env("PATH", system.join("System32"))
        .env("USERPROFILE", process_visible_path(&home))
        .env("HOME", process_visible_path(&home))
        .env("LOCALAPPDATA", process_visible_path(&local))
        .env("TEMP", process_visible_path(&scratch))
        .env("TMP", process_visible_path(&scratch));
    let result = tokio::task::spawn_blocking(move || {
        let files = FileAccessScope {
            home: Some(home),
            ..Default::default()
        };
        let launch = member_stdio::Launch {
            command: &command,
            workspace: &workspace,
            scratch: &scratch,
            files: &files,
            record_ready: &|| Ok(()),
        };
        let mut released = true;
        let reply = member_stdio::execute(
            member_stdio::Request {
                launch,
                payload: input.as_bytes(),
                timeout: Duration::from_secs(40),
                max_output: 128 * 1024,
            },
            || false,
            &mut released,
        );
        assert!(released);
        reply
    });
    let output = tokio::select! {
        result = result => result.unwrap().unwrap(),
        result = channel.serve() => panic!("mailbox stopped before its helper: {result:?}"),
    };
    let replies: Vec<Value> = output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "achbit-member");
    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|item| item["name"] == "project_mailbox"));
    assert!(tools.iter().any(|item| item["name"] == "write_file"));
    assert_eq!(replies[2]["id"], 3);
    assert!(replies[2].get("error").is_none(), "{}", replies[2]);
    let body = &replies[2]["result"]["content"][0]["text"];
    let receipt: Value = serde_json::from_str(body.as_str().unwrap()).unwrap();
    assert!(receipt["messageId"].is_string(), "{receipt}");
    let received = st.run_command(
        json!({"action":"message.recv","projectId":"p","sessionId":"b"}),
        true,
    );
    let deliveries = received["deliveries"].as_array().unwrap();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0]["from"], "writer");
    assert_eq!(deliveries[0]["text"], "来自原生助手");
}
