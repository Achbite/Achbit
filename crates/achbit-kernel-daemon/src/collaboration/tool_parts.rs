//! Tool details are accessed within their owning attempt. They never enter a bus event.
use super::*;
use regex::Regex;
use std::sync::LazyLock;

const PAGE: i64 = 8192;
pub(crate) struct ToolPart {
    pub item: String,
    pub part: &'static str,
    pub text: String,
    pub append: bool,
}

// Only semantic tool arguments and public tool results enter here. Drop private
// blocks and credential-bearing fields even when nested in a structured result.
fn hidden(key: &str) -> bool {
    let k = key.to_ascii_lowercase().replace(['-', '_'], "");
    matches!(
        k.as_str(),
        "authorization"
            | "proxyauthorization"
            | "cookie"
            | "setcookie"
            | "apikey"
            | "password"
            | "passwd"
            | "accesskey"
            | "accesskeyid"
            | "privatekey"
            | "clientsecret"
            | "apisecret"
            | "secret"
            | "secretaccesskey"
            | "token"
            | "accesstoken"
            | "refreshtoken"
            | "idtoken"
            | "bearertoken"
            | "sessiontoken"
            | "encryptedcontent"
            | "signature"
            | "thoughtsignature"
            | "reasoningcontent"
            | "thinking"
            | "thinkingblock"
            | "reasoning"
            | "providerreplay"
            | "orderedoutputblocks"
            | "systemprompt"
            | "base64"
            | "imagebase64"
    )
}
fn safe_text(s: &str) -> String {
    static BEARER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(Bearer|Basic)([ \t]+)[A-Za-z0-9._+/=~-]+").unwrap());
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(?:sk-(?:proj-)?[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{28,}|github_pat_[A-Za-z0-9_]{20,})").unwrap()
    });
    static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)((?:[a-z0-9]+[-_])*(?:api[-_]?key|access[-_]?token|password|client[-_]?secret|secret[-_]?key|private[-_]?key|authorization|set-cookie|cookie)["']?\s*[=:]\s*["']?)[^\s&,;}"']+"#).unwrap()
    });
    static PEM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----")
            .unwrap()
    });
    let basic = BEARER.replace_all(s, "${1}${2}[redacted]");
    let tokens = TOKEN.replace_all(&basic, "[redacted]");
    let values = ASSIGNMENT.replace_all(&tokens, "${1}[redacted]");
    PEM.replace_all(&values, "[redacted]")
        .replace('\0', "\\u0000")
}
fn display_value(v: &Value) -> Option<Value> {
    match v {
        Value::Object(map) => {
            if matches!(
                v["type"].as_str(),
                Some(
                    "thinking"
                        | "reasoning"
                        | "redacted_thinking"
                        | "image"
                        | "audio"
                        | "input_image"
                        | "input_audio"
                )
            ) || matches!(v["role"].as_str(), Some("system" | "developer"))
            {
                return None;
            }
            let data = map
                .iter()
                .filter_map(|(k, val)| {
                    let cleaned = if hidden(k) {
                        Value::String("[redacted]".into())
                    } else {
                        display_value(val)?
                    };
                    Some((k.clone(), cleaned))
                })
                .collect();
            Some(Value::Object(data))
        }
        Value::Array(arr) => Some(Value::Array(arr.iter().filter_map(display_value).collect())),
        Value::String(s) => Some(Value::String(safe_text(s))),
        other => Some(other.clone()),
    }
}
pub(crate) fn text(v: &Value) -> Option<String> {
    match display_value(v)? {
        Value::String(s) => Some(s),
        value => serde_json::to_string_pretty(&value).ok(),
    }
}
pub(super) fn write(db: &Connection, project: &str, attempt: &str, parts: &[ToolPart]) -> R<()> {
    for entry in parts {
        let args = params![project, attempt, entry.item, entry.part];
        let known: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM collab_execution_activity WHERE project=? AND attempt=?
            AND json_extract(data,'$.kind')='tool' AND json_extract(data,'$.itemId')=?)",
            params![project, attempt, entry.item],
            |r| r.get(0),
        )?;
        if !known {
            continue;
        }
        if !entry.append {
            db.execute("DELETE FROM collab_execution_tool_parts WHERE project=? AND attempt=? AND item=? AND part=?",args)?;
        } else if entry.text.is_empty() {
            continue;
        }
        let start:i64=db.query_row("SELECT coalesce((SELECT start+chars FROM collab_execution_tool_parts WHERE project=? AND attempt=? AND item=? AND part=? ORDER BY start DESC LIMIT 1),0)",args,|r|r.get(0))?;
        db.execute("INSERT INTO collab_execution_tool_parts(project,attempt,item,part,start,chars,body) VALUES(?,?,?,?,?,?,?)
        ON CONFLICT(project,attempt,item,part,start) DO UPDATE SET chars=excluded.chars,body=excluded.body",
            params![project,attempt,entry.item,entry.part,start,entry.text.chars().count() as i64,entry.text])?;
    }
    Ok(())
}

