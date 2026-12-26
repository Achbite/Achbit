//! A human's private conversation with a registered program. No coordinator,
//! assignment, Session run, or review receipt is created for a direct turn.
use super::*;
use parking_lot::Mutex;
use std::{collections::HashMap, sync::Arc};

pub(crate) const SCHEMA: &str = include_str!("../../../../contracts/agent-runtime/direct-chat.sql");
#[derive(Default)]
struct Running {
    closing: bool,
    cleanup_failed: bool,
    turns: HashMap<String, watch::Sender<bool>>,
}

#[derive(Default, Clone)]
pub(crate) struct DirectChats(Arc<Mutex<Running>>);

struct Lease {
    chats: DirectChats,
    turn: String,
    cancel: watch::Receiver<bool>,
    unconfirmed: bool,
}
impl Drop for Lease {
    fn drop(&mut self) {
        let mut live = self.chats.0.lock();
        live.cleanup_failed |= self.unconfirmed;
        live.turns.remove(&self.turn);
    }
}

impl DirectChats {
    pub(crate) fn active(&self) -> bool {
        !self.0.lock().turns.is_empty()
    }

    pub(crate) async fn shutdown(&self) -> bool {
        {
            let mut live = self.0.lock();
            live.closing = true;
            for tx in live.turns.values() {
                tx.send_replace(true);
            }
        }
        tokio::time::timeout(Duration::from_secs(10), async {
            while self.active() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .is_ok()
            && !self.0.lock().cleanup_failed
    }

    fn claim(&self, turn: String) -> R<Lease> {
        let mut live = self.0.lock();
        if live.closing {
            return fail("Host is shutting down");
        }
        let (tx, cancel) = watch::channel(false);
        live.turns.insert(turn.clone(), tx);
        Ok(Lease {
            chats: self.clone(),
            turn,
            cancel,
            unconfirmed: false,
        })
    }
}

type Paths = (PathBuf, PathBuf);
struct Work {
    lease: Lease,
    job: ExternalJob,
}
#[derive(Default)]
struct Receipt {
    value: Value,
    start: Option<Work>,
    stop: Option<watch::Sender<bool>>,
}

// Retain the handler even if the original client loses its HTTP connection.
pub(super) async fn handle(chats: DirectChats, paths: Paths, cmd: Value) -> Json<ApiResponse> {
    match tokio::spawn(command(chats, paths, cmd)).await {
        Ok(Ok(value)) => ApiResponse::ok(value),
        Ok(Err(error)) => ApiResponse::error("collaboration_command_rejected", error.to_string()),
        Err(error) => ApiResponse::error("collaboration_store", error.to_string()),
    }
}

async fn command(chats: DirectChats, paths: Paths, cmd: Value) -> R<Value> {
    let (c, s) = paths.clone();
    let receipt =
        tokio::task::spawn_blocking(move || transaction(&c, &s, |db| prepare(db, &chats, &cmd)))
            .await
            .map_err(|e| Failure(e.to_string()))??;
    if let Some(stop) = receipt.stop {
        stop.send_replace(true);
    }
    if let Some(work) = receipt.start {
        tokio::spawn(execute(paths, work));
    }
    Ok(receipt.value)
}

async fn execute((c, s): Paths, mut work: Work) {
    // Once launch can occur, both process cleanup and the terminal write
    // must be confirmed before shutdown can acknowledge complete cleanup.
    work.lease.unconfirmed = true;
    let mut released = true;
    let outcome = if *work.lease.cancel.borrow() {
        Err("external_agent_cancelled".into())
    } else {
        crate::external_agent::direct_once(
            &work.job,
            &c,
            &s,
            work.lease.cancel.clone(),
            &mut released,
        )
        .await
    };
    let result = tokio::task::spawn_blocking(move || {
        let mut lease = work.lease;
        let result = transaction(&c, &s, |db| settle(db, &lease.turn, outcome, released));
        lease.unconfirmed = !released || result.is_err();
        result
    })
    .await;
    if !matches!(result, Ok(Ok(()))) {
        eprintln!("Direct turn settlement failed: {result:?}");
    }
}

fn settle(db: &Connection, turn: &str, outcome: Result<String, String>, released: bool) -> R<()> {
    let (status, answer, error) = match outcome {
        Ok(answer) => ("completed", Some(answer), None),
        Err(reason) if reason == "external_agent_cancelled" => ("cancelled", None, Some(reason)),
        Err(reason) => ("failed", None, Some(reason)),
    };
    if db.execute(
        "UPDATE direct_chat_turns SET status=?,answer=?,error=?,released=?
        WHERE turn_id=? AND status IN ('running','stopping')",
        params![status, answer, error, released, turn],
    )? != 1
    {
        return fail("Direct turn is no longer pending");
    }
    Ok(())
}

fn fields(cmd: &Value, permitted: &[&str]) -> R<()> {
    if cmd.as_object().is_some_and(|o| {
        o.keys()
            .all(|k| k == "action" || permitted.contains(&k.as_str()))
    }) {
        Ok(())
    } else {
        fail("Unexpected direct chat field")
    }
}

fn executor(db: &Connection, key: &str) -> R<Value> {
    let entry = registration(db, key)?;
    if !available(&entry) {
        return fail(
            "Direct chat requires a verified, enabled, offline managed one-shot program on Linux",
        );
    }
    Ok(entry)
}

pub(super) fn available(entry: &Value) -> bool {
    let probe = &entry["probe"];
    cfg!(target_os = "linux")
        && entry["enabled"] == true
        && entry["pendingRemoval"] != true
        && entry["kind"] == "custom"
        && entry["launchMode"] == "managed"
        && entry["transport"] == "oneshot-stdio"
        && entry["networkAccess"] == false
        && entry["scopeSessionId"].is_null()
        && opt(entry, "instanceId").is_some()
        && probe["status"] == "verified"
        && probe["revision"] == entry["revision"]
        && probe["details"]["available"] == true
        && probe["details"]["protocol"] == "oneshot-stdio"
        && probe["details"]["executable"] == entry["executable"]
}

// The original project ID is provenance. Only the current catalog placement authorizes new input.
const SUMMARY: &str = "SELECT json_object('sessionId',d.session_id,'projectId',d.project,'registrationId',d.registration,
    'registrationRevision',d.revision,'memberId',d.member,'name',d.name,'title',s.title,
    'detached',json(CASE WHEN s.project_id IS NULL THEN 'true' ELSE 'false' END))
    FROM direct_chat_sessions d JOIN session_catalog s ON s.session_id=d.session_id";

fn summary(db: &Connection, session: &str) -> R<Value> {
    read_json(db, &format!("{SUMMARY} WHERE d.session_id=?"), [session])?
        .ok_or_else(|| Failure("Unknown direct conversation".into()))
}

fn create(db: &Connection, cmd: &Value) -> R<Value> {
    fields(
        cmd,
        &[
            "projectId",
            "registrationId",
            "requestId",
            "title",
            "nativeSandbox",
        ],
    )?;
    if cmd["nativeSandbox"] != "none" {
        return fail("Confirm that the program has no native sandbox");
    }
    let project = id(cmd, "projectId")?;
    let key = id(cmd, "registrationId")?;
    let request = id(cmd, "requestId")?;
    let title = cmd.get("title").map(|_| req(cmd, "title")).transpose()?;
    let previous=db.query_row("SELECT session_id,registration,requested_title FROM direct_chat_sessions WHERE project=? AND create_request=?",
        params![project,request],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,Option<String>>(2)?))).optional()?;
    if let Some((session, previous_key, previous_title)) = previous {
        if previous_key != key || previous_title.as_deref() != title {
            return fail("Direct creation request conflict");
        }
        return summary(db, &session);
    }
    let entry = executor(db, key)?;
    let name = req(&entry, "name")?;
    let label = title.unwrap_or(name);
    crate::conversation_catalog::validate_title(label).map_err(Failure)?;
    let scope = scope_domain::workspace(db, project, None)?;
    let root = required_text(&scope, "cwd")?;
    let session = format!("direct-{}", random_id(db)?);
    let member = random_id(db)?;
    db.execute("INSERT INTO session_catalog(session_id,title,project_id,workspace_bindings_json,profile_id,created_at,updated_at)
        VALUES(?1,?2,?3,?4,NULL,strftime('%Y-%m-%dT%H:%M:%fZ','now'),strftime('%Y-%m-%dT%H:%M:%fZ','now'))",
        params![session,label,project,scope["bindings"].to_string()])?;
    db.execute("INSERT INTO direct_chat_sessions(session_id,project,create_request,requested_title,registration,instance,revision,member,name,workspace)
        VALUES(?,?,?,?,?,?,?,?,?,?)",params![session,project,request,title,key,id(&entry,"instanceId")?,entry["revision"].as_i64(),member,name,root])?;
    summary(db, &session)
}

