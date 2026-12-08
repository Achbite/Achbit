//! Optional native acceptance. The control process only creates synthetic,
//! offline vendor history; deletion itself uses the real Host route and LPAC.
use super::*;
use crate::{external_agent::protocol::Wire, session_deletion};
use rusqlite::{Connection, params};
use serde_json::json;
use std::{fs, process::Stdio, time::Duration};
use tokio::{
    io::BufReader,
    process::{Child, ChildStdin, ChildStdout, Command},
};

type Rpc = Wire<BufReader<ChildStdout>, ChildStdin>;

async fn control(program: &Path, dir: &Path, profile: &Path) -> (Child, Rpc) {
    let os = std::env::var_os("SystemRoot").unwrap();
    let mut cmd = Command::new(program);
    cmd.arg("app-server")
        .env_clear()
        .current_dir(dir)
        .env("SystemRoot", &os)
        .env("WINDIR", &os)
        .env("PATH", Path::new(&os).join("System32"))
        .env(
            "CODEX_HOME",
            achbit_kernel_runtime::file_access::process_visible_path(profile),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for key in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
    ] {
        cmd.env(key, dir);
    }
    let mut child = cmd.spawn().unwrap();
    let mut rpc = Wire::new(
        Kind::Codex,
        BufReader::new(child.stdout.take().unwrap()),
        child.stdin.take().unwrap(),
    );
    rpc.experimental_api = true;
    if let Err(err) = rpc.initialize().await {
        drop(rpc);
        let output = tokio::time::timeout(Duration::from_secs(8), child.wait_with_output())
            .await
            .unwrap()
            .unwrap();
        panic!(
            "fixture setup failed before LPAC; CODEX_HOME UTF-16 length {}; {err}; {}",
            profile.as_os_str().to_string_lossy().encode_utf16().count(),
            String::from_utf8_lossy(&output.stderr)
                .chars()
                .take(1000)
                .collect::<String>()
        );
    }
    (child, rpc)
}
async fn stop(mut child: Child, rpc: Rpc) {
    drop(rpc);
    let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(status.success());
}
async fn create_thread(program: &Path, dir: &Path, profile: &Path) -> String {
    let (child, mut rpc) = control(program, dir, profile).await;
    let cwd = achbit_kernel_runtime::file_access::process_visible_path(dir);
    let created = rpc
        .request(
            "thread/start",
            json!({"cwd":cwd,"ephemeral":false,"approvalPolicy":"never","sandbox":"read-only"}),
            false,
        )
        .await
        .unwrap();
    let id = created["thread"]["id"].as_str().unwrap().to_owned();
    rpc.request("thread/inject_items",json!({"threadId":id,"items":[{"type":"message","role":"user","content":[{"type":"input_text","text":"offline release fixture"}]}]}),false).await.unwrap();
    stop(child, rpc).await;
    id
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "set ACHBIT_TEST_CODEX_RELEASE_EXE to an official native Codex CLI on Windows"]
async fn windows_official_lpac_owned_root_release_and_neighbor() {
    official(true).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "negative control for Windows Codex editions that cannot initialize inside LPAC"]
async fn windows_official_lpac_blocked_preserves_fence_and_vendor_history() {
    official(false).await;
}