// Only these operation-specific argument fields belong in a collapsed member tool row.
pub(crate) fn preview_fields(label: &str) -> Option<(&'static str, &'static [&'static str])> {
    let label = label
        .strip_prefix("mcp__achbit-member__")
        .or_else(|| label.strip_prefix("mcp__achbit_member__"))
        .unwrap_or(label);
    match label {
        "commandExecution" | "bash" | "powershell" | "execute" | "exec_command"
        | "process.start" => Some(("commandPreview", &["command", "cmd"])),
        "read" | "fs.read" | "read_file" | "write" | "fs.write" | "write_file" | "edit"
        | "fs.edit" | "edit_file" | "fileChange" | "imageView" | "ls" | "list" | "fs.list"
        | "list_directory" => Some(("inputPreview", &["path", "file_path", "filePath"])),
        "glob" => Some(("inputPreview", &["pattern"])),
        "grep" | "find" | "search" | "fs.search" | "webSearch" | "web_search" => {
            Some(("inputPreview", &["query", "pattern"]))
        }
        _ => None,
    }
}

pub(crate) fn short_preview(value: &str) -> Option<String> {
    let safe = safe_text(value);
    let text = safe.trim();
    let first = text.lines().next()?;
    let mut chars = first.chars();
    let mut preview: String = chars.by_ref().take(180).collect();
    if chars.next().is_some() || text.len() > first.len() {
        preview.push('…');
    }
    Some(preview)
}

/// Only the scoped member reader requests previews. Full arguments and results stay paged.
pub(super) fn command_previews(
    db: &Connection,
    project: &str,
    attempt: &Value,
    activity: &mut [Value],
) -> R<()> {
    let native = attempt["registration"]["kind"] == "native";
    let mut calls = activity
        .iter_mut()
        .filter_map(|row| {
            if row["kind"] != "tool" {
                return None;
            }
            let fields = preview_fields(opt(row, "label")?)?;
            Some((row, fields))
        })
        .peekable();
    if calls.peek().is_none() {
        return Ok(());
    }
    let (sql, owner, run) = if native {
        let Some((session, run)) = opt(attempt, "sessionId").zip(opt(attempt, "runId")) else {
            return Ok(());
        };
        if !source::has_journal(db)? {
            return Ok(());
        }
        ("SELECT j.value FROM journal.session_events e, json_each(e.payload_json,
              CASE WHEN e.event_type='tool.requested' THEN '$.input' ELSE '$.record.input' END) j
          WHERE e.session_id=?2 AND e.run_id=?4 AND e.call_id=?3 AND e.event_type IN ('tool.requested','tool.completed')
          AND j.type='text' AND j.key IN (?5,?6,?7)
          AND EXISTS(SELECT 1 FROM collab_session_identity WHERE project_id=?1 AND session_id=?2)
          AND NOT EXISTS(SELECT 1 FROM journal.session_events edit WHERE edit.session_id=?2 AND edit.sequence>e.sequence
             AND edit.event_type='conversation.revised' AND e.sequence BETWEEN json_extract(edit.payload_json,'$.fromSequence') AND json_extract(edit.payload_json,'$.throughSequence'))
          ORDER BY e.sequence DESC, CASE j.key WHEN ?5 THEN 1 WHEN ?6 THEN 2 ELSE 3 END LIMIT 1", session, Some(run))
    } else {
        ("SELECT j.value FROM collab_execution_tool_parts t, json_each(CASE WHEN json_valid(body) THEN body ELSE '{}' END) j
          WHERE t.project=?1 AND t.attempt=?2 AND t.item=?3 AND t.part='input' AND t.start=0
          AND j.type='text' AND j.key IN (?5,?6,?7)
          ORDER BY CASE j.key WHEN ?5 THEN 1 WHEN ?6 THEN 2 ELSE 3 END LIMIT 1", id(attempt, "id")?, None)
    };
    let mut stmt = db.prepare(sql)?;
    for (row, (key, fields)) in calls {
        let Some(item) = opt(row, "itemId") else {
            continue;
        };
        let value: Option<String> = stmt
            .query_row(
                params![
                    project,
                    owner,
                    item,
                    run,
                    fields[0],
                    fields.get(1),
                    fields.get(2)
                ],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        if let Some(preview) = value.as_deref().and_then(short_preview) {
            row[key] = json!(preview);
        }
    }
    Ok(())
}

fn external(
    db: &Connection,
    p: &str,
    a: &str,
    item: &str,
    part: &str,
    offset: i64,
) -> R<(Option<String>, Option<i64>)> {
    let size:Option<i64>=db.query_row("SELECT (SELECT start+chars FROM collab_execution_tool_parts WHERE project=? AND attempt=? AND item=? AND part=? ORDER BY start DESC LIMIT 1)",
        params![p,a,item,part],|r|r.get(0))?;
    let Some(size) = size else {
        if let Some(approval) = item.strip_prefix("evidence:") {
            let row:Option<(String,String,Option<String>)>=db.query_row("SELECT method,url,outcome FROM collab_evidence_reads WHERE id=? AND project=? AND attempt=?",
                params![approval,p,a],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
            if let Some((method, url, outcome)) = row {
                let data = if part == "input" {
                    Some(json!({"method":method,"url":url}))
                } else {
                    outcome.as_deref().map(serde_json::from_str).transpose()?
                };
                return text_page(data.as_ref().and_then(text), offset);
            }
        }
        let known:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_execution_activity WHERE project=?1 AND attempt=?2 AND json_extract(data,'$.kind')='tool' AND json_extract(data,'$.itemId')=?3
            UNION ALL SELECT 1 FROM collab_attempt_activity WHERE project=?1 AND attempt=?2 AND json_extract(data,'$.kind')='tool' AND json_extract(data,'$.itemId')=?3
            UNION ALL SELECT 1 FROM collab_events WHERE project=?1 AND attempt=?2 AND type GLOB 'evidence.*' AND 'evidence:'||json_extract(payload,'$.approvalId')=?3)",
            params![p,a,item],|r|r.get(0))?;
        if !known {
            return fail("Unknown tool call in this attempt");
        }
        return Ok((None, None));
    };
    if offset > size {
        return fail("Invalid tool content offset");
    }
    let end = (offset + PAGE).min(size);
    let mut stmt=db.prepare("SELECT substr(body,max(0,?5-start)+1,min(start+chars,?6)-max(start,?5)) FROM collab_execution_tool_parts
         WHERE project=?1 AND attempt=?2 AND item=?3 AND part=?4 AND start BETWEEN (SELECT max(start) FROM collab_execution_tool_parts WHERE project=?1 AND attempt=?2 AND item=?3 AND part=?4 AND start<=?5) AND ?6-1 AND start+chars>?5 ORDER BY start")?;
    let mut page = String::new();
    let mut rows = stmt.query(params![p, a, item, part, offset, end])?;
    while let Some(r) = rows.next()? {
        page.push_str(&r.get::<_, String>(0)?)
    }
    Ok((Some(page), (end < size).then_some(end)))
}
fn native(
    db: &Connection,
    p: &str,
    a: &Value,
    item: &str,
    part: &str,
    offset: i64,
) -> R<(Option<String>, Option<i64>)> {
    let (Some(s), Some(run)) = (opt(a, "sessionId"), opt(a, "runId")) else {
        return fail("Unknown tool call in this attempt");
    };
    if !source::has_journal(db)? {
        return fail("Unknown tool call in this attempt");
    }
    let mut stmt=db.prepare("SELECT event_type,payload_json FROM journal.session_events e WHERE session_id=?1 AND run_id=?2 AND call_id=?3
        AND event_type IN ('tool.requested','tool.started','tool.completed','tool.input-rejected','tool.interrupted','tool.not-executed')
        AND EXISTS(SELECT 1 FROM collab_session_identity WHERE project_id=?4 AND session_id=?1)
        AND NOT EXISTS(SELECT 1 FROM journal.session_events edit WHERE edit.session_id=?1 AND edit.sequence>e.sequence AND edit.event_type='conversation.revised'
        AND e.sequence BETWEEN json_extract(edit.payload_json,'$.fromSequence') AND json_extract(edit.payload_json,'$.throughSequence'))
        ORDER BY sequence DESC")?;
    let mut rows = stmt.query(params![s, run, item, p])?;
    let mut known = false;
    let mut body = None;
    while let Some(r) = rows.next()? {
        known = true;
        let kind: String = r.get(0)?;
        if !matches!(
            (part, kind.as_str()),
            ("input", "tool.requested" | "tool.completed") | ("output", "tool.completed")
        ) {
            continue;
        }
        let payload: Value = serde_json::from_str(&r.get::<_, String>(1)?)?;
        let value = match (part, kind.as_str()) {
            ("input", "tool.requested") => payload.get("input"),
            ("input", _) => payload["record"].get("input"),
            _ => payload["record"]
                .get("output")
                .or_else(|| payload["record"].get("error")),
        };
        if let Some(display) = value.and_then(text) {
            body = Some(display);
            break;
        }
    }
    if !known {
        return fail("Unknown tool call in this attempt");
    }
    text_page(body, offset)
}
fn text_page(body: Option<String>, offset: i64) -> R<(Option<String>, Option<i64>)> {
    let Some(body) = body else {
        return Ok((None, None));
    };
    let size = body.chars().count() as i64;
    if offset > size {
        return fail("Invalid tool content offset");
    }
    let end = (offset + PAGE).min(size);
    Ok((
        Some(
            body.chars()
                .skip(offset as usize)
                .take(PAGE as usize)
                .collect(),
        ),
        (end < size).then_some(end),
    ))
}
pub(super) fn read(db: &Connection, p: &str, v: &Value) -> R<Value> {
    let scope = id(v, "scopeSessionId")?;
    let member = id(v, "memberId")?;
    let task = id(v, "taskId")?;
    let attempt = id(v, "attemptId")?;
    let item = id(v, "itemId")?;
    let part = match req(v, "part")? {
        part @ ("input" | "output") => part,
        _ => return fail("Invalid tool content part"),
    };
    let offset = match v.get("offset") {
        None => 0,
        Some(n) => n
            .as_i64()
            .filter(|&n| (0..=9007199254740991).contains(&n))
            .ok_or_else(|| Failure("Invalid tool content offset".into()))?,
    };
    if !work::scoped_task_ids(db, p, scope)?.contains(task) {
        return fail("Tool call is outside this session's member history");
    }
    let mut a=read_json(db,"SELECT a.data FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
        WHERE a.project=? AND a.task=? AND a.id=? AND t.member=?",params![p,task,attempt,member])?
        .ok_or_else(||Failure("Unknown attempt for this member task".into()))?;
    vendor_routes::check_checkpoint_history(db, p, task, scope, member, &mut a)?;
    if (a["historySource"]["kind"] == "official"
        || a["historySource"]["driver"] == "antigravity"
            && a["historySource"]["reason"] == "liveOnly")
        && !item.starts_with("evidence:")
    {
        return Ok(
            json!({"projectId":p,"scopeSessionId":scope,"memberId":member,"taskId":task,"attemptId":attempt,"itemId":item,"part":part,"available":false,"text":"","nextOffset":null,"_historyAttempt":a}),
        );
    }
    let (page, next) = if a["registration"]["kind"] == "native" {
        native(db, p, &a, item, part, offset)?
    } else {
        external(db, p, attempt, item, part, offset)?
    };
    Ok(
        json!({"projectId":p,"scopeSessionId":scope,"memberId":member,"taskId":task,"attemptId":attempt,"itemId":item,"part":part,
        "available":page.is_some(),"text":page.unwrap_or_default(),"nextOffset":next}),
    )
}

pub(crate) fn source_page(
    body: Option<String>,
    offset: i64,
) -> Result<(Option<String>, Option<i64>), String> {
    text_page(body, offset).map_err(|e| e.to_string())
}