fn prepare(db: &Connection, chats: &DirectChats, cmd: &Value) -> R<Receipt> {
    let action = req(cmd, "action")?;
    let mut receipt = Receipt::default();
    if action == "direct.create" {
        receipt.value = create(db, cmd)?;
        return Ok(receipt);
    }
    if action == "direct.read" {
        if cmd.get("sessionId").is_some() {
            fields(cmd, &["sessionId", "beforeTurnId"])?;
        } else {
            let rows = if cmd.get("detached").is_some() {
                fields(cmd, &["detached"])?;
                if cmd["detached"] != true {
                    return fail("Detached history requires detached=true");
                }
                json_rows(
                    db,
                    &format!("{SUMMARY} WHERE s.project_id IS NULL ORDER BY s.updated_at DESC,d.session_id"),
                    [],
                )?
            } else {
                fields(cmd, &["projectId"])?;
                json_rows(
                    db,
                    &format!("{SUMMARY} WHERE s.project_id=?1 AND d.project=?1 ORDER BY s.updated_at DESC,d.session_id"),
                    [id(cmd, "projectId")?],
                )?
            };
            receipt.value = json!({"sessions":rows});
            return Ok(receipt);
        }
    }
    let session = id(cmd, "sessionId")?;
    let mut data = summary(db, session)?;
    // A prior Host may have exited between delivery and settlement. Never replay
    // its input. The sole Host writer owns this catalog and its live leases.
    if let Some(turn)=db.query_row("SELECT turn_id FROM direct_chat_turns WHERE session_id=? AND status IN ('running','stopping')",[session],|row|row.get::<_,String>(0)).optional()?{
        if !chats.0.lock().turns.contains_key(&turn) {
            db.execute("UPDATE direct_chat_turns SET status='unknown' WHERE turn_id=?",[turn])?;
        }
    }
    if action == "direct.read" {
        let before = if cmd.get("beforeTurnId").is_some() {
            db.query_row(
                "SELECT sequence FROM direct_chat_turns WHERE session_id=? AND turn_id=?",
                params![session, id(cmd, "beforeTurnId")?],
                |r| r.get::<_, i64>(0),
            )?
        } else {
            i64::MAX
        };
        let mut turns=json_rows(db,"SELECT json_object('turnId',turn_id,'requestId',request,'text',input,'status',status,'answer',answer,'error',error,
            'released',json(CASE released WHEN 1 THEN 'true' WHEN 0 THEN 'false' ELSE 'null' END))
            FROM direct_chat_turns WHERE session_id=? AND sequence<? ORDER BY sequence DESC LIMIT 21",params![session,before])?;
        data["hasEarlier"] = json!(turns.len() > 20);
        turns.truncate(20);
        turns.reverse();
        data["turns"] = json!(turns);
        receipt.value = data;
        return Ok(receipt);
    }
    let request = id(cmd, "requestId")?;
    let turn = match action {
        "direct.send" => {
            fields(cmd, &["sessionId", "requestId", "text"])?;
            let text = req(cmd, "text")?;
            let existing = db
                .query_row(
                    "SELECT turn_id,input FROM direct_chat_turns WHERE session_id=? AND request=?",
                    params![session, request],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?;
            if let Some((turn, prior)) = existing {
                if prior != text {
                    return fail("Direct input request conflict");
                }
                turn
            } else {
                let work = start(db, chats, &data, request, text)?;
                let turn = work.lease.turn.clone();
                receipt.start = Some(work);
                turn
            }
        }
        "direct.stop" => {
            fields(cmd, &["sessionId", "turnId", "requestId"])?;
            let turn = id(cmd, "turnId")?;
            let (state,old)=db.query_row("SELECT status,stop_request FROM direct_chat_turns WHERE session_id=? AND turn_id=?",params![session,turn],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?))).optional()?.ok_or_else(||Failure("Unknown direct turn".into()))?;
            if old.as_deref() != Some(request) {
                if state != "running" {
                    return fail("Direct turn is no longer running");
                }
                db.execute(
                    "UPDATE direct_chat_turns SET stop_request=?,status='stopping' WHERE turn_id=?",
                    params![request, turn],
                )?;
                receipt.stop = Some(
                    chats
                        .0
                        .lock()
                        .turns
                        .get(turn)
                        .cloned()
                        .ok_or_else(|| Failure("Direct process unavailable".into()))?,
                );
            }
            turn.to_owned()
        }
        _ => return fail("Unknown direct command"),
    };
    receipt.value=read_json(db,"SELECT json_object('sessionId',session_id,'turnId',turn_id,'status',status) FROM direct_chat_turns WHERE session_id=? AND turn_id=?",params![session,turn])?.ok_or_else(||Failure("Missing direct turn receipt".into()))?;
    Ok(receipt)
}

