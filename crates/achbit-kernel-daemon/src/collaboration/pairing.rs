use super::*;
use axum::extract::ConnectInfo;
use sha2::{Digest, Sha256};

fn hash(secret: &str) -> String {
    format!("{:x}", Sha256::digest(secret.as_bytes()))
}
fn secret() -> R<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| Failure(e.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}
fn identity(db: &Connection, p: &str, m: &str, t: &str, a: &str) -> R<(Value, Value)> {
    let task = work::task(db, p, t)?;
    let attempt = work::current_attempt(&task)?;
    if task["memberId"] != m
        || attempt["id"] != a
        || !matches!(opt(attempt, "status"), Some("queued" | "running"))
        || task["cancelRequested"] == true
        || attempt["registration"]["launchMode"] != "manual"
        || !matches!(
            opt(&attempt["registration"], "kind"),
            Some("pi" | "dsh" | "codex")
        )
    {
        return fail("No eligible manual attempt at this address");
    }
    let member = enabled_member(db, p, m)?;
    if member["registrationId"] != attempt["registration"]["id"] || !work::ready(db, p, &task)? {
        return fail("Manual task binding or dependencies changed");
    }
    if let Some(sender) = opt(&task, "requestedBy") {
        if !entities::may_delegate(&enabled_member(db, p, sender)?, &member) {
            return fail("Task delegation revoked");
        }
    }
    Ok((task.clone(), attempt.clone()))
}
pub(super) fn manage(db: &Connection, p: &str, v: &Value) -> R<Value> {
    if v["action"] == "pairing.revoke" {
        let id = id(v, "pairingId")?;
        let (revoked, member, task, attempt) = db
            .query_row(
                "SELECT revoked,member,task,attempt FROM collab_pairings WHERE project=? AND id=?",
                params![p, id],
                |r| {
                    Ok((
                        r.get::<_, bool>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| Failure("Unknown pairing".into()))?;
        if revoked {
            return Ok(json!({"pairingId":id,"revoked":true}));
        }
        db.execute(
            "UPDATE collab_pairings SET revoked=1 WHERE project=? AND id=?",
            params![p, id],
        )?;
        append(
            db,
            p,
            "pairing.revoked",
            Some(&member),
            Some(&task),
            Some(&attempt),
            &json!({"pairingId":id}),
        )?;
        return Ok(json!({"pairingId":id,"revoked":true}));
    }
    let m = id(v, "memberId")?;
    let t = id(v, "taskId")?;
    let a = id(v, "attemptId")?;
    identity(db, p, m, t, a)?;
    let code = secret()?;
    let pair = random_id(db)?;
    let until: i64 = db.query_row("SELECT unixepoch()+300", [], |row| row.get(0))?;
    db.execute(
        "UPDATE collab_pairings SET revoked=1 WHERE project=? AND attempt=? AND revoked=0",
        params![p, a],
    )?;
    db.execute("INSERT INTO collab_pairings(id,project,member,task,attempt,code_hash,code_expires) VALUES(?,?,?,?,?,?,?)",params![pair,p,m,t,a,hash(&code),until])?;
    append(
        db,
        p,
        "pairing.issued",
        Some(m),
        Some(t),
        Some(a),
        &json!({"pairingId":pair,"expiresAt":until}),
    )?;
    Ok(
        json!({"code":code,"pairingId":pair,"expiresAt":until,"projectId":p,"memberId":m,"taskId":t,"attemptId":a}),
    )
}
fn redeem(db: &Connection, v: &Value) -> R<Value> {
    let p = id(v, "projectId")?;
    let m = id(v, "memberId")?;
    let t = id(v, "taskId")?;
    let a = id(v, "attemptId")?;
    let key = hash(req(v, "code")?);
    let pair:Option<String>=db.query_row("SELECT id FROM collab_pairings WHERE code_hash=? AND project=? AND member=? AND task=? AND attempt=?
        AND code_expires>unixepoch() AND token_hash IS NULL AND revoked=0",params![key,p,m,t,a],|row|row.get(0)).optional()?;
    let Some(pair) = pair else {
        return fail("Pairing code expired, redeemed, revoked or does not match this address");
    };
    let (task, attempt) = identity(db, p, m, t, a)?;
    let assignment = work::assignment(&task, &attempt)?;
    let occupied:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_tasks WHERE project=? AND member=? AND id!=? AND status='running')",params![p,m,t],|row|row.get(0))?;
    if occupied {
        return fail("Member is already running another task");
    }
    let token = secret()?;
    let until: i64 = db.query_row("SELECT unixepoch()+3600", [], |row| row.get(0))?;
    db.execute(
        "UPDATE collab_pairings SET token_hash=?,token_expires=? WHERE id=?",
        params![hash(&token), until, pair],
    )?;
    if attempt["status"] == "queued" {
        work::set_status(
            db,
            p,
            &task,
            attempt,
            "running",
            &json!({"source":"manual.paired"}),
        )?;
    }
    append(
        db,
        p,
        "pairing.redeemed",
        Some(m),
        Some(t),
        Some(a),
        &json!({"pairingId":pair,"expiresAt":until}),
    )?;
    Ok(
        json!({"memberToken":token,"expiresAt":until,"task":assignment,"projectId":p,"memberId":m,"taskId":t,"attemptId":a}),
    )
}
pub(super) fn command(db: &Connection, v: &Value, bearer: Option<&str>) -> R<Value> {
    let action = req(v, "action")?;
    if action == "pairing.redeem" {
        return redeem(db, v);
    }
    let key = hash(bearer.ok_or_else(|| Failure("Member credential required".into()))?);
    let binding = db
        .query_row(
            "SELECT project,member,task,attempt FROM collab_pairings
        WHERE token_hash=? AND token_expires>unixepoch() AND revoked=0",
            [key],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((p, m, t, a)) = binding else {
        return fail("Member credential expired or revoked");
    };
    for (field, expected) in [
        ("projectId", &p),
        ("memberId", &m),
        ("taskId", &t),
        ("attemptId", &a),
    ] {
        // memberId in task.create names a target, not the acting member.
        if field == "memberId" && action == "task.create" {
            continue;
        }
        if v.get(field)
            .is_some_and(|actual| actual.as_str() != Some(expected))
        {
            return fail("Command conflicts with the pairing identity");
        }
    }
    if action == "task.finish" {
        let outcome = req(v, "outcome")?;
        let result = req(v, "result")?;
        let existing = work::task(db, &p, &t)?;
        let current = work::current_attempt(&existing)?;
        if current["id"] == a
            && current["status"] == outcome
            && opt(current, "result") == Some(result)
        {
            return Ok(json!({"taskId":t,"attemptId":a,"status":outcome}));
        }
        let (task, attempt) = identity(db, &p, &m, &t, &a)?;
        work::settle(db, &p, &task, attempt, outcome, result)?;
        return Ok(json!({"taskId":t,"attemptId":a,"status":outcome}));
    }
    identity(db, &p, &m, &t, &a)?;
    match action {
        "member.contacts" | "message.send" | "message.recv" | "message.ack" | "task.create" => {
            mail::external_command(db, &p, &m, &a, v)
        }
        _ => fail("Unsupported paired member operation"),
    }
}
pub(crate) async fn paired_command(
    State(state): State<HostState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(v): Json<Value>,
) -> Json<ApiResponse> {
    if !peer.ip().is_loopback() {
        return ApiResponse::error(
            "collaboration_pairing_rejected",
            "Local connection required",
        );
    }
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .map(str::to_owned);
    let (c, s) = {
        let mut gui = match state.gui.lock() {
            Ok(guard) => guard,
            Err(_) => return ApiResponse::error("collaboration_store", "Host catalog unavailable"),
        };
        if v["action"] == "task.create" {
            if let Some(bearer) = token.as_deref() {
                if let Err(error)=super::prepare_routed_workdir(&mut gui,"SELECT t.data->>'$.ownerSessionId' FROM collab_pairings p JOIN collab_tasks t ON t.project=p.project AND t.id=p.task WHERE p.token_hash=? AND p.revoked=0 AND p.token_expires>unixepoch()",[hash(bearer)]) {
                    return ApiResponse::error("collaboration_workdir",error);
                }
            }
        }
        (
            gui.paths.catalog_store_path.clone(),
            gui.paths.session_store_path.clone(),
        )
    };
    match tokio::task::spawn_blocking(move || {
        transaction(&c, &s, |db| command(db, &v, token.as_deref()))
    })
    .await
    {
        Ok(Ok(value)) => ApiResponse::ok(value),
        Ok(Err(e)) => ApiResponse::error("collaboration_pairing_rejected", e.to_string()),
        Err(e) => ApiResponse::error("collaboration_store", e.to_string()),
    }
}

pub(super) fn reconcile(db: &Connection, project: &str) -> R<()> {
    let mut st=db.prepare(
        "SELECT t.id FROM collab_tasks t JOIN collab_attempts a ON a.project=t.project AND a.task=t.id
         WHERE t.project=? AND t.status='running' AND a.status='running'
         AND json_extract(a.data,'$.registration.launchMode')='manual'
         AND (json_extract(t.data,'$.cancelRequested') IS 1 OR NOT EXISTS (
             SELECT 1 FROM collab_pairings b WHERE b.project=a.project AND b.attempt=a.id AND b.revoked=0
             AND ((b.token_hash IS NULL AND b.code_expires>unixepoch()) OR b.token_expires>unixepoch())))")?;
    let tasks = st
        .query_map([project], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for id in tasks {
        let t = work::task(db, project, &id)?;
        let a = work::current_attempt(&t)?.clone();
        let outcome = if t["cancelRequested"] == true {
            "cancelled"
        } else {
            "failed"
        };
        work::settle(
            db,
            project,
            &t,
            a,
            outcome,
            "Local pairing ended without a terminal report from the user-owned CLI",
        )?;
    }
    Ok(())
}
