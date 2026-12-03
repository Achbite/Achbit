//! Translate only RPC fields intended for presentation. Tool arguments, stdout,
//! partial messages, private thought blocks and reasoning signatures stay on the wire.
use super::protocol::Kind;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{borrow::Cow, collections::VecDeque};

const TEXT_LIMIT: usize = 512;
fn name(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        !s.is_empty()
            && s.len() <= 180
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.:#-".contains(&c))
    })
}
pub(super) fn item_id(value: &Value) -> Option<Cow<'_, str>> {
    if let Some(id) = name(value) {
        return Some(Cow::Borrowed(id));
    }
    let raw = value.as_str().filter(|s| !s.is_empty())?;
    // A runner can use compound IDs containing punctuation or non-identifier data.
    // Preserve correlation without sending arbitrary strings to the UI.
    Some(Cow::Owned(format!(
        "item-{:x}",
        Sha256::digest(raw.as_bytes())
    )))
}
fn fact(
    kind: &str,
    state: &str,
    item: Option<&str>,
    label: Option<&str>,
    text: Option<&str>,
) -> Value {
    let mut v = json!({"kind":kind,"state":state});
    if let Some(s) = item {
        v["itemId"] = json!(s);
    }
    if let Some(s) = label {
        v["label"] = json!(s);
    }
    if let Some(s) = text.filter(|s| !s.trim().is_empty()) {
        v["text"] = json!(s.chars().take(TEXT_LIMIT).collect::<String>());
    }
    v
}

#[derive(Default)]
pub(super) struct Activity {
    thought_open: bool,
    acp_message_id: Option<String>,
    acp_message: String,
    recent_tools: VecDeque<(String, String)>,
}
impl Activity {
    pub fn observe(&mut self, kind: Kind, session: &str, turn: &str, raw: &Value) -> Vec<Value> {
        let mut facts: Vec<Value> = match kind {
            Kind::Pi => pi(raw).into_iter().collect(),
            Kind::Codex => codex(session, turn, raw).into_iter().collect(),
            Kind::Dsh
                if raw["method"] == "session/update" && raw["params"]["sessionId"] == session =>
            {
                self.acp(&raw["params"]["update"])
            }
            _ => Vec::new(),
        };
        // Some ACP adapters repeat the current tool status with output chunks.
        // Only a transition is activity. Keep this cache bounded for long runs.
        facts.retain(|fact| {
            if fact["kind"] != "tool" {
                return true;
            }
            let (Some(id), Some(state)) = (fact["itemId"].as_str(), fact["state"].as_str()) else {
                return true;
            };
            if let Some(index) = self.recent_tools.iter().position(|(key, _)| key == id) {
                if self.recent_tools[index].1 == state {
                    return false;
                }
                self.recent_tools.remove(index);
            }
            if self.recent_tools.len() == 100 {
                self.recent_tools.pop_front();
            }
            self.recent_tools
                .push_back((id.to_owned(), state.to_owned()));
            true
        });
        facts
    }