fn start(db: &Connection, chats: &DirectChats, data: &Value, request: &str, text: &str) -> R<Work> {
    if data["detached"] != false {
        return fail("The project was removed. This direct conversation is read-only.");
    }
    let session = id(data, "sessionId")?;
    let project = id(data, "projectId")?;
    let key = id(data, "registrationId")?;
    let entry = executor(db, key)?;
    let workspace = scope_domain::workspace(db, project, None)?;
    let root = required_text(&workspace, "cwd")?;
    if !db.query_row("SELECT EXISTS(SELECT 1 FROM direct_chat_sessions d JOIN session_catalog s USING(session_id)
        WHERE d.session_id=? AND d.project=s.project_id AND d.instance=? AND d.revision=? AND d.workspace=?
        AND s.workspace_bindings_json=?)",
        params![session,id(&entry,"instanceId")?,entry["revision"].as_i64(),root,workspace["bindings"].to_string()],|r|r.get::<_,bool>(0))?{
        return fail("Workspace or registration changed. Create a new direct conversation.");
    }
    let turn = random_id(db)?;
    let lease = chats.claim(turn.clone())?;
    let job = ExternalJob {
        independent_report: false,
        inbox_wake: false,
        owner_session: None,
        project_id: project.into(),
        member_id: id(data, "memberId")?.into(),
        task_id: String::new(),
        attempt_id: turn.clone(),
        registration_id: key.into(),
        storage_key: crate::external_agent::registration_storage_key(&entry).map_err(Failure)?,
        #[cfg(unix)]
        account_profile: "managed".into(),
        kind: "custom".into(),
        provider_profile: None,
        expected_endpoint: None,
        official_subagents: None,
        transport: "oneshot-stdio".into(),
        args: serde_json::from_value(entry["args"].clone())?,
        timeout_ms: entry["timeoutMs"]
            .as_u64()
            .filter(|n| (1..=900000).contains(n))
            .ok_or_else(|| Failure("Invalid one-shot timeout".into()))?,
        executable: req(&entry, "executable")?.into(),
        model: String::new(),
        effort: String::new(),
        prompt: text.into(),
        workspace: root.into(),
        reference_paths: vec![],
        network_access: false,
        vendor_execution: false,
        revision: entry["revision"]
            .as_i64()
            .ok_or_else(|| Failure("Missing registration revision".into()))?,
    };
    if db.execute("INSERT INTO direct_chat_turns(session_id,turn_id,request,input,status) VALUES(?,?,?,?,'running')
        ON CONFLICT(session_id) WHERE status IN ('running','stopping') DO NOTHING",params![session,turn,request,text])?==0{
        return fail("Direct conversation already has a running turn");
    }
    db.execute("UPDATE session_catalog SET updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE session_id=?",[session])?;
    Ok(Work { lease, job })
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) mod tests;
