//! Debug Host adapter: passively read the exact Pi history bound to this attempt.
use super::{Kind, Page};
use crate::external_agent::{protocol::Wire, registration_storage_key, session_home};
use achbit_kernel_runtime::workspace_sandbox::windows::codex_probe::run_pi_history;
use serde_json::{Value, json};
use std::{
    fs::OpenOptions,
    io::Read,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{
    io::{BufReader, split},
    sync::Semaphore,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, GetFileInformationByHandle,
};

const CAP: u64 = 8 * 1024 * 1024;

fn component(name: &str) -> bool {
    (1..=180).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        && !name.starts_with('.')
}

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("history_{key}_missing"))
}

fn snapshot(
    runtime: &Path,
    command: &Value,
    attempt: &Value,
) -> Result<(Vec<u8>, PathBuf, String), String> {
    let src = &attempt["historySource"];
    let reg = &attempt["registration"];
    if src["kind"] != "official"
        || src["driver"] != "pi"
        || reg["kind"] != "pi"
        || command["attemptId"] != attempt["id"]
        || command["scopeSessionId"].as_str().is_none()
    {
        return Err("history_platform_unsupported".into());
    }
    let expected = text(src, "sessionId")?;
    let filename = text(src, "file")?;
    if !component(filename) || !filename.ends_with(".jsonl") {
        return Err("history_file_invalid".into());
    }
    let root = runtime
        .canonicalize()
        .map_err(|_| "history_runtime_missing")?;
    let owner = text(command, "scopeSessionId")?;
    let member = text(command, "memberId")?;
    let storage = registration_storage_key(reg)?;
    let mut dirs = vec![root.join("external-agent-sessions")];
    dirs.push(dirs.last().unwrap().join(session_home::digest(owner)));
    dirs.push(dirs.last().unwrap().join(session_home::digest(member)));
    dirs.push(dirs.last().unwrap().join(session_home::digest(&storage)));
    dirs.push(dirs.last().unwrap().join("pi-sessions"));
    dirs.push(
        dirs.last()
            .unwrap()
            .join(session_home::digest(text(attempt, "id")?)),
    );
    let _pins = dirs
        .iter()
        .map(|dir| {
            crate::windows_publish::pin_directory(dir)
                .map_err(|_| "history_scope_missing_or_remapped")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let path = dirs.last().unwrap().join(filename);
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)
        .map_err(|_| "history_file_missing_or_busy")?;
    let meta = file.metadata().map_err(|_| "history_file_metadata")?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || !meta.is_file()
        || info.nNumberOfLinks != 1
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || meta.len() > CAP
    {
        return Err("history_source_not_private_or_too_large".into());
    }
    let mut bytes = Vec::new();
    file.take(CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "history_file_read")?;
    if bytes.len() as u64 != meta.len() || bytes.last() != Some(&b'\n') {
        return Err("history_source_changed_or_incomplete".into());
    }
    let header: Value =
        serde_json::from_slice(bytes.split(|b| *b == b'\n').next().unwrap_or_default())
            .map_err(|_| "history_source_header_invalid")?;
    if header["type"] != "session" || header["id"] != expected {
        return Err("history_session_mismatch".into());
    }
    let workspace = Path::new(text(&attempt["workspaceSnapshot"], "cwd")?)
        .canonicalize()
        .map_err(|_| "history_workspace_missing")?;
    let original = text(&header, "cwd")?;
    let visible = achbit_kernel_runtime::file_access::process_visible_path(&workspace);
    if !workspace.is_dir()
        || !visible
            .to_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(original))
    {
        return Err("history_workspace_mismatch".into());
    }
    Ok((bytes, workspace, expected.to_owned()))
}

/// Reconstruct public history from the current leaf, not the compacted model
/// context or all append-order entries. The bounded RPC result is a snapshot.
fn pi_active_messages(raw: &Value) -> Result<Value, String> {
    let entries = raw["entries"].as_array().ok_or("history_invalid_entries")?;
    let mut nodes = std::collections::HashMap::with_capacity(entries.len());
    for (offset, entry) in entries.iter().enumerate() {
        let id = text(entry, "id")?;
        if nodes.insert(id, (offset, entry)).is_some() {
            return Err("history_duplicate_entry_id".into());
        }
    }
    if entries.is_empty() && raw.get("leafId").is_some_and(Value::is_null) {
        return Ok(json!([]));
    }
    let mut leaf = text(raw, "leafId")?;
    let mut messages = Vec::new();
    let mut upper = entries.len();
    loop {
        let (offset, item) = nodes.get(leaf).ok_or("history_leaf_or_parent_missing")?;
        // Pi appends parents before children; require strict progress and reject
        // cycles/forward pointers without another unbounded traversal.
        if *offset >= upper {
            return Err("history_invalid_branch_order".into());
        }
        upper = *offset;
        if item["type"] == "message" {
            let message = item
                .get("message")
                .filter(|m| m.is_object())
                .ok_or("history_invalid_entry_message")?;
            messages.push(message.clone());
        }
        match item.get("parentId") {
            Some(Value::Null) => break,
            Some(Value::String(parent)) if !parent.is_empty() => leaf = parent,
            _ => return Err("history_parent_id_invalid".into()),
        }
    }
    messages.reverse();
    Ok(Value::Array(messages))
}