async fn official(expect_success: bool) {
    let program = PathBuf::from(
        std::env::var_os("ACHBIT_TEST_CODEX_RELEASE_EXE").expect("native Codex required"),
    );
    assert!(
        program.is_absolute()
            && program
                .file_name()
                .unwrap()
                .eq_ignore_ascii_case("codex.exe")
    );
    // The current official Windows CLI cannot open its own SQLite WAL with
    // an overlong home. Use an atomically-created, disposable short root for
    // this isolating control; do not change any existing Achbit member layout.
    let base = std::env::var_os("ACHBIT_TEST_SHORT_TMP")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let fixture = tempfile::Builder::new()
        .prefix("q")
        .rand_bytes(2)
        .tempdir_in(base)
        .unwrap();
    let rt = fixture.path();
    let temp_ws = rt.join("control-cwd");
    fs::create_dir(&temp_ws).unwrap();
    achbit_kernel_runtime::workspace_sandbox::windows::configure(&rt.join("sandbox-state"))
        .unwrap();
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            if let Err(err) = achbit_kernel_runtime::workspace_sandbox::windows::reset() {
                if std::thread::panicking() {
                    eprintln!("fixture LPAC reset: {err}");
                } else {
                    panic!("fixture LPAC reset: {err}");
                }
            }
        }
    }
    let _reset = Reset;
    let catalog = rt.join("catalog");
    let db = Connection::open(&catalog).unwrap();
    db.execute_batch(include_str!(
        "../../../../../contracts/agent-runtime/catalog.sql"
    ))
    .unwrap();
    db.execute_batch(session_deletion::SCHEMA).unwrap();
    db.execute_batch(include_str!(
        "../../../../../contracts/agent-runtime/vendor-session-routes.sql"
    ))
    .unwrap();
    let owner = session_home::private_home(rt, "owner", "member", "reg")
        .unwrap()
        .join(".codex");
    let neighbor = session_home::private_home(rt, "neighbor", "member", "reg")
        .unwrap()
        .join(".codex");
    for p in [&owner, &neighbor] {
        fs::create_dir(p).unwrap();
    }
    let member = session_deletion::Member {
        id: "owner".into(),
        workdir: None,
        attachment: rt.join("attachments/owner"),
        output: rt.join("outputs/owner"),
    };
    session_deletion::record_test_owner(&db, rt, &member);
    let (id, other) = tokio::time::timeout(Duration::from_secs(90), async {
        (
            create_thread(&program, &temp_ws, &owner).await,
            create_thread(&program, &temp_ws, &neighbor).await,
        )
    })
    .await
    .expect("bounded native control fixture");
    assert_ne!(id, other);
    for (scope, thread) in [("owner", &id), ("neighbor", &other)] {
        db.execute("INSERT INTO collab_vendor_routes(scope,member,storage,driver,session,project,task,attempt,executable) VALUES(?,'member','reg','codex',?,'p','t','a',?)",
            params![scope,thread,program.to_string_lossy()]).unwrap();
    }
    let result = session_deletion::release_vendor_threads(&catalog, "owner").await;
    if !expect_success {
        let error = result.expect_err("negative control expected a blocked vendor");
        assert!(
            error.ends_with("codex_delete_initialize: external_agent_unexpected_eof"),
            "a different failure cannot satisfy this regression: {error}"
        );
        eprintln!("official LPAC deletion refused: {error}");
        assert_eq!(
            db.query_row(
                "SELECT state FROM collab_vendor_routes WHERE scope='owner'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "owned"
        );
        assert_eq!(
            session_deletion::pending_root(&catalog, "owner")
                .unwrap()
                .as_deref(),
            Some("owner")
        );
        for (profile, expected) in [(&owner, &id), (&neighbor, &other)] {
            let (c, mut rpc) = control(&program, &temp_ws, profile).await;
            assert_eq!(
                rpc.request(
                    "thread/read",
                    json!({"threadId":expected,"includeTurns":false}),
                    false
                )
                .await
                .unwrap()["thread"]["id"],
                expected.as_str()
            );
            stop(c, rpc).await;
        }
        return;
    }
    result.expect("official thread/delete must run inside the offline LPAC job");
    assert_eq!(
        db.query_row(
            "SELECT state FROM collab_vendor_routes WHERE scope='owner'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "released"
    );
    session_deletion::release_vendor_threads(&catalog, "owner")
        .await
        .unwrap();
    let (c, mut rpc) = control(&program, &temp_ws, &owner).await;
    assert!(
        rpc.request(
            "thread/read",
            json!({"threadId":id,"includeTurns":false}),
            false
        )
        .await
        .is_err()
    );
    stop(c, rpc).await;
    session_deletion::remove_roots(&catalog, &member).unwrap();
    assert!(!owner.exists());
    let (c, mut rpc) = control(&program, &temp_ws, &neighbor).await;
    assert_eq!(
        rpc.request(
            "thread/read",
            json!({"threadId":other,"includeTurns":false}),
            false
        )
        .await
        .unwrap()["thread"]["id"],
        other
    );
    stop(c, rpc).await;
    assert_eq!(
        db.query_row(
            "SELECT state FROM collab_vendor_routes WHERE scope='neighbor'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "owned"
    );
}
