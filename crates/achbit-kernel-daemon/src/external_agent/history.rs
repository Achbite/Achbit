//! Read committed public items from the CLI that owns the selected attempt.
//! Only the immutable source binding lives in the Host catalog.
#[cfg(any(unix, test, all(windows, feature = "debug-control")))]
use super::{activity::item_id, protocol::Kind};
use crate::collaboration::tool_parts::{self, ToolPart};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};
use tokio::time::Instant;
#[cfg(unix)]
mod reader;
#[cfg(all(windows, test, feature = "debug-control"))]
mod windows_cleanup;
#[cfg(all(windows, test, feature = "debug-control"))]
pub(crate) use windows_cleanup::delete_codex;

#[cfg(any(unix, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodexDelete {
    DeletedTree,
    AlreadyAbsent,
}
#[cfg(all(windows, feature = "debug-control"))]
mod windows_bound;
#[cfg(all(windows, feature = "debug-control"))]
mod windows_dsh;
#[cfg(unix)]
pub(crate) use reader::{delete_codex, dsh_children};

#[derive(Default)]
pub(super) struct Page {
    pub(super) rows: Vec<Value>,
    pub(super) parts: Vec<ToolPart>,
    before: Option<i64>,
    delivery: Option<String>,
    previews: std::collections::HashMap<String, (String, &'static str, String)>,
    dsh_inputs: Vec<i64>,
    dsh_last_output: std::collections::HashMap<i64, i64>,
    dsh_settlements: std::collections::HashMap<i64, (i64, bool)>,
}
impl Page {
    fn show_previews(&mut self) {
        for row in &mut self.rows {
            if row["kind"] != "tool" {
                continue;
            }
            if let Some((name, key, text)) =
                row["itemId"].as_str().and_then(|id| self.previews.get(id))
            {
                if row["label"].is_null() {
                    row["label"] = json!(name);
                }
                row[*key] = json!(text);
            }
        }
    }
}

#[cfg(any(unix, test, all(windows, feature = "debug-control")))]
fn public_text(content: &Value) -> Option<String> {
    if content.is_string() {
        return tool_parts::text(content);
    }
    let blocks = content.as_array()?;
    let parts: Vec<_> = blocks
        .iter()
        .filter(|b| b["type"] == "text" || b["type"] == "input_text")
        .filter_map(|b| tool_parts::text(&b["text"]))
        .collect();
    (!parts.is_empty()).then(|| parts.join(""))
}
#[cfg(any(unix, test, all(windows, feature = "debug-control")))]
fn stamp(v: &Value, seconds: bool) -> Value {
    if v.is_string() {
        return v.clone();
    }
    v.as_i64()
        .and_then(|n| {
            if seconds {
                chrono::DateTime::from_timestamp(n, 0)
            } else {
                chrono::DateTime::from_timestamp_millis(n)
            }
        })
        .map_or(Value::Null, |d| json!(d.to_rfc3339()))
}
#[cfg(any(unix, test, all(windows, feature = "debug-control")))]
impl Page {
    fn record_preview(&mut self, item: &Value, label: Option<&str>, args: &Value) {
        let (Some(id), Some(label)) = (item_id(item), label) else {
            return;
        };
        let Some((key, fields)) = tool_parts::preview_fields(label) else {
            return;
        };
        let args = if label == "fileChange" {
            args.as_array()
                .and_then(|rows| rows.first())
                .unwrap_or(args)
        } else {
            args
        };
        let value = fields
            .iter()
            .find_map(|field| args.get(*field).and_then(Value::as_str));
        if let Some(preview) = value.and_then(tool_parts::short_preview) {
            self.previews
                .insert(id.into_owned(), (label.to_owned(), key, preview));
        }
    }