    fn end_thought(&mut self, rows: &mut Vec<Value>) {
        if std::mem::take(&mut self.thought_open) {
            rows.push(fact("reasoning", "completed", None, None, None));
        }
    }
    fn end_message(&mut self, rows: &mut Vec<Value>) {
        if !self.acp_message.trim().is_empty() {
            rows.push(fact(
                "message",
                "completed",
                self.acp_message_id.as_deref(),
                None,
                Some(&self.acp_message),
            ));
        }
        self.acp_message.clear();
        self.acp_message_id = None;
    }
    pub fn acp_boundary(&mut self) -> Vec<Value> {
        let mut rows = Vec::new();
        self.end_thought(&mut rows);
        self.end_message(&mut rows);
        rows
    }
    fn acp(&mut self, update: &Value) -> Vec<Value> {
        let mut rows = Vec::new();
        match update["sessionUpdate"].as_str() {
            Some("agent_thought_chunk") => {
                self.end_message(&mut rows);
                if !self.thought_open {
                    self.thought_open = true;
                    rows.push(fact("reasoning", "running", None, None, None));
                }
            }
            Some("agent_message_chunk") if update["content"]["type"] == "text" => {
                self.end_thought(&mut rows);
                let id = item_id(&update["messageId"]);
                if self.acp_message_id.as_deref() != id.as_deref() {
                    self.end_message(&mut rows);
                    self.acp_message_id = id.map(Cow::into_owned);
                }
                let remaining = TEXT_LIMIT.saturating_sub(self.acp_message.chars().count());
                if let Some(text) = update["content"]["text"].as_str() {
                    self.acp_message.extend(text.chars().take(remaining));
                }
            }
            Some("tool_call" | "tool_call_update") => {
                rows = self.acp_boundary();
                let state = match update["status"].as_str() {
                    Some("pending") => "requested",
                    Some("in_progress") => "running",
                    Some("completed") => "completed",
                    Some("failed") => "failed",
                    None if update["sessionUpdate"] == "tool_call" => "requested",
                    _ => return rows,
                };
                if let Some(id) = item_id(&update["toolCallId"]) {
                    rows.push(fact(
                        "tool",
                        state,
                        Some(&id),
                        name(&update["title"]).or_else(|| name(&update["kind"])),
                        None,
                    ));
                }
            }
            Some("usage_update") => rows = self.acp_boundary(),
            _ => {}
        }
        rows
    }
}
fn pi(v: &Value) -> Option<Value> {
    match v["type"].as_str()? {
        k @ ("tool_execution_start" | "tool_execution_end") => {
            let state = if k == "tool_execution_start" {
                "running"
            } else if v["isError"].as_bool()? {
                "failed"
            } else {
                "completed"
            };
            Some(fact(
                "tool",
                state,
                Some(&item_id(&v["toolCallId"])?),
                name(&v["toolName"]),
                None,
            ))
        }
        "message_update" => {
            let state = match v["assistantMessageEvent"]["type"].as_str()? {
                "thinking_start" => "running",
                "thinking_end" => "completed",
                _ => return None,
            };
            Some(fact("reasoning", state, None, None, None))
        }
        "message_end"
            if v["message"]["role"] == "assistant" && v["message"]["stopReason"] == "toolUse" =>
        {
            let text: String = v["message"]["content"]
                .as_array()?
                .iter()
                .filter(|part| part["type"] == "text")
                .filter_map(|part| part["text"].as_str())
                .flat_map(str::chars)
                .take(TEXT_LIMIT)
                .collect();
            (!text.trim().is_empty()).then(|| fact("message", "completed", None, None, Some(&text)))
        }
        _ => None,
    }
}
fn codex(session: &str, turn: &str, v: &Value) -> Option<Value> {
    let started = match v["method"].as_str()? {
        "item/started" => true,
        "item/completed" => false,
        _ => return None,
    };
    let p = &v["params"];
    if turn.is_empty() || session.is_empty() || p["threadId"] != session || p["turnId"] != turn {
        return None;
    }
    let item = &p["item"];
    let id = item_id(&item["id"])?;
    let state = if started {
        "running"
    } else {
        match item["status"].as_str() {
            Some("failed") => "failed",
            Some("declined") => "denied",
            Some("cancelled" | "canceled") => "cancelled",
            _ if item["type"] == "commandExecution"
                && item["exitCode"].as_i64().is_some_and(|n| n != 0) =>
            {
                "failed"
            }
            _ => "completed",
        }
    };
    match item["type"].as_str()? {
        "reasoning" => {
            let summary = (!started)
                .then(|| {
                    item["summary"]
                        .as_array()?
                        .iter()
                        .filter_map(Value::as_str)
                        .find(|s| !s.trim().is_empty())
                })
                .flatten();
            Some(fact("reasoning", state, Some(&id), None, summary))
        }
        "agentMessage" if !started && item["phase"] == "commentary" => Some(fact(
            "message",
            state,
            Some(&id),
            None,
            Some(item["text"].as_str()?),
        )),
        tool @ ("commandExecution"
        | "fileChange"
        | "mcpToolCall"
        | "dynamicToolCall"
        | "webSearch"
        | "imageView"
        | "collabAgentToolCall") => Some(fact(
            "tool",
            state,
            Some(&id),
            name(&item["tool"]).or(Some(tool)),
            None,
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapters_only_project_public_reasoning_or_phase_and_scoped_tool_metadata() {
        let mut a = Activity::default();
        let thought = json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_start","delta":"private"}});
        assert_eq!(
            a.observe(Kind::Pi, "", "", &thought),
            vec![json!({"kind":"reasoning","state":"running"})]
        );
        let done = json!({"type":"tool_execution_end","toolCallId":"c","toolName":"bash","isError":true,"result":"private"});
        assert_eq!(
            a.observe(Kind::Pi, "", "", &done),
            vec![json!({"kind":"tool","state":"failed","itemId":"c","label":"bash"})]
        );
        let mut compound = done.clone();
        compound["toolCallId"] = json!("call_id|private");
        let kept = a.observe(Kind::Pi, "", "", &compound);
        assert_eq!(kept[0]["state"], "failed");
        assert!(!kept[0]["itemId"].as_str().unwrap().contains("private"));
        assert!(a.observe(Kind::Pi, "", "", &compound).is_empty());
        let acp = |s: &str, u: Value| json!({"method":"session/update","params":{"sessionId":s,"update":u}});
        let thought = json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"private"}});
        assert!(a
            .observe(Kind::Dsh, "session", "", &acp("other", thought.clone()))
            .is_empty());
        assert_eq!(
            a.observe(Kind::Dsh, "session", "", &acp("session", thought.clone()))
                .len(),
            1
        );
        assert!(a
            .observe(Kind::Dsh, "session", "", &acp("session", thought))
            .is_empty());
        let chunk = |t: &str| {
            acp(
                "session",
                json!({"sessionUpdate":"agent_message_chunk","messageId":"m","content":{"type":"text","text":t}}),
            )
        };
        assert_eq!(
            a.observe(Kind::Dsh, "session", "", &chunk("public"))[0]["state"],
            "completed"
        );
        assert!(a
            .observe(Kind::Dsh, "session", "", &chunk(" progress"))
            .is_empty());
        let rows=a.observe(Kind::Dsh,"session","",&acp("session",json!({"sessionUpdate":"tool_call","status":"in_progress","toolCallId":"t","title":"web_fetch","rawInput":"private"})));
        assert_eq!(rows[0]["text"], "public progress");
        assert_eq!(
            rows[1],
            json!({"kind":"tool","state":"running","itemId":"t","label":"web_fetch"})
        );
        let event = json!({"method":"item/completed","params":{"threadId":"s","turnId":"r","item":{
            "id":"i","type":"reasoning","summary":["public summary"],"content":["private"]}}});
        assert!(a.observe(Kind::Codex, "wrong", "r", &event).is_empty());
        assert!(a.observe(Kind::Codex, "s", "wrong", &event).is_empty());
        assert_eq!(
            a.observe(Kind::Codex, "s", "r", &event),
            vec![json!({
            "kind":"reasoning","state":"completed","itemId":"i","text":"public summary"})]
        );
    }
}
