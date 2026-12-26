//! Adapt blocking vendor requests to the same member attempt the bus can open.
use super::*;
use tokio::time::{Duration, Instant};

pub(super) struct Input {
    wire: Value,
    keys: Vec<String>,
    ids: Vec<String>,
    method: String,
    pub(super) deadline: Option<Instant>,
}

fn request_key(turn: &str, id: &Value) -> [u8; 32] {
    Sha256::digest(json!([turn, id]).to_string()).into()
}

pub(super) fn is_request(kind: Kind, v: &Value) -> bool {
    if v.get("id").is_none() {
        return false;
    }
    match kind {
        Kind::Pi => v["type"] == "extension_ui_request",
        Kind::Dsh | Kind::Codex => v["method"].is_string(),
        Kind::Custom => false,
    }
}
fn text(v: &Value) -> Result<&str, String> {
    v.as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 32768)
        .ok_or_else(|| "Invalid vendor question text".into())
}
fn card(prompt: String, options: Vec<Value>, free: bool, confirm: bool) -> Result<Value, String> {
    if prompt.trim().is_empty()
        || prompt.len() > 32768
        || options.len() > 128
        || (!free && options.is_empty())
    {
        return Err("Invalid vendor question".into());
    }
    Ok(
        json!({"kind":if confirm{"confirmation"}else{"question"},"prompt":prompt,"options":options,"allowFreeform":free}),
    )
}
fn option(id: &str, label: &str) -> Value {
    json!({"id":id,"label":label})
}
fn title(v: &Value) -> String {
    [v["title"].as_str(), v["message"].as_str()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
}
fn codex_list<'a>(request: &'a Value, key: &str) -> Result<Option<&'a [Value]>, String> {
    match &request[key] {
        Value::Null => Ok(None),
        Value::Array(items) => Ok(Some(items)),
        _ => Err(format!("Invalid Codex {key} list")),
    }
}
fn codex_flag(question: &Value, key: &str) -> Result<bool, String> {
    match question.get(key) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        _ => Err(format!("Invalid Codex {key} flag")),
    }
}
impl Input {
    fn decode(
        kind: Kind,
        v: &Value,
        session: &str,
        turn: &str,
        vendor: bool,
    ) -> Result<(Self, Vec<Value>), String> {
        if session.is_empty() || turn.is_empty() || !(v["id"].is_string() || v["id"].is_i64()) {
            return Err("No matching active vendor turn".into());
        }
        let method = text(&v["method"])?;
        let p = &v["params"];
        let mut questions = Vec::new();
        let mut keys = Vec::new();
        match (kind, method) {
            (Kind::Pi, "select" | "confirm" | "input" | "editor") => {
                let mut options = Vec::new();
                if method == "select" {
                    for row in v["options"].as_array().ok_or("Missing Pi options")? {
                        let label = text(row)?;
                        options.push(option(label, label));
                    }
                } else if method == "confirm" {
                    options = vec![option("yes", "Yes"), option("no", "No")];
                }
                questions.push(card(
                    title(v),
                    options,
                    matches!(method, "input" | "editor"),
                    method == "confirm",
                )?);
            }
            (Kind::Dsh, "session/request_permission") if p["sessionId"] == session => {
                let mut options = Vec::new();
                for opt in p["options"].as_array().ok_or("Missing ACP options")? {
                    options.push(option(text(&opt["optionId"])?, text(&opt["name"])?));
                }
                let label = p["toolCall"]["title"]
                    .as_str()
                    .or_else(|| p["toolCall"]["kind"].as_str())
                    .unwrap_or("Tool permission");
                let details = p["toolCall"]["locations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|location| location["path"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                questions.push(card(
                    if details.is_empty() {
                        label.to_owned()
                    } else {
                        format!("{label}\n{details}")
                    },
                    options,
                    false,
                    true,
                )?);
            }
            (
                Kind::Codex,
                "item/commandExecution/requestApproval" | "item/fileChange/requestApproval",
            ) if vendor && p["threadId"] == session && p["turnId"] == turn => {
                let operation = if method == "item/commandExecution/requestApproval" {
                    "Run command"
                } else {
                    "Apply file changes"
                };
                let mut lines = vec![operation.to_owned()];
                for key in ["command", "cwd", "grantRoot", "reason", "itemId"] {
                    if let Some(value) = p[key].as_str() {
                        lines.push(format!("{key}: {value}"));
                    }
                }
                let allowed = codex_list(p, "availableDecisions")?;
                let mut options = Vec::new();
                for (id, label) in [("accept", "Allow once"), ("decline", "Decline")] {
                    if allowed.is_none_or(|items| items.iter().any(|d| d == id)) {
                        options.push(option(id, label));
                    }
                }
                questions.push(card(lines.join("\n"), options, false, true)?);
            }
            (Kind::Codex, "item/tool/requestUserInput")
                if p["threadId"] == session && p["turnId"] == turn =>
            {
                for q in p["questions"].as_array().ok_or("Missing Codex questions")? {
                    if codex_flag(q, "isSecret")? {
                        return Err("Private input requires the vendor interface".into());
                    }
                    let key = text(&q["id"])?.to_owned();
                    if keys.contains(&key) {
                        return Err("Repeated Codex question identifier".into());
                    }
                    keys.push(key);
                    let mut options = Vec::new();
                    for row in codex_list(q, "options")?.unwrap_or_default() {
                        let label = text(&row["label"])?;
                        let mut choice = option(label, label);
                        if let Some(description) = row["description"].as_str() {
                            choice["description"] = json!(description);
                        }
                        options.push(choice);
                    }
                    let free = codex_flag(q, "isOther")? || options.is_empty();
                    questions.push(card(
                        text(&q["question"])?.to_owned(),
                        options,
                        free,
                        false,
                    )?);
                }
            }
            _ => return Err("Host capability unavailable for this session or turn".into()),
        }
        if questions.is_empty() || questions.len() > 32 {
            return Err("Invalid vendor question count".into());
        }
        let timeout = (kind == Kind::Pi)
            .then(|| v["timeout"].as_u64())
            .flatten()
            .filter(|ms| *ms > 0);
        let deadline = timeout.and_then(|ms| Instant::now().checked_add(Duration::from_millis(ms)));
        if let Some(ms) = timeout {
            let start = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_millis();
            let expires =
                i64::try_from(start + u128::from(ms)).map_err(|_| "Invalid question timeout")?;
            for q in &mut questions {
                q["expiresAtMs"] = json!(expires);
            }
        }
        Ok((
            Self {
                wire: v["id"].clone(),
                method: method.to_owned(),
                ids: Vec::new(),
                keys,
                deadline,
            },
            questions,
        ))
    }

    fn response(&self, answers: &[String]) -> Value {
        let answer = &answers[0];
        match self.method.as_str() {
            "select" | "input" | "editor" => {
                json!({"type":"extension_ui_response","id":self.wire,"value":answer})
            }
            "confirm" => {
                json!({"type":"extension_ui_response","id":self.wire,"confirmed":answer=="yes"})
            }
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                json!({"jsonrpc":"2.0","id":self.wire,"result":{"decision":answer}})
            }
            "session/request_permission" => {
                json!({"jsonrpc":"2.0","id":self.wire,"result":{"outcome":{"outcome":"selected","optionId":answer}}})
            }
            _ => {
                let values: serde_json::Map<String, Value> = self
                    .keys
                    .iter()
                    .zip(answers)
                    .map(|(key, s)| (key.clone(), json!({"answers":[s]})))
                    .collect();
                json!({"jsonrpc":"2.0","id":self.wire,"result":{"answers":values}})
            }
        }
    }
}
impl<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin> Wire<R, W> {
    pub(super) async fn close_inputs(&mut self) -> Result<(), String> {
        for input in std::mem::take(&mut self.live_inputs) {
            self.inbox
                .as_ref()
                .expect("owned input")
                .finish_input(input.ids, false)
                .await?;
        }
        Ok(())
    }
    pub(super) async fn flush_inputs(&mut self) -> Result<(), String> {
        let mut index = 0;
        while index < self.live_inputs.len() {
            let input = &self.live_inputs[index];
            let inbox = self.inbox.as_ref().expect("owned input");
            if input.deadline.is_some_and(|d| d <= Instant::now()) {
                let expired = self.live_inputs.remove(index);
                inbox.finish_input(expired.ids, false).await?;
                continue;
            }
            if let Some(answers) = inbox.answers(input.ids.clone()).await? {
                let result = input.response(&answers);
                self.send(result).await?;
                let sent = self.live_inputs.remove(index);
                self.inbox
                    .as_ref()
                    .expect("owned input")
                    .finish_input(sent.ids, true)
                    .await?;
            } else {
                index += 1
            }
        }
        Ok(())
    }
    pub(super) async fn service_input(&mut self, raw: &Value) -> Result<bool, String> {
        if self.kind == Kind::Codex
            && raw["method"] == "serverRequest/resolved"
            && raw["params"]["threadId"] == self.session
        {
            let request = &raw["params"]["requestId"];
            // Requests can arrive before the turn/start response. A withdrawal
            // during that window must never reach the member's decision queue.
            if self.starting_codex_turn {
                self.pending.retain(|frame| {
                    let withdrawn = is_request(Kind::Codex, frame)
                        && frame["params"]["threadId"] == self.session
                        && frame["id"] == *request;
                    if withdrawn {
                        if let Some(turn) = frame["params"]["turnId"].as_str() {
                            self.withdrawn.insert(request_key(turn, request));
                        }
                        self.pending_bytes -= frame.to_string().len();
                    }
                    !withdrawn
                });
            }
            if let Some(i) = self.live_inputs.iter().position(|i| i.wire == *request) {
                let expired = self.live_inputs.remove(i);
                self.withdrawn.insert(request_key(&self.turn, request));
                self.inbox
                    .as_ref()
                    .expect("owned input")
                    .finish_input(expired.ids, false)
                    .await?;
            }
            if self.withdrawn.len() > 1024 {
                return Err("external_agent_event_buffer_full".into());
            }
            return Ok(true);
        }
        if !is_request(self.kind, raw) {
            return Ok(false);
        }
        let method = raw["method"].as_str().unwrap_or("");
        if self.kind == Kind::Pi && !matches!(method, "select" | "confirm" | "input" | "editor") {
            return Ok(true);
        }
        let id = &raw["id"];
        if self.kind == Kind::Codex
            && raw["params"]["threadId"] == self.session
            && raw["params"]["turnId"] == self.turn
            && !self.withdrawn.is_empty()
            && self.withdrawn.contains(&request_key(&self.turn, id))
        {
            return Ok(true);
        }
        if self.owned() && self.live_inputs.len() < 32 {
            if let Ok((mut input, questions)) = Input::decode(
                self.kind,
                raw,
                &self.session,
                &self.turn,
                self.vendor_execution,
            ) {
                input.ids = self
                    .inbox
                    .as_ref()
                    .expect("owned input")
                    .open_input(
                        self.session.clone(),
                        self.turn.clone(),
                        id.clone(),
                        questions,
                    )
                    .await?;
                self.live_inputs.push(input);
                return Ok(true);
            }
        }
        let reply = match (self.kind, method) {
            (Kind::Pi, _) => json!({"type":"extension_ui_response","id":id,"cancelled":true}),
            (Kind::Dsh, "session/request_permission") => {
                json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}})
            }
            (
                Kind::Codex,
                "item/commandExecution/requestApproval" | "item/fileChange/requestApproval",
            ) => json!({"jsonrpc":"2.0","id":id,"result":{"decision":"decline"}}),
            (Kind::Codex, "item/permissions/requestApproval") => {
                json!({"jsonrpc":"2.0","id":id,"result":{"permissions":{}}})
            }
            _ => {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Host capability unavailable for this request"}})
            }
        };
        self.send(reply).await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_malformed_decisions_cannot_offer_an_approval() {
        let mut request = json!({"method":"item/commandExecution/requestApproval","id":9,
            "params":{"threadId":"s","turnId":"t","command":"pwd"}});
        let decode = |v: &Value| Input::decode(Kind::Codex, v, "s", "t", true);
        let (_, cards) = decode(&request).unwrap();
        assert_eq!(cards[0]["options"][0]["id"], "accept");
        assert_eq!(cards[0]["options"][1]["id"], "decline");
        request["params"]["availableDecisions"] = Value::Null;
        assert_eq!(decode(&request).unwrap().1, cards);
        for decisions in [json!("decline"), json!({"id":"decline"}), json!([])] {
            request["params"]["availableDecisions"] = decisions;
            assert!(decode(&request).is_err());
        }
    }

    #[test]
    fn codex_malformed_question_does_not_enable_free_text_or_reveal_private_input() {
        let request = json!({"method":"item/tool/requestUserInput","id":9,
        "params":{"threadId":"s","turnId":"t","questions":[
            {"id":"one","question":"First"},
            {"id":"two","question":"Second","options":[{"label":"A"}],"isSecret":false,"isOther":true}
        ]}});
        let decode = |v: &Value| Input::decode(Kind::Codex, v, "s", "t", true);
        let (_, cards) = decode(&request).unwrap();
        assert_eq!(cards[0]["allowFreeform"], true);
        assert_eq!(cards[1]["allowFreeform"], true);
        assert_eq!(cards[1]["options"][0]["id"], "A");
        for (key, value) in [
            ("isSecret", json!("true")),
            ("isSecret", Value::Null),
            ("isOther", json!(1)),
            ("options", json!({"label":"A"})),
        ] {
            let mut invalid = request.clone();
            invalid["params"]["questions"][1][key] = value;
            assert!(decode(&invalid).is_err(), "{key}");
        }
    }

    #[tokio::test]
    async fn cancellation_stops_an_accepted_approval_before_vendor_delivery() {
        use crate::collaboration;
        use crate::external_agent::{protocol_inbox_tests::codex_member, Run};

        let (st, job) = codex_member(Path::new("codex"));
        let root = st.c.parent().unwrap();
        let mut wire = Wire::new(Kind::Codex, tokio::io::empty(), Vec::new());
        wire.inbox = Some(inbox::Inbox::new(&Run {
            job: &job,
            home: root.into(),
            catalog: &st.c,
            session: &st.s,
            settings: root,
            cancel: tokio::sync::watch::channel(false).1,
        }));
        wire.vendor_execution = true;
        wire.session = "vendor".into();
        wire.turn = "turn".into();
        wire.bind(json!({"driver":"codex","turnId":"turn"}))
            .await
            .unwrap();
        for id in ["sent", "cancelled"] {
            let request = json!({"id":id,"method":"item/commandExecution/requestApproval",
                "params":{"threadId":"vendor","turnId":"turn","itemId":id,"command":"pwd"}});
            assert!(wire.service_input(&request).await.unwrap());
            let snapshot = st.run_command(
                json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
                false,
            );
            let mut answer = snapshot["pendingVendorInputs"][0].clone();
            assert_eq!(answer["vendorRequestId"], id);
            answer["action"] = json!("vendor.input.respond");
            answer["projectId"] = json!("p");
            answer["requestId"] = json!(format!("answer-{id}"));
            answer["response"] = json!("accept");
            let receipt = st.run_command(answer.clone(), false);
            if id == "cancelled" {
                let cancel = json!({"action":"task.cancel","requestId":"stop","projectId":"p",
                    "taskId":job.task_id,"scopeSessionId":"a"});
                let stopped = st.run_command(cancel.clone(), false);
                assert_eq!(stopped["cancelRequested"], true);
                assert_eq!(stopped, st.run_command(cancel, false));
            }
            assert_eq!(receipt, st.run_command(answer.clone(), false));
            answer["requestId"] = json!(format!("retry-{id}"));
            assert!(st.rejected(answer));
            wire.flush_inputs().await.unwrap();
            wire.flush_inputs().await.unwrap();
            let mut replies =
                serde_json::Deserializer::from_slice(&wire.output).into_iter::<Value>();
            assert_eq!(
                replies.next().unwrap().unwrap(),
                json!({"jsonrpc":"2.0","id":"sent","result":{"decision":"accept"}})
            );
            assert!(replies.next().is_none(), "approval sent after {id}");
        }
        collaboration::finish_external(&st.c, &st.s, &job, "cancelled", "Stopped").unwrap();
        let db = rusqlite::Connection::open(&st.c).unwrap();
        for (id, expected) in [("sent", "returned"), ("cancelled", "closed")] {
            let state: String = db
                .query_row(
                    "SELECT state FROM collab_vendor_inputs WHERE attempt=? AND data->>'$.vendorRequestId'=?",
                    [&job.attempt_id, id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(state, expected);
        }
    }

    #[test]
    fn codex_multi_question_preserves_each_field_and_approvals_use_offered_decisions() {
        let r = json!({"method":"item/tool/requestUserInput","id":9,"params":{"threadId":"s","turnId":"t","questions":[
            {"id":"one","question":"First","options":[{"label":"A"}]},{"id":"two","question":"Second","options":null}]}});
        let (input, cards) = Input::decode(Kind::Codex, &r, "s", "t", true).unwrap();
        assert_eq!(cards.len(), 2);
        assert_eq!(
            input.response(&["A".into(), "typed".into()]),
            json!({"jsonrpc":"2.0","id":9,"result":{"answers":{"one":{"answers":["A"]},"two":{"answers":["typed"]}}}})
        );
        assert!(Input::decode(Kind::Codex, &r, "s", "wrong", true).is_err());
        let mut private = r.clone();
        private["params"]["questions"][1]["isSecret"] = json!(true);
        assert!(Input::decode(Kind::Codex, &private, "s", "t", true).is_err());
        let request = json!({"method":"item/commandExecution/requestApproval","id":"9","params":{"threadId":"s","turnId":"t","command":"pwd","availableDecisions":["decline"]}});
        assert!(Input::decode(Kind::Codex, &request, "s", "t", false).is_err());
        let (input, cards) = Input::decode(Kind::Codex, &request, "s", "t", true).unwrap();
        assert_eq!(
            cards[0]["options"],
            json!([{"id":"decline","label":"Decline"}])
        );
        assert_eq!(
            input.response(&["decline".into()]),
            json!({"jsonrpc":"2.0","id":"9","result":{"decision":"decline"}})
        );
    }
}