    fn message(&mut self, seq: i64, id: &str, role: &str, content: Option<String>, at: Value) {
        if let Some(body) = content.filter(|s| !s.is_empty()) {
            self.rows.push(json!({"sequence":seq,"itemId":id,"kind":"message","role":role,"state":"completed","text":body,"createdAt":at}));
        }
    }
    fn tool(
        &mut self,
        seq: i64,
        raw: &Value,
        name: Option<&str>,
        state: &str,
        part: &'static str,
        body: Option<String>,
        at: Value,
    ) {
        let Some(id) = item_id(raw) else { return };
        let mut row =
            json!({"sequence":seq,"itemId":id,"kind":"tool","state":state,"createdAt":at});
        if let Some(name) = name {
            row["label"] = json!(name);
        }
        self.rows.push(row);
        if let Some(text) = body {
            self.parts.push(ToolPart {
                item: id.into_owned(),
                part,
                text,
                append: false,
            });
        }
    }
    fn dsh(&mut self, event: &Value) -> Option<i64> {
        let seq = event["seq"].as_i64()?.checked_add(1)?;
        let at = stamp(&event["time"], false);
        let d = &event["data"];
        let turn = d["turn"].as_i64().filter(|turn| *turn > 0);
        let before = self.rows.len();
        let kind = event["type"].as_str()?;
        if matches!(kind, "assistant/message" | "tool/call" | "tool/result") {
            if let Some(turn) = turn {
                let last = self.dsh_last_output.entry(turn).or_insert(seq);
                *last = (*last).max(seq);
            }
        }
        match kind {
            "turn/start" if turn.is_some_and(|turn| turn > 1) => {
                // The first input is already represented by the Achbit assignment.
                // Never publish a vendor prompt or assume it was typed by a person.
                self.rows.push(json!({"sequence":seq,"itemId":format!("turn-{seq}"),
                    "kind":"message","role":"user","phase":"turnStart","state":"completed","createdAt":at}));
            }
            "turn/end" => {
                if let Some(turn) = turn {
                    self.dsh_settlements
                        .insert(turn, (seq, d["reason"]["kind"] == "completed"));
                }
            }
            role @ ("user/message" | "assistant/message") => {
                let msg = if role == "user/message" {
                    d
                } else {
                    &d["message"]
                };
                let role = if role == "user/message" {
                    if msg["source"]["kind"] == "user" {
                        self.dsh_inputs.push(seq);
                    }
                    "user"
                } else {
                    "assistant"
                };
                let id = item_id(&msg["id"])
                    .map(|id| id.into_owned())
                    .unwrap_or_else(|| format!("event-{seq}"));
                self.message(seq, &id, role, public_text(&msg["content"]), at);
                if role == "assistant"
                    && msg["content"].as_array().is_some_and(|parts| {
                        parts.iter().all(|part| {
                            !matches!(
                                part["type"].as_str(),
                                Some("tool-call" | "toolCall" | "tool_call")
                            )
                        })
                    })
                    && self.rows.len() > before
                {
                    // Candidate only: a later tool or assistant message, or an
                    // unsealed turn, leaves this inside the execution process.
                    self.rows[before]["phase"] = json!("candidate");
                }
            }
            "subagent/catalog" => {
                if let Some(id) = d["childId"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 256)
                {
                    self.rows.push(json!({"sequence":seq,"itemId":format!("child-{seq}"),"kind":"tool","state":"completed","label":"subagent.created","createdAt":at,
                         "vendorChildren":[{"sessionId":id}]}));
                }
            }
            "tool/call" => {
                let raw = &d["arguments"];
                let decoded = raw
                    .as_str()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok());
                let args = decoded.as_ref().unwrap_or(raw);
                self.record_preview(&d["callId"], d["name"].as_str(), args);
                let body = tool_parts::text(args);
                self.tool(
                    seq,
                    &d["callId"],
                    d["name"].as_str(),
                    "running",
                    "input",
                    body,
                    at,
                )
            }
            "tool/result" => {
                let m = &d["message"];
                let id = m.get("toolCallId").unwrap_or(&m["source"]["callId"]);
                self.tool(
                    seq,
                    id,
                    m["toolName"].as_str(),
                    if m["isError"] == true {
                        "failed"
                    } else {
                        "completed"
                    },
                    "output",
                    public_text(&m["content"]),
                    at,
                )
            }
            _ => {}
        }
        if let Some(turn) = turn {
            for row in &mut self.rows[before..] {
                row["vendorTurn"] = json!(turn);
            }
        }
        Some(seq)
    }
    fn dsh_phases(&mut self) {
        // A DSH driver can open an empty turn. Require a durable user input
        // inside its opening, not merely a scheduler reservation.
        let openings = self
            .rows
            .iter()
            .filter(|r| r["phase"] == "turnStart")
            .filter_map(|r| r["sequence"].as_i64().zip(r["vendorTurn"].as_i64()))
            .collect::<Vec<_>>();
        self.rows.retain(|row| {
            if row["phase"] != "turnStart" {
                return true;
            }
            let (Some(start), Some(turn)) = (row["sequence"].as_i64(), row["vendorTurn"].as_i64())
            else {
                return false;
            };
            let next = openings
                .iter()
                .filter_map(|(seq, _)| (*seq > start).then_some(*seq))
                .min()
                .unwrap_or(i64::MAX);
            let end = self
                .dsh_settlements
                .get(&turn)
                .map_or(next, |(seq, _)| next.min(*seq));
            self.dsh_inputs.iter().any(|seq| start < *seq && *seq < end)
        });
        for row in self.rows.iter_mut().filter(|r| r["phase"] == "candidate") {
            let sealed = row["vendorTurn"]
                .as_i64()
                .zip(row["sequence"].as_i64())
                .is_some_and(|(turn, seq)| {
                    self.dsh_last_output.get(&turn) == Some(&seq)
                        && self
                            .dsh_settlements
                            .get(&turn)
                            .is_some_and(|(end, completed)| *completed && seq < *end)
                });
            if sealed {
                row["phase"] = json!("final");
            } else {
                row.as_object_mut().unwrap().remove("phase");
            }
        }
    }
    #[cfg(any(unix, test))]
    fn codex(&mut self, thread: &Value, session: &str, turn: &str) -> Result<(), String> {
        if thread["id"] != session {
            return Err("history_session_mismatch".into());
        }
        let mut matching = thread["turns"]
            .as_array()
            .ok_or("history_invalid_turns")?
            .iter()
            .filter(|t| t["id"] == turn);
        let t = matching.next().ok_or("history_turn_missing")?;
        if matching.next().is_some() {
            return Err("history_ambiguous_turn".into());
        }
        let mut projection = super::activity::Activity::default();
        let offset = self
            .rows
            .last()
            .and_then(|row| row["sequence"].as_i64())
            .unwrap_or(0);
        let items = t["items"].as_array().ok_or("history_invalid_items")?;
        let mut seen = std::collections::HashMap::new();
        for (index, i) in items.iter().enumerate() {
            let Some(id) = item_id(&i["id"]) else {
                continue;
            };
            if let Some(previous) = seen.insert(id.clone(), i) {
                if previous != i {
                    return Err("history_conflicting_item".into());
                }
                continue;
            }
            let seq = offset + index as i64 + 1;
            let at = stamp(&i["startedAt"], true);
            match i["type"].as_str() {
                Some("userMessage") => {
                    self.message(seq, &id, "user", public_text(&i["content"]), at)
                }
                Some("agentMessage") => {
                    self.message(seq, &id, "assistant", tool_parts::text(&i["text"]), at);
                    if super::protocol::codex_public_answer(i)
                        && super::protocol::codex_turn_succeeded(t)
                    {
                        self.delivery = i["text"]
                            .as_str()
                            .filter(|text| !text.trim().is_empty())
                            .map(|_| id.into_owned());
                    }
                }
                _ => {
                    let method = if i["status"] == "inProgress" {
                        "item/started"
                    } else {
                        "item/completed"
                    };
                    let frame = json!({"method":method,"params":{"threadId":session,"turnId":turn,"item":i}});
                    let name = i["tool"].as_str().or_else(|| i["type"].as_str());
                    let args = match i["type"].as_str() {
                        Some("mcpToolCall" | "dynamicToolCall") => &i["arguments"],
                        Some("fileChange") => &i["changes"],
                        _ => i,
                    };
                    self.record_preview(&i["id"], name, args);
                    for mut row in projection.observe(Kind::Codex, session, turn, &frame) {
                        row["sequence"] = json!(seq);
                        row["createdAt"] = at.clone();
                        if i["type"] == "collabAgentToolCall" {
                            row["vendorChildren"] = json!(i["receiverThreadIds"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|v| {
                                    let id = v
                                        .as_str()
                                        .filter(|id| !id.is_empty() && id.len() <= 256)?;
                                    let mut child = json!({"sessionId":id});
                                    if let Some(status) = i["agentsStates"][id]["status"].as_str() {
                                        child["state"] = json!(status);
                                    }
                                    Some(child)
                                })
                                .collect::<Vec<_>>());
                        }
                        self.rows.push(row);
                    }
                    self.parts.extend(super::tool_content::extract(
                        Kind::Codex,
                        session,
                        turn,
                        &frame,
                    ));
                }
            }
        }
        Ok(())
    }
    fn pi(&mut self, messages: &Value) -> Result<(), String> {
        let rows = messages.as_array().ok_or("history_invalid_messages")?;
        let mut seq = 0;
        for (i, m) in rows.iter().enumerate() {
            let at = stamp(&m["timestamp"], false);
            seq += 1;
            match m["role"].as_str() {
                Some(role @ ("user" | "assistant")) => {
                    self.message(
                        seq,
                        &format!("message-{i}"),
                        role,
                        public_text(&m["content"]),
                        at.clone(),
                    );
                    for b in m["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|b| b["type"] == "toolCall")
                    {
                        seq += 1;
                        self.record_preview(&b["id"], b["name"].as_str(), &b["arguments"]);
                        self.tool(
                            seq,
                            &b["id"],
                            b["name"].as_str(),
                            "running",
                            "input",
                            tool_parts::text(&b["arguments"]),
                            at.clone(),
                        );
                    }
                }
                Some("toolResult") => self.tool(
                    seq,
                    &m["toolCallId"],
                    m["toolName"].as_str(),
                    if m["isError"] == true {
                        "failed"
                    } else {
                        "completed"
                    },
                    "output",
                    public_text(&m["content"]),
                    at,
                ),
                _ => {}
            }
        }
        Ok(())
    }
}
// Codex may only timestamp the turn. Its ordered item IDs can be joined to the
// Host observations of this attempt without dating every item at the turn start.
fn fill_observed_times(rows: &mut [Value], activity: &Value) {
    let mut observed = std::collections::HashMap::new();
    for fact in activity.as_array().into_iter().flatten() {
        if let (Some(id), Some(kind), Some(at)) = (
            fact["itemId"].as_str(),
            fact["kind"].as_str(),
            fact["createdAt"].as_str(),
        ) {
            observed.entry((id, kind)).or_insert(at);
        }
    }
    for row in rows {
        if row["createdAt"].is_null() {
            if let (Some(id), Some(kind)) = (row["itemId"].as_str(), row["kind"].as_str()) {
                if let Some(at) = observed.get(&(id, kind)) {
                    row["createdAt"] = json!(at);
                }
            }
        }
    }
}

// A scoped attempt long-poll re-reads Host state on every wake, but a global
// bus revision is not a revision of this vendor transcript. Retain just the
// latest bounded vendor page within one request and periodically resample it:
// there need not be a Host wake for every vendor-side progress change.
const OFFICIAL_REFRESH_INTERVAL: Duration = Duration::from_secs(2);

pub(crate) struct AttemptHistoryPoll {
    deadline: Instant,
    snapshot: Option<OfficialSnapshot>,
}
struct OfficialSnapshot {
    identity: Value,
    refresh_at: Option<Instant>,
    result: Result<Page, String>,
}
impl AttemptHistoryPoll {
    pub(crate) fn new(deadline: Instant) -> Self {
        Self {
            deadline,
            snapshot: None,
        }
    }