pub(super) async fn read(catalog: &Path, command: &Value, attempt: &Value) -> Result<Page, String> {
    let reg = &attempt["registration"];
    let driver = reg["kind"].as_str().ok_or("history_registration_missing")?;
    if reg["kind"] != attempt["historySource"]["driver"] {
        return Err("history_driver_mismatch".into());
    }
    if !matches!(driver, "pi" | "dsh") {
        return Err("history_platform_unsupported".into());
    }
    let dsh = driver == "dsh";
    static READERS: OnceLock<Arc<Semaphore>> = OnceLock::new();
    let slots = READERS.get_or_init(|| Arc::new(Semaphore::new(4))).clone();
    let permit = tokio::time::timeout(Duration::from_secs(3), slots.acquire_owned())
        .await
        .map_err(|_| "history_reader_busy")?
        .map_err(|_| "history_reader_unavailable")?;
    let runtime = catalog
        .parent()
        .ok_or("history_runtime_missing")?
        .to_owned();
    let command = command.clone();
    let attempt = attempt.clone();
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        // Keep admission until the blocking owner has reaped the child, even
        // if the originating HTTP read has already been cancelled.
        let _permit = permit;
        if dsh {
            return super::windows_dsh::read(&runtime, &command, &attempt, &handle);
        }
        let registered = Path::new(text(&attempt["registration"], "executable")?);
        let resolved = crate::external_agent::windows_cli::command(Kind::Pi, registered)
            .map_err(|_| "history_pi_installation_unavailable")?;
        let mut args = resolved.get_args();
        let entry = args.next().map(PathBuf::from).ok_or("history_pi_package_required")?;
        if args.next().is_some() {
            return Err("history_pi_package_required".into());
        }
        let node = PathBuf::from(resolved.get_program());
        let (snapshot, workspace, expected) = snapshot(&runtime, &command, &attempt)?;
        let scratch = tempfile::tempdir().map_err(|_| "history_scratch_unavailable")?;
        let mut page = Page::default();
        let out = &mut page;
        run_pi_history(
            &node,
            &entry,
            &snapshot,
            &workspace,
            scratch.path(),
            handle,
            |stream| async move {
                let (input, output) = split(stream);
                let mut wire = Wire::new(Kind::Pi, BufReader::new(input), output);
                wire.read_limit = 16 * 1024 * 1024;
                wire.initialize().await?;
                if wire.request("get_state", json!({}), false).await?["sessionId"] != expected {
                    return Err("history_session_mismatch".into());
                }
                let result = wire.request("get_entries", json!({}), false).await?;
                out.pi(&pi_active_messages(&result)?)?;
                Ok(())
            },
        )?;
        Ok(page)
    })
    .await
    .map_err(|_| "history_reader_task_failed")?
}

