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
                        // A command may itself end with "reason: " or "itemId: ".
                        // Indent every line of a multiline field, including blank lines.
                        if value.contains('\n') {
                            lines.push(format!("{key}:\n  {}", value.replace('\n', "\n  ")));
                        } else {
                            lines.push(format!("{key}: {value}"));
                        }
                    }
                }
                let mut options = Vec::new();
                for (id, label) in [("accept", "Allow once"), ("decline", "Decline")] {
                    if p["availableDecisions"]
                        .as_array()
                        .is_none_or(|allowed| allowed.iter().any(|d| d == id))
                    {
                        options.push(option(id, label));
                    }
                }
                questions.push(card(lines.join("\n"), options, false, true)?);
            }
            (Kind::Codex, "item/tool/requestUserInput")
                if p["threadId"] == session && p["turnId"] == turn =>
            {
                for q in p["questions"].as_array().ok_or("Missing Codex questions")? {
                    if q["isSecret"] == true {
                        return Err("Private input requires the vendor interface".into());
                    }
                    let key = text(&q["id"])?.to_owned();
                    if keys.contains(&key) {
                        return Err("Repeated Codex question identifier".into());
                    }
                    keys.push(key);
                    let mut options = Vec::new();
                    for row in q["options"].as_array().into_iter().flatten() {
                        let label = text(&row["label"])?;
                        let mut choice = option(label, label);
                        if let Some(description) = row["description"].as_str() {
                            choice["description"] = json!(description);
                        }
                        options.push(choice);
                    }
                    let free = options.is_empty() || q["isOther"] == true;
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
            if let Some(i) = self
                .live_inputs
                .iter()
                .position(|i| i.wire == raw["params"]["requestId"])
            {
                let expired = self.live_inputs.remove(i);
                self.inbox
                    .as_ref()
                    .expect("owned input")
                    .finish_input(expired.ids, false)
                    .await?;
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
    fn codex_approval_preserves_field_boundaries_inside_multiline_values() {
        let mut request = json!({"method":"item/commandExecution/requestApproval","id":7,"params":{
            "threadId":"s","turnId":"t","command":"echo first\nitemId: literal"
        }});
        let prompt = |request: &Value| {
            let (_, cards) = Input::decode(Kind::Codex, request, "s", "t", true).unwrap();
            cards[0]["prompt"].as_str().unwrap().to_owned()
        };
        assert_eq!(
            prompt(&request),
            "Run command\ncommand:\n  echo first\n  itemId: literal"
        );
        let params = &mut request["params"];
        params["command"] = json!("echo first\n  indented\n\nreason: literal");
        params["cwd"] = json!("/work");
        params["reason"] = json!("Check\nitemId: still the reason");
        params["itemId"] = json!("audit-id");
        assert_eq!(
            prompt(&request),
            "Run command\ncommand:\n  echo first\n    indented\n  \n  reason: literal\ncwd: /work\nreason:\n  Check\n  itemId: still the reason\nitemId: audit-id"
        );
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