    pub(crate) fn refresh_at(&self) -> Option<Instant> {
        self.snapshot.as_ref().and_then(|cached| cached.refresh_at)
    }
    fn fetch_required(&self, identity: &Value, now: Instant) -> bool {
        self.snapshot.as_ref().is_none_or(|cached| {
            &cached.identity != identity || cached.refresh_at.is_some_and(|at| now >= at)
        })
    }
    fn latest_for(&self, identity: &Value) -> Option<&OfficialSnapshot> {
        self.snapshot
            .as_ref()
            .filter(|cached| &cached.identity == identity)
    }
    async fn page(
        &mut self,
        command: &Value,
        attempt: &Value,
        load: impl std::future::Future<Output = Result<Page, String>>,
    ) -> &Result<Page, String> {
        let (identity, terminal) = official_identity(command, attempt);
        if self.fetch_required(&identity, Instant::now()) {
            let read = if Instant::now() >= self.deadline {
                None
            } else {
                tokio::time::timeout_at(self.deadline, load).await.ok()
            };
            match read {
                Some(mut result) => {
                    if let Ok(page) = &mut result {
                        prepare_page(page, command, false);
                    }
                    self.remember(identity, result, terminal, Instant::now());
                }
                None if self.latest_for(&identity).is_some() => {
                    // The last observed page of this same source remains valid at
                    // the wait boundary; a queued refresh cannot extend the wait.
                }
                None => self.remember(
                    identity,
                    Err("history_reader_timeout".into()),
                    terminal,
                    Instant::now(),
                ),
            }
        }
        &self.snapshot.as_ref().expect("vendor snapshot").result
    }

