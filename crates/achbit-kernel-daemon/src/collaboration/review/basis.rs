//! Resolve only the original order and the explicit answers committed for it.
//! Long text stays in the Session journal. Audit records carry the message IDs
//! and a deterministic digest so a later inspection can compare the same facts.
use super::*;
use sha2::{Digest, Sha256};

pub(in crate::collaboration) struct Evidence {
    pub text: String,
    pub supplements: Vec<Value>,
    pub stamp: Value,
}

impl Evidence {
    pub fn for_reviewer(&self) -> Value {
        json!({"reference":self.stamp["source"],"text":self.text,"supplements":self.supplements,"version":self.stamp["version"]})
    }

    pub fn for_owner(&self) -> Value {
        json!({"source":self.stamp["source"],"text":self.text,"supplements":self.supplements,"version":self.stamp["version"]})
    }
}

pub(in crate::collaboration) fn evidence(
    db: &Connection,
    p: &str,
    origin: &Value,
) -> R<Option<Evidence>> {
    let Some((source, text)) = resolve_request(db, p, origin)? else {
        return Ok(None);
    };
    let origin = &source;
    let mut supplements = Vec::new();
    let mut messages = Vec::new();
    if let (Some(session), Some(run), Some(message)) = (
        opt(origin, "sessionId"),
        opt(origin, "runId"),
        opt(origin, "messageId"),
    ) {
        messages.push(message.to_owned());
        let requested:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM journal.session_events WHERE session_id=? AND run_id=? AND event_type='interaction.requested')", params![session,run],|row| row.get(0))?;
        let rows = if requested {
            json_rows(
                db,
                include_str!("supplements.sql"),
                params![session, run, message],
            )?
        } else {
            Vec::new()
        };
        for mut answer in rows {
            let Some(id) = opt(&answer, "messageId") else {
                continue;
            };
            if opt(&answer, "submitted").map(str::trim) != opt(&answer, "text")
                || opt(&answer, "interactionId").is_none()
                || opt(&answer, "prompt").is_none()
            {
                continue;
            }
            messages.push(id.to_owned());
            let fields = answer.as_object_mut().unwrap();
            fields.remove("submitted");
            if fields["optionLabel"].is_null() {
                fields.remove("optionLabel");
            }
            supplements.push(answer);
        }
    }
    let version = format!(
        "v1-{:x}",
        Sha256::digest(serde_json::to_vec(&(origin, &text, &supplements))?)
    );
    let stamp = json!({"source":origin,"version":version,"messageIds":messages});
    Ok(Some(Evidence {
        text,
        supplements,
        stamp,
    }))
}

pub(in crate::collaboration) fn current_evidence(
    db: &Connection,
    p: &str,
    record: &Value,
) -> R<Option<Evidence>> {
    Ok(evidence(db, p, &record["userRequest"])?
        .filter(|facts| facts.stamp == record["reviewBasis"]))
}

// A superseded request permits the existing manual takeover only if this
// delivery already carried an intact version reference before retraction.
pub(in crate::collaboration) fn recorded_basis(origin: &Value, stamp: &Value) -> bool {
    let Some(digest) = opt(stamp, "version").and_then(|v| v.strip_prefix("v1-")) else {
        return false;
    };
    let Some(messages) = stamp["messageIds"].as_array() else {
        return false;
    };
    stamp["source"] == *origin
        && digest.len() == 64
        && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        && if opt(origin, "taskId").is_some() {
            messages.is_empty()
        } else {
            origin["messageId"].is_string() && messages.first() == Some(&origin["messageId"])
        }
}