#[cfg(test)]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires installed official Pi and temporary SDK fixtures"]
async fn windows_scoped_attempt_read_with_official_pi() {
    use crate::collaboration::{self, activity::bind_history, tests::Store};
    use rusqlite::Connection;
    let manifest = PathBuf::from(std::env::var_os("ACHBIT_TEST_PI_HISTORY_MANIFEST").unwrap());
    let work = manifest.parent().unwrap().join("project");
    let files: Vec<Value> = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    let entry = PathBuf::from(std::env::var_os("ACHBIT_TEST_PI_HISTORY_ENTRY").unwrap());
    let st = Store::new();
    Connection::open(&st.c)
        .unwrap()
        .execute(
            "UPDATE workspaces SET canonical_root=? WHERE workspace_id='w'",
            [work.to_str().unwrap()],
        )
        .unwrap();
    st.run_command(json!({"action":"registry.save","expectedRevision":0,"entity":{"id":"pi","kind":"pi","name":"Pi",
        "enabled":true,"executable":entry}}),false);
    st.fact(
        "a",
        1,
        "session.collaboration.updated",
        "",
        json!({"role":"planner"}),
    );
    st.run_command(
        json!({"action":"team.activate","projectId":"p","scopeSessionId":"a"}),
        false,
    );
    let mut jobs = Vec::new();
    assert!((2..=3).contains(&files.len()));
    for (i, who) in ["worker", "neighbor", "compacted"]
        .into_iter()
        .take(files.len())
        .enumerate()
    {
        st.run_command(json!({"action":"member.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,"entity":{"id":who,"name":who,"registrationId":"pi","managerId":"coordinator-a","enabled":true}}),false);
        st.run_command(json!({"action":"task.create","projectId":"p","requestId":format!("read-{i}"),"memberId":who,"scopeSessionId":"a","title":"owned test"}),false);
        let job = collaboration::claimed_external(&st.c, &st.s)
            .unwrap()
            .unwrap();
        assert_eq!(job.owner_session.as_deref(), Some("a"));
        let home =
            session_home::private_home(st.c.parent().unwrap(), "a", who, &job.storage_key).unwrap();
        let dir = home
            .join("pi-sessions")
            .join(session_home::digest(&job.attempt_id));
        std::fs::create_dir_all(&dir).unwrap();
        let source = PathBuf::from(files[i]["file"].as_str().unwrap());
        assert!(source.starts_with(manifest.parent().unwrap()));
        let name = source.file_name().unwrap().to_str().unwrap();
        let orig = std::fs::read(&source).unwrap();
        let target = dir.join(name);
        std::fs::write(&target, &orig).unwrap();
        bind_history(
            &st.c,
            &st.s,
            &job,
            &json!({"kind":"official","driver":"pi","file":name,"sessionId":files[i]["id"]}),
        )
        .unwrap();
        collaboration::finish_external(&st.c, &st.s, &job, "succeeded", "offline fixture").unwrap();
        jobs.push((job, target, orig));
    }
    let make = |i: usize| {
        let job = &jobs[i].0;
        json!({"action":"attempt.read","projectId":"p","scopeSessionId":"a","memberId":job.member_id,
        "taskId":job.task_id,"attemptId":job.attempt_id})
    };
    async fn get(st: &Store, cmd: Value) -> Value {
        let mut row = st.run_command(cmd.clone(), false);
        super::enrich(&st.c, &cmd, &mut row, None).await.unwrap();
        row
    }
    let cmd = make(0);
    let page = get(&st, cmd.clone()).await;
    let active = page["activity"].as_array().unwrap();
    assert_eq!(active.len(), 100, "{}", page["attempt"]["historySource"]);
    assert!(
        active
            .iter()
            .all(|r| r["text"].as_str().unwrap().contains("bound-blue"))
    );
    assert_eq!(page["nextBeforeActivitySequence"], 25);
    let mut before = cmd.clone();
    before["beforeActivitySequence"] = page["nextBeforeActivitySequence"].clone();
    let older = get(&st, before).await;
    assert_eq!(older["activity"].as_array().unwrap().len(), 24);
    assert_eq!(
        page["activityCursor"],
        get(&st, cmd.clone()).await["activityCursor"]
    );
    let adjacent = get(&st, make(1)).await;
    assert_eq!(adjacent["activity"].as_array().unwrap().len(), 2);
    assert!(
        adjacent["activity"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["text"].as_str().unwrap().contains("neighbor-red"))
    );
    for (key, value) in [
        ("scopeSessionId", "b"),
        ("projectId", "other"),
        ("memberId", "neighbor"),
    ] {
        let mut foreign = cmd.clone();
        foreign[key] = json!(value);
        assert!(st.command_is_rejected(foreign), "{key}");
    }
    for (_, path, original) in &jobs {
        assert_eq!(std::fs::read(path).unwrap(), *original);
    }
    if files.len() == 3 {
        let compact = make(2);
        let page = get(&st, compact.clone()).await;
        let rows = page["activity"].as_array().unwrap();
        let plain = rows
            .iter()
            .filter_map(|r| r["text"].as_str())
            .collect::<Vec<_>>();
        assert!(
            plain.contains(&"EARLY-PUBLIC-REPLY") && plain.contains(&"CURRENT-FINAL-REPLY"),
            "{page}"
        );
        assert!(
            plain
                .iter()
                .all(|p| !p.contains("ABANDONED-LEAF") && !p.contains("SYNTHETIC-COMPRESSED"))
        );
        let tools = rows
            .iter()
            .filter(|r| r["kind"] == "tool")
            .collect::<Vec<_>>();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0]["itemId"], tools[1]["itemId"]);
        let mut tool = compact.clone();
        tool["action"] = json!("attempt.tool.read");
        tool["itemId"] = tools[1]["itemId"].clone();
        tool["part"] = json!("output");
        let output = get(&st, tool).await;
        assert_eq!(output["available"], true, "{output}");
        assert_eq!(output["text"], "EARLY-PUBLIC-TOOL-RESULT");
        assert_eq!(
            get(&st, compact).await["activityCursor"],
            page["activityCursor"]
        );
        assert_eq!(std::fs::read(&jobs[2].1).unwrap(), jobs[2].2);
        println!(
            "official Pi compacted branch: early tool call and public output recovered, final visible, alternate leaf excluded"
        );
    }
    // Replacing the selected on-disk artifact with a different ordinary
    // session must not return that session's data under this attempt.
    std::fs::write(&jobs[0].1, &jobs[1].2).unwrap();
    let stale = get(&st, cmd).await;
    assert_eq!(
        stale["attempt"]["historySource"]["detail"],
        "history_session_mismatch"
    );
    assert!(stale["activity"].as_array().unwrap().is_empty());
}