    fn remember(
        &mut self,
        identity: Value,
        result: Result<Page, String>,
        terminal: bool,
        now: Instant,
    ) {
        self.snapshot = Some(OfficialSnapshot {
            identity,
            refresh_at: (!terminal).then(|| now + OFFICIAL_REFRESH_INTERVAL),
            result,
        });
    }
}
fn official_identity(command: &Value, attempt: &Value) -> (Value, bool) {
    let terminal = matches!(
        attempt["status"].as_str(),
        Some("succeeded" | "failed" | "cancelled")
    );
    // A new binding or finalization gets a fresh official read even if it falls
    // within the polling interval. Host receipts/communications do not.
    (
        json!([
            command["projectId"],
            command["scopeSessionId"],
            command["memberId"],
            command["taskId"],
            attempt["id"],
            attempt["registration"],
            attempt["historySource"],
            terminal
        ]),
        terminal,
    )
}
fn prepare_page(page: &mut Page, command: &Value, tool: bool) {
    if tool {
        return;
    }
    let before = command["beforeActivitySequence"]
        .as_i64()
        .unwrap_or(i64::MAX);
    page.rows
        .retain(|r| r["sequence"].as_i64().is_some_and(|s| s < before));
    if page.rows.len() > 100 {
        page.rows.drain(..page.rows.len() - 100);
        page.before = page.rows.first().and_then(|r| r["sequence"].as_i64());
    }
    if command["scopeSessionId"].is_string() && command["memberId"].is_string() {
        page.show_previews();
    }
    // Tool bodies are loaded on demand, not retained by the long poll.
    page.parts = Vec::new();
    page.previews = Default::default();
    page.dsh_inputs = Vec::new();
    page.dsh_last_output = Default::default();
    page.dsh_settlements = Default::default();
}

/// Both transports feed the same DSH cursor and public event projection.
#[cfg(any(unix, all(windows, feature = "debug-control")))]
struct DshPages {
    page: Page,
    before: Option<i64>,
    cut: Option<i64>,
    tool: bool,
}

#[cfg(any(unix, all(windows, feature = "debug-control")))]
impl DshPages {
    fn new(cmd: &Value) -> Self {
        Self {
            page: Page::default(),
            tool: cmd["action"] == "attempt.tool.read",
            before: cmd["beforeActivitySequence"].as_i64().map(|s| s - 1),
            cut: None,
        }
    }
    fn request(&self, session: &str) -> Value {
        let mut args = json!({"address":{"kind":"session","sessionId":session},"maxMessages":25});
        if let Some(seq) = self.before {
            args["beforeSeq"] = json!(seq);
        }
        if let Some(seq) = self.cut {
            args["throughSeq"] = json!(seq);
        }
        args
    }
    fn accept(&mut self, cmd: &Value, result: Value) -> Result<bool, String> {
        let records = result["records"]
            .as_array()
            .ok_or("history_invalid_records")?;
        self.cut = result["cursor"].as_i64();
        let mut min = None;
        for r in records.iter().filter(|r| r["type"] == "event") {
            if let Some(seq) = self.page.dsh(&r["event"]) {
                min = Some(min.map_or(seq, |old: i64| old.min(seq)));
            }
        }
        let more = result["hasMore"].as_bool().ok_or("history_invalid_page")?;
        let found = self
            .page
            .parts
            .iter()
            .any(|p| cmd["itemId"] == p.item && cmd["part"] == p.part);
        if !more || (!self.tool && !self.page.rows.is_empty()) || (self.tool && found) {
            self.page.before = if more { min } else { None };
            self.page.dsh_phases();
            return Ok(true);
        }
        let next = min.ok_or("history_invalid_cursor")? - 1;
        if self.before.is_some_and(|b| next >= b) {
            return Err("history_invalid_cursor".into());
        }
        self.before = Some(next);
        self.page.rows.clear();
        self.page.parts.clear();
        Ok(false)
    }
}

async fn read_official(catalog: &Path, command: &Value, attempt: &Value) -> Result<Page, String> {
    #[cfg(unix)]
    return reader::read(catalog, command, attempt).await;
    #[cfg(all(windows, feature = "debug-control"))]
    return windows_bound::read(catalog, command, attempt).await;
    #[cfg(all(not(unix), not(all(windows, feature = "debug-control"))))]
    {
        let _ = (catalog, command, attempt);
        Err("history_platform_unsupported".into())
    }
}

pub(crate) async fn enrich(
    catalog: &Path,
    command: &Value,
    response: &mut Value,
    poll: Option<&mut AttemptHistoryPoll>,
) -> Result<(), String> {
    if command["action"] == "attempt.read" && command.get("beforeCommunicationSequence").is_some() {
        return Ok(());
    }
    let tool = command["action"] == "attempt.tool.read";
    let attempt = if tool {
        response
            .as_object_mut()
            .and_then(|r| r.remove("_historyAttempt"))
            .unwrap_or(Value::Null)
    } else {
        response["attempt"].clone()
    };
    let source = &attempt["historySource"];
    let live = source["driver"] == "antigravity" && source["reason"] == "liveOnly";
    if source["kind"] != "official" && !live {
        if let Some(poll) = poll {
            poll.snapshot = None;
        }
        if !tool {
            match (source.is_null(), attempt["registration"]["kind"].as_str()) {
                (true, Some(driver @ ("pi" | "codex" | "dsh" | "custom"))) => {
                    let reason = if matches!(driver, "pi" | "codex") {
                        "legacyEphemeral"
                    } else {
                        "legacyUnbound"
                    };
                    response["attempt"]["historySource"] =
                        json!({"kind":"unavailable","driver":driver,"reason":reason});
                }
                (false, _)
                    if source["reason"] == "pending"
                        && matches!(attempt["status"].as_str(), Some("failed" | "cancelled")) =>
                {
                    response["attempt"]["historySource"]["reason"] = json!("missing");
                }
                _ => {}
            }
        }
        return Ok(());
    }
    let direct;
    let result = if live {
        if let Some(poll) = poll {
            poll.snapshot = None;
        }
        #[cfg(unix)]
        {
            let Some(mut page) =
                super::antigravity::snapshot(command, source["sessionId"].as_str().unwrap_or(""))
            else {
                return Ok(());
            };
            prepare_page(&mut page, command, tool);
            direct = Ok(page);
        }
        #[cfg(not(unix))]
        {
            direct = Err("history_platform_unsupported".into());
        }
        &direct
    } else if let Some(poll) = poll.filter(|_| !tool) {
        poll.page(command, &attempt, read_official(catalog, command, &attempt))
            .await
    } else {
        let mut result = read_official(catalog, command, &attempt).await;
        if let Ok(page) = &mut result {
            prepare_page(page, command, tool);
        }
        direct = result;
        &direct
    };
    let page = match result {
        Ok(page) => page,
        Err(original) => {
            let reason = if original.contains("Permission denied") || original.contains("forbidden")
            {
                "accessDenied"
            } else if original.contains("unsupported") || original.contains("method-not-found") {
                "unsupported"
            } else if original.contains("No such file")
                || original.contains("missing")
                || original.contains("not-found")
            {
                "missing"
            } else {
                "sourceError"
            };
            let mut view = source.clone();
            view["kind"] = json!("unavailable");
            view["reason"] = json!(reason);
            view["detail"] = json!(original);
            if tool {
                response["historySource"] = view;
            } else {
                response["attempt"]["historySource"] = view;
            }
            return Ok(());
        }
    };
    if tool {
        let item = command["itemId"].as_str().ok_or("history_item_missing")?;
        let part = command["part"].as_str().ok_or("history_part_missing")?;
        let body = page
            .parts
            .iter()
            .find(|p| p.item == item && p.part == part)
            .map(|p| p.text.clone());
        let (shown, next) = tool_parts::source_page(body, command["offset"].as_i64().unwrap_or(0))?;
        response["available"] = json!(shown.is_some());
        response["text"] = json!(shown.unwrap_or_default());
        response["nextOffset"] = json!(next);
        return Ok(());
    }
    let mut rows = page.rows.clone();
    if source["driver"] == "dsh"
        && rows.is_empty()
        && matches!(attempt["status"].as_str(), Some("failed" | "cancelled"))
        && command.get("beforeActivitySequence").is_none()
    {
        // This fallback is one bounded terminal row, not a vendor cursor.
        rows.extend(
            response["activity"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| row["source"] == "achbit.incompleteAcpOutput")
                .cloned(),
        );
    }
    if source["driver"] == "codex" {
        fill_observed_times(&mut rows, &response["activity"]);
    }
    // Host-owned evidence reads remain separately queryable alongside vendor activity.
    let evidence = response["activity"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| {
            r["itemId"]
                .as_str()
                .is_some_and(|id| id.starts_with("evidence:"))
        })
        .cloned()
        .collect::<Vec<_>>();
    response["hostActivity"] = json!(evidence);
    response["activity"] = json!(rows);
    response["nextBeforeActivitySequence"] = json!(page.before);
    if let Some(id) = &page.delivery {
        response["attempt"]["deliveryItemId"] = json!(id);
    }
    response["activityCursor"] = json!(format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(
                &response["task"],
                &response["activity"],
                &response["hostActivity"],
                &response["fileApprovals"],
                &response["communications"],
                &response["nextBeforeCommunicationSequence"]
            ))
            .map_err(|e| e.to_string())?
        )
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)]
    async fn official_wait_ignores_bus_wakes_and_refreshes_while_vendor_is_active() {
        let start = Instant::now();
        let mut poll = AttemptHistoryPoll::new(start + Duration::from_secs(25));
        let command = json!({"projectId":"p","scopeSessionId":"owner","memberId":"w","taskId":"t"});
        let mut attempt = json!({"id":"a","status":"running","registration":{"kind":"pi"},
           "historySource":{"kind":"official","driver":"pi","sessionId":"vendor","file":"real.jsonl"}});
        let calls = std::cell::Cell::new(0);
        let published = std::cell::Cell::new(1);
        let vendor = || async {
            calls.set(calls.get() + 1);
            Ok(Page {
                rows: vec![json!({"sequence":published.get()})],
                ..Page::default()
            })
        };
        assert_eq!(
            poll.page(&command, &attempt, vendor())
                .await
                .as_ref()
                .unwrap()
                .rows[0]["sequence"],
            1
        );
        let refresh = poll.refresh_at().unwrap();
        assert_eq!(refresh, start + OFFICIAL_REFRESH_INTERVAL);
        published.set(2);
        for _ in 0..500 {
            assert_eq!(
                poll.page(&command, &attempt, vendor())
                    .await
                    .as_ref()
                    .unwrap()
                    .rows[0]["sequence"],
                1
            );
        }
        assert_eq!(calls.get(), 1);
        tokio::time::advance(OFFICIAL_REFRESH_INTERVAL).await;
        assert_eq!(
            poll.page(&command, &attempt, vendor())
                .await
                .as_ref()
                .unwrap()
                .rows[0]["sequence"],
            2
        );
        assert_eq!(calls.get(), 2);
        attempt["status"] = json!("succeeded");
        assert!(poll.page(&command, &attempt, vendor()).await.is_ok());
        assert_eq!(calls.get(), 3);
        assert!(poll.refresh_at().is_none());
        // An attempted cross-scope reuse can never return the cached page,
        // even when the new read times out.
        let mut other = command.clone();
        other["scopeSessionId"] = json!("different");
        let deadline = poll.deadline;
        let result = poll.page(&other, &attempt, std::future::pending()).await;
        assert_eq!(result.as_ref().err().unwrap(), "history_reader_timeout");
        assert_eq!(Instant::now(), deadline);
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_official_refresh_keeps_same_source_page_and_reprojects_host_receipts() {
        let start = Instant::now();
        let deadline = start + Duration::from_secs(5);
        let mut poll = AttemptHistoryPoll::new(deadline);
        let cmd = json!({"action":"attempt.read","projectId":"p","scopeSessionId":"owner","memberId":"w","taskId":"t"});
        let attempt = json!({"id":"a","status":"running","registration":{"kind":"codex"},
          "historySource":{"kind":"official","driver":"codex","sessionId":"vendor","turnId":"turn"}});
        let row = json!({"sequence":1,"kind":"tool","itemId":"vendor:item"});
        assert!(poll
            .page(&cmd, &attempt, async {
                Ok(Page {
                    rows: vec![row.clone()],
                    ..Page::default()
                })
            })
            .await
            .is_ok());
        let receipt = |letter: &str| json!({"attempt":attempt,"task":{"id":"t"},"activity":[],"communications":[letter]});
        let mut before = receipt("first");
        enrich(Path::new("/unused"), &cmd, &mut before, Some(&mut poll))
            .await
            .unwrap();
        let mut after = receipt("next");
        enrich(Path::new("/unused"), &cmd, &mut after, Some(&mut poll))
            .await
            .unwrap();
        assert_eq!(after["activity"][0], row);
        assert_eq!(after["communications"], json!(["next"]));
        assert_ne!(before["activityCursor"], after["activityCursor"]);
        tokio::time::advance(OFFICIAL_REFRESH_INTERVAL).await;
        let preserved = poll
            .page(&cmd, &attempt, std::future::pending())
            .await
            .as_ref()
            .unwrap();
        assert_eq!(preserved.rows[0], row);
        assert_eq!(Instant::now(), deadline);
    }

    #[test]
    fn codex_replay_keeps_a_notice_separate_from_the_unique_delivery() {
        let answer = json!({"id":"reply","type":"agentMessage","text":"Original"});
        let notice = json!({"id":"alert","type":"agentMessage","text":"Later","phase":"final_answer","delivery":"async"});
        let mut thread =
            json!({"id":"s","turns":[{"id":"t","status":"completed","items":[answer,notice]}]});
        let replay = |thread: &Value| {
            let mut page = Page::default();
            page.codex(thread, "s", "t")?;
            Ok::<_, String>(page)
        };
        let page = replay(&thread).unwrap();
        assert_eq!(page.delivery.as_deref(), Some("reply"));
        assert_eq!(page.rows.len(), 2);
        thread["turns"][0]["items"] = json!([answer, answer, notice]);
        assert_eq!(replay(&thread).unwrap().rows.len(), 2);
        thread["turns"][0]["items"][1]["text"] = json!("inconsistent");
        assert!(replay(&thread).is_err());
        thread["turns"][0]["items"] = json!([answer]);
        thread["turns"][0]["error"] = json!({"message":"not successful"});
        assert!(replay(&thread).unwrap().delivery.is_none());
        thread["turns"][0]["error"] = Value::Null;
        for text in ["", "   "] {
            thread["turns"][0]["items"] =
                json!([answer,{"id":"empty","type":"agentMessage","text":text}]);
            assert!(replay(&thread).unwrap().delivery.is_none());
        }
        let copy = thread["turns"][0].clone();
        thread["turns"].as_array_mut().unwrap().push(copy);
        assert!(replay(&thread).is_err());
    }

    #[test]
    fn source_messages_keep_distinct_ids_and_exclude_unbound_turns() {
        let mut p = Page::default();
        let thread = json!({"id":"t","turns":[{"id":"other","items":[{"id":"private","type":"agentMessage","text":"another attempt"}]},
            {"id":"bound","status":"completed","items":[{"id":"a","type":"agentMessage","phase":"commentary","text":"same"},{"id":"b","type":"agentMessage","text":"same"}]}]});
        p.codex(&thread, "t", "bound").unwrap();
        assert_eq!(p.rows.len(), 2);
        assert_eq!(
            (&p.rows[0]["itemId"], &p.rows[1]["itemId"]),
            (&json!("a"), &json!("b"))
        );
        assert_eq!(p.delivery.as_deref(), Some("b"));
        let observed = json!([
            {"itemId":"a","kind":"tool","createdAt":"wrong kind"},
            {"itemId":"a","kind":"message","createdAt":"first observation"},
            {"itemId":"a","kind":"message","createdAt":"last observation"}
        ]);
        fill_observed_times(&mut p.rows, &observed);
        assert_eq!(p.rows[0]["createdAt"], "first observation");
        assert!(p.rows[1]["createdAt"].is_null());
        assert!(p.codex(&thread, "foreign", "bound").is_err());
    }
    #[test]
    fn official_dsh_turns_separate_completed_plain_answers_from_tool_text_and_lookalike_inputs() {
        let mut p = Page::default();
        let assistant = |seq, turn, content: Value| {
            json!({"seq":seq,"type":"assistant/message","time":seq,
            "data":{"turn":turn,"message":{"id":format!("assistant-{seq}"),"content":content}}})
        };
        let end = |seq, turn, reason| json!({"seq":seq,"type":"turn/end","time":seq,"data":{"turn":turn,"reason":{"kind":reason}}});
        let start =
            |seq, turn| json!({"seq":seq,"type":"turn/start","time":seq,"data":{"turn":turn}});
        let user = |seq, kind| json!({"seq":seq,"type":"user/message","time":seq,"data":{"source":{"kind":kind},"content":[{"type":"text","text":"do not attribute raw input"}]}});
        let events = [
            start(0, 1),
            user(1, "user"),
            assistant(
                2,
                1,
                json!([{"type":"text","text":"working"},{"type":"tool-call","id":"c"}]),
            ),
            assistant(3, 1, json!([{"type":"text","text":"final one"}])),
            end(4, 1, "completed"),
            start(5, 2),
            user(6, "user"),
            assistant(7, 2, json!([{"type":"text","text":"only a candidate"}])),
            end(8, 2, "aborted"),
            start(9, 3),
            user(10, "system"),
            end(11, 3, "completed"),
            start(12, 4),
            user(13, "user"),
            assistant(
                14,
                4,
                json!([{"type":"text","text":"no final"},{"type":"tool-call","id":"d"}]),
            ),
            end(15, 4, "completed"),
        ];
        // SDK page order is not used to infer which text is the final answer.
        for row in events.iter().rev() {
            p.dsh(row);
        }
        p.dsh_phases();
        let of = |phase| {
            p.rows
                .iter()
                .filter(|r| r["phase"] == phase)
                .map(|r| r["vendorTurn"].as_i64().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(of("final"), vec![1]);
        assert_eq!(of("turnStart"), vec![4, 2]);
        assert!(of("candidate").is_empty());
    }

    #[test]
    fn member_tool_previews_follow_the_official_call_across_pages_and_exclude_mail_and_results() {
        let mut page = Page::default();
        for (seq, call, name, args) in [
            (
                1,
                "file",
                "mcp__achbit-member__write_file",
                json!({"path":"docs/a.md","content":"private body"}),
            ),
            (2, "query", "grep", json!({"pattern":"needle"})),
            (
                2,
                "files",
                "glob",
                json!({"pattern":"**/*","path":"private"}),
            ),
            (
                3,
                "mail",
                "project_mailbox",
                json!({"query":"internal mail","text":"private"}),
            ),
        ] {
            page.dsh(&json!({"seq":seq,"type":"tool/call","data":{"callId":call,"name":name,"arguments":args.to_string()}}));
        }
        page.dsh(&json!({"seq":4,"type":"tool/result","data":{"message":{"toolCallId":"file","content":[{"type":"text","text":"result body"}]}}}));
        page.codex(&json!({"id":"thread","turns":[{"id":"turn","items":[{"id":"cmd","type":"commandExecution","command":"echo file\npwd","status":"completed"}]}]}),"thread","turn").unwrap();
        page.pi(&json!([{"role":"assistant","content":[{"type":"toolCall","name":"read","id":"reader","arguments":{"path":"pi.txt"}}]}])).unwrap();
        // The input itself fell on the preceding page; its completion retains only its public target.
        page.rows.remove(0);
        page.show_previews();
        let find = |key: &str| page.rows.iter().find(|row| row["itemId"] == key).unwrap();
        assert_eq!(find("file")["inputPreview"], "docs/a.md");
        assert_eq!(find("query")["inputPreview"], "needle");
        assert_eq!(find("files")["inputPreview"], "**/*");
        assert_eq!(find("cmd")["commandPreview"], "echo file…");
        assert_eq!(find("reader")["inputPreview"], "pi.txt");
        assert!(find("mail").get("inputPreview").is_none());
        let raw = serde_json::to_string(&page.rows).unwrap();
        assert!(!raw.contains("body") && !raw.contains("internal mail"));
    }

    #[test]
    fn dsh_and_pi_pair_semantic_tool_parts_without_private_blocks() {
        let mut p = Page::default();
        p.dsh(&json!({"seq":2,"type":"tool/call","data":{"callId":"c","name":"read","arguments":"{\"path\":\"x\"}"}}));
        p.dsh(&json!({"seq":3,"type":"tool/result","data":{"message":{"source":{"callId":"c"},"content":[{"type":"thinking","text":"private"},{"type":"text","text":"A\nB"}]}}}));
        assert_eq!(p.parts.len(), 2);
        assert_eq!(p.parts[0].item, p.parts[1].item);
        assert_eq!(p.parts[1].text, "A\nB");
        p.pi(&json!([{"role":"user","content":"check"},{"role":"assistant","content":[{"type":"text","text":"checking"},{"type":"toolCall","id":"tool-2","name":"list","arguments":{}}]},{"role":"toolResult","toolCallId":"tool-2","content":[{"type":"text","text":"yes"}]}])).unwrap();
        assert_eq!(p.rows[2]["role"], "user");
        assert_eq!(p.parts[2].item, p.parts[3].item);
        assert_eq!(p.parts[3].text, "yes");
    }
}

#[cfg(all(windows, feature = "debug-control"))]
#[test]
#[ignore = "requires an installed pinned official Pi and two vendor-seeded Windows fixtures"]
fn windows_official_pi_cold_projection() {
    use achbit_kernel_runtime::workspace_sandbox::windows::codex_probe::run_pi_history;
    use std::path::PathBuf;
    use tokio::io::{split, BufReader};
    let fixture = PathBuf::from(std::env::var_os("ACHBIT_TEST_PI_HISTORY_MANIFEST").unwrap());
    let entry = PathBuf::from(std::env::var_os("ACHBIT_TEST_PI_HISTORY_ENTRY").unwrap());
    let node = PathBuf::from(std::env::var_os("ACHBIT_TEST_PI_HISTORY_NODE").unwrap());
    let files: Vec<Value> = serde_json::from_slice(&std::fs::read(&fixture).unwrap()).unwrap();
    assert_eq!(files.len(), 2);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let workspace = fixture.parent().unwrap().join("project");
    let area = tempfile::tempdir().unwrap();
    let command =
        json!({"action":"attempt.read","projectId":"p","scopeSessionId":"a","memberId":"pi"});
    for (i, source) in files.iter().enumerate() {
        let case = area.path().join(format!("case-{i}"));
        let scratch = case.join("scratch");
        std::fs::create_dir_all(&scratch).unwrap();
        let file = PathBuf::from(source["file"].as_str().unwrap());
        assert!(file.starts_with(fixture.parent().unwrap()));
        let expected = source["id"].as_str().unwrap();
        let own = source["key"].as_str().unwrap();
        let neighbor = files[1 - i]["key"].as_str().unwrap();
        let original = std::fs::read(&file).unwrap();
        let command = &command;
        run_pi_history(
            &node,
            &entry,
            &original,
            &workspace,
            &scratch,
            runtime.handle().clone(),
            |stream| async move {
                let (input, output) = split(stream);
                let mut wire = super::protocol::Wire::new(Kind::Pi, BufReader::new(input), output);
                wire.read_limit = 16 * 1024 * 1024;
                wire.initialize().await?;
                let expected_state = wire.request("get_state", json!({}), false).await?;
                if expected_state["sessionId"] != expected {
                    return Err("history_session_mismatch".into());
                }
                let response = wire.request("get_messages", json!({}), false).await?;
                let mut page = Page::default();
                page.pi(&response["messages"])?;
                assert_eq!(page.rows.len() as u64, source["count"].as_u64().unwrap());
                assert!(page
                    .rows
                    .iter()
                    .all(|r| r["text"].as_str().unwrap().contains(own)));
                assert!(page
                    .rows
                    .iter()
                    .all(|r| !r["text"].as_str().unwrap().contains(neighbor)));
                if i == 0 {
                    let mut older = Page::default();
                    older.pi(&response["messages"])?;
                    prepare_page(&mut page, command, false);
                    assert_eq!(page.rows.len(), 100);
                    assert_eq!(page.before, Some(25));
                    let mut earlier = command.clone();
                    earlier["beforeActivitySequence"] = json!(page.before);
                    prepare_page(&mut older, &earlier, false);
                    assert_eq!(older.rows.len(), 24);
                    assert!(
                        older.rows.last().unwrap()["sequence"].as_i64().unwrap()
                            < page.before.unwrap()
                    );
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), original);
    }
}

#[cfg(test)]
mod delete_tests;
