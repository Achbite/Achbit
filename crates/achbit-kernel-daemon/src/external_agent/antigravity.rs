//! Google headless stream-json. A bounded, process-lifetime window serves the
//! open member inspector when the CLI has supplied no durable transcript locator.
use super::{history::Page, inbox::Inbox, next_frame};
use crate::collaboration::{
    notify_changes,
    tool_parts::{text, ToolPart},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{LazyLock, Mutex},
    time::SystemTime,
};
use tokio::{
    io::{AsyncBufRead, BufReader},
    process::ChildStdout,
};

type Key = (String, String);
#[derive(Default)]
struct Step {
    row: Value,
    input: Option<String>,
    output: Option<String>,
}
#[derive(Default)]
struct Window {
    session: String,
    steps: BTreeMap<u64, Step>,
}
static WINDOWS: LazyLock<Mutex<HashMap<Key, Window>>> = LazyLock::new(Default::default);
struct Open(Key);
impl Drop for Open {
    fn drop(&mut self) {
        if let Ok(mut windows) = WINDOWS.lock() {
            windows.remove(&self.0);
        }
        notify_changes();
    }
}
pub(super) fn snapshot(cmd: &Value, session: &str) -> Option<Page> {
    let windows = WINDOWS.lock().ok()?;
    let window = windows.get(&(
        cmd["scopeSessionId"].as_str()?.to_owned(),
        cmd["attemptId"].as_str()?.to_owned(),
    ))?;
    if window.session != session {
        return None;
    }
    let mut page = Page::default();
    for step in window.steps.values() {
        page.rows.push(step.row.clone());
        let id = step.row["itemId"].as_str()?;
        if cmd["itemId"] == id {
            for (name, body) in [("input", &step.input), ("output", &step.output)] {
                if let Some(body) = body {
                    page.parts.push(ToolPart {
                        item: id.into(),
                        part: name,
                        text: body.clone(),
                        append: false,
                    });
                }
            }
        }
    }
    Some(page)
}
impl Window {
    fn update(&mut self, s: &Value) {
        if s["conversation_id"] != self.session {
            return;
        }
        let Some(index) = s["step_index"]
            .as_u64()
            .filter(|i| *i < 9_007_199_254_740_990)
        else {
            return;
        };
        let state = match s["state"].as_str() {
            Some("ACTIVE") => "running",
            Some("DONE") => "completed",
            _ => return,
        };
        let kind = match s["step_type"].as_str() {
            Some("agent_response") => "message",
            Some("tool" | "subagent") => "tool",
            _ => return,
        };
        let step=self.steps.entry(index).or_insert_with(||Step{row:json!({"itemId":format!("agy-{index}"),"sequence":index+1,
            "createdAt":chrono::DateTime::<chrono::Utc>::from(SystemTime::now()).to_rfc3339(),"kind":kind}),..Default::default()});
        // A repeated stream frame must not rewrite a finished inspector row.
        if step.row["kind"] != kind
            || matches!(step.row["state"].as_str(), Some("completed" | "failed"))
        {
            return;
        }
        step.row["state"] = json!(state);
        if kind == "message" {
            step.row["role"] = json!("assistant");
            if let Some(delta) = s["text_delta"]
                .as_str()
                .filter(|_| step.row["truncated"] != true)
            {
                const PREVIEW_BYTES: usize = 65_536;
                let mut text = match step.row["text"].take() {
                    Value::String(text) => text,
                    _ => String::new(),
                };
                let mut end = delta.len().min(PREVIEW_BYTES - text.len());
                while !delta.is_char_boundary(end) {
                    end -= 1;
                }
                text.push_str(&delta[..end]);
                if end < delta.len() {
                    step.row["truncated"] = json!(true);
                }
                step.row["text"] = Value::String(text);
            }
        } else {
            if let Some(entries) = s["subagent_info"]["subagents"].as_array() {
                step.row["vendorChildren"] = json!(entries
                    .iter()
                    .filter_map(|child| child["conversation_id"]
                        .as_str()
                        .filter(|s| !s.is_empty() && s.len() <= 256)
                        .map(|id| json!({"sessionId":id})))
                    .collect::<Vec<_>>());
            }
            let t = &s["tool_info"];
            if let Some(label) = t["name"].as_str().or_else(|| s["tool_name"].as_str()) {
                step.row["label"] = json!(label);
            }
            if let Some(value) = t.get("parameters") {
                step.input = text(value);
            }
            if let Some(value) = t.get("output") {
                step.output = text(value);
            }
            if let Some(value) = t.get("error").filter(|e| !e.is_null()) {
                step.row["state"] = json!("failed");
                step.output = text(&value["message"]);
            }
        }
        // Each wire frame is bounded by MAX_LINE. Keep a small live window;
        // eviction never changes the CLI's session or its final delivery.
        while self.steps.len() > 32 {
            self.steps.pop_first();
        }
    }
}
async fn collect(
    input: &mut (impl AsyncBufRead + Unpin),
    key: Key,
    inbox: Option<Inbox>,
) -> Result<String, String> {
    let _lease = Open(key.clone());
    let mut session = None;
    let mut result = None;
    while let Some(line) = next_frame(input).await? {
        let frame: Value = serde_json::from_slice(&line)
            .map_err(|e| format!("antigravity_stream_invalid: {e}"))?;
        match frame["event"].as_str() {
            Some("init") => {
                if session.is_some() {
                    return Err("antigravity_duplicate_session".into());
                }
                let id = frame["conversation_id"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 256)
                    .ok_or("antigravity_session_missing")?;
                if let Some(i) = &inbox {
                    i.bind(json!({"kind":"unavailable","driver":"antigravity","sessionId":id,"reason":"liveOnly"})).await?;
                }
                WINDOWS
                    .lock()
                    .map_err(|_| "history_reader_unavailable")?
                    .insert(
                        key.clone(),
                        Window {
                            session: id.into(),
                            ..Default::default()
                        },
                    );
                session = Some(id.to_owned());
            }
            Some("step_update") => {
                if let Ok(mut windows) = WINDOWS.lock() {
                    if let Some(window) = windows.get_mut(&key) {
                        window.update(&frame["step_update"]);
                    }
                }
                notify_changes();
            }
            Some("result") => {
                let data = &frame["result"];
                if session.is_none() || data["conversation_id"].as_str() != session.as_deref() {
                    return Err("antigravity_result_session_mismatch".into());
                }
                if result.is_some() {
                    return Err("antigravity_duplicate_result".into());
                }
                if data["status"] != "SUCCESS" {
                    return Err(format!(
                        "antigravity_result_failed: {}",
                        data["error"]
                            .as_str()
                            .unwrap_or("official CLI rejected the turn")
                    ));
                }
                result = Some(
                    data["response"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .ok_or("antigravity_result_empty")?
                        .to_owned(),
                );
            }
            _ => {}
        }
    }
    result.ok_or_else(|| "antigravity_result_missing".into())
}
pub(super) async fn read(
    output: ChildStdout,
    key: Key,
    inbox: Option<Inbox>,
) -> Result<String, String> {
    collect(&mut BufReader::new(output), key, inbox).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_preview_stays_a_contiguous_utf8_prefix_across_stream_frames() {
        let prefix = "x".repeat(65_533);
        for (fragment, expected_tail, truncated) in [
            ("好", "好", false),
            ("abcd", "abc", true),
            ("a好", "a", true),
            ("😀", "", true),
        ] {
            let mut window = Window {
                session: "a".into(),
                ..Default::default()
            };
            let message = |state: &str, text: &str| {
                json!({"conversation_id":"a","step_index":1,"state":state,
                    "step_type":"agent_response","text_delta":text})
            };
            window.update(&message("ACTIVE", &prefix));
            window.update(&message("ACTIVE", fragment));
            window.update(&message("DONE", if truncated { "z" } else { "" }));
            let row = &window.steps[&1].row;
            assert_eq!(row["state"], "completed");
            assert_eq!(row["truncated"] == true, truncated);
            assert_eq!(
                row["text"].as_str().unwrap().strip_prefix(&prefix),
                Some(expected_tail),
                "{fragment}"
            );
        }
    }

    #[test]
    fn late_updates_cannot_reopen_or_relabel_a_completed_step() {
        let mut window = Window {
            session: "a".into(),
            ..Default::default()
        };
        let message = |state: &str, text: &str| {
            json!({
                "conversation_id":"a","step_index":3,"state":state,"step_type":"agent_response","text_delta":text
            })
        };
        window.update(&message("ACTIVE", "first"));
        window.update(&json!({"conversation_id":"a","step_index":3,"state":"DONE",
            "step_type":"tool","tool_info":{"name":"unrelated","output":"tool data"}}));
        assert_eq!(window.steps[&3].row["state"], "running");
        assert!(window.steps[&3].output.is_none());
        window.update(&message("DONE", " answer"));
        window.update(&message("DONE", " answer"));
        window.update(&message("ACTIVE", "late text"));
        assert_eq!(window.steps[&3].row["text"], "first answer");
        assert_eq!(window.steps[&3].row["state"], "completed");
    }

    #[tokio::test]
    async fn one_shot_collects_only_a_single_success_from_the_bound_conversation() {
        let init = json!({"event":"init","conversation_id":"a"});
        let answer = |id: &str, status: &str| {
            json!({"event":"result","result":{
                "conversation_id":id,"status":status,"response":"public reply"
            }})
        };
        let first = answer("a", "SUCCESS");
        for (name, frames, expected) in [
            ("valid", vec![first.clone()], Ok("public reply")),
            ("missing", vec![], Err("antigravity_result_missing")),
            (
                "foreign",
                vec![answer("b", "SUCCESS")],
                Err("antigravity_result_session_mismatch"),
            ),
            (
                "failed",
                vec![answer("a", "ERROR")],
                Err("antigravity_result_failed"),
            ),
            (
                "duplicate",
                vec![first.clone(), first],
                Err("antigravity_duplicate_result"),
            ),
        ] {
            let key = ("test-oneshot".into(), name.into());
            let mut script = format!("{init}\n");
            for frame in frames {
                script.push_str(&format!("{frame}\n"));
            }
            let actual = collect(&mut BufReader::new(script.as_bytes()), key.clone(), None).await;
            match expected {
                Ok(text) => assert_eq!(actual.unwrap(), text),
                Err(code) => assert!(actual.unwrap_err().starts_with(code)),
            }
            assert!(!WINDOWS.lock().unwrap().contains_key(&key));
        }
    }

    #[test]
    fn live_tool_window_follows_owner_scope_across_project_moves() {
        let key = ("scope-moving".to_owned(), "attempt-moving".to_owned());
        let _lease = Open(key.clone());
        let mut window = Window {
            session: "vendor-id".into(),
            ..Default::default()
        };
        window.update(&json!({"conversation_id":"vendor-id","step_index":0,"state":"DONE","step_type":"tool","tool_info":{"name":"read","output":"visible"}}));
        WINDOWS.lock().unwrap().insert(key, window);
        for project in ["A", "B", "scope-moving"] {
            let command = json!({"projectId":project,"scopeSessionId":"scope-moving","attemptId":"attempt-moving","itemId":"agy-0"});
            let page = snapshot(&command, "vendor-id").unwrap();
            assert_eq!(page.rows.len(), 1);
            assert!(page
                .parts
                .iter()
                .any(|p| p.part == "output" && p.text == "visible"));
            assert!(snapshot(&command, "other-vendor-id").is_none());
        }
        let foreign =
            json!({"projectId":"A","scopeSessionId":"other-scope","attemptId":"attempt-moving"});
        assert!(snapshot(&foreign, "vendor-id").is_none());
    }
    #[test]
    fn tool_updates_require_the_bound_conversation_and_keep_its_step_identity() {
        let mut w = Window {
            session: "a".into(),
            ..Default::default()
        };
        for (session, state) in [("b", "DONE"), ("a", "ACTIVE"), ("a", "DONE")] {
            w.update(&json!({"conversation_id":session,"step_index":4,"state":state,"step_type":"tool","tool_info":{"name":"run_command","parameters":{"CommandLine":"pwd"},"output":"."}}));
        }
        assert_eq!(w.steps.len(), 1);
        assert_eq!(w.steps[&4].row["itemId"], "agy-4");
        assert_eq!(w.steps[&4].row["state"], "completed");
        assert_eq!(w.steps[&4].output.as_deref(), Some("."));
    }
}
