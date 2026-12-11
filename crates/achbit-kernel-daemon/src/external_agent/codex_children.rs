//! A spawned thread is identified by the vendor parent relation, never by a text or fork reference.
use super::*;
use std::collections::{HashSet, VecDeque};

fn relation(frame: &Value) -> Option<(&str, Vec<String>)> {
    let params = &frame["params"];
    match frame["method"].as_str()? {
        "thread/started" => {
            let thread = &params["thread"];
            let parent = thread["parentThreadId"]
                .as_str()
                .filter(|s| !s.is_empty())?;
            let child = thread["id"]
                .as_str()
                .filter(|s| !s.is_empty() && *s != parent)?;
            Some((parent, vec![child.to_owned()]))
        }
        "item/completed" => {
            let item = &params["item"];
            if item["type"] != "collabAgentToolCall"
                || item["tool"] != "spawnAgent"
                || item["status"] != "completed"
            {
                return None;
            }
            let parent = item["senderThreadId"].as_str().filter(|s| !s.is_empty())?;
            let children: Vec<_> = item["receiverThreadIds"]
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .filter(|s| !s.is_empty() && *s != parent)
                .map(str::to_owned)
                .collect();
            (!children.is_empty()).then_some((parent, children))
        }
        _ => None,
    }
}

impl<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin> Wire<R, W> {
    pub(super) async fn observe_codex_spawn(&mut self, frame: &Value) -> Result<(), String> {
        if let Some((parent, children)) = relation(frame) {
            self.codex_spawn_observed = true;
            if let Some(inbox) = &self.inbox {
                inbox.vendor_spawn(parent.to_owned(), children).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn finish_codex_children(&mut self) {
        if !self.owned() || !(self.codex_spawn_observed || self.official_subagents == Some(true)) {
            return;
        }
        // Older servers can reject the parent filter or never answer it. The stored
        // vendor root still supports native cascading deletion, and the turn is settled.
        if !matches!(
            tokio::time::timeout(
                std::time::Duration::from_secs(8),
                self.reconcile_codex_children()
            )
            .await,
            Ok(Ok(()))
        ) {
            eprintln!("external_agent_codex_child_catalog_unavailable");
        }
    }

    async fn reconcile_codex_children(&mut self) -> Result<(), String> {
        let mut parents = VecDeque::from([self.session.clone()]);
        let mut seen = HashSet::from([self.session.clone()]);
        while let Some(parent) = parents.pop_front() {
            let mut cursor = None::<String>;
            let mut cursors = HashSet::new();
            loop {
                let page = self
                    .request(
                        "thread/list",
                        json!({"parentThreadId":parent,
                    "sourceKinds":["subAgentThreadSpawn"],"cursor":cursor,"limit":100}),
                        false,
                    )
                    .await?;
                let rows = page["data"].as_array().ok_or("codex_child_list_invalid")?;
                let mut children = Vec::new();
                for thread in rows {
                    if thread["parentThreadId"].as_str() != Some(parent.as_str()) {
                        continue;
                    }
                    if let Some(id) = thread["id"].as_str().filter(|id| !id.is_empty()) {
                        if seen.insert(id.to_owned()) {
                            children.push(id.to_owned());
                        }
                    }
                }
                if !children.is_empty() {
                    if let Some(inbox) = &self.inbox {
                        inbox.vendor_spawn(parent.clone(), children.clone()).await?;
                    }
                    parents.extend(children);
                }
                match page.get("nextCursor") {
                    Some(Value::Null) | None => break,
                    Some(Value::String(next))
                        if !next.is_empty() && cursors.insert(next.clone()) =>
                    {
                        cursor = Some(next.clone());
                    }
                    _ => return Err("codex_child_list_cursor_invalid".into()),
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    #[test]
    fn only_official_spawn_relations_admit_live_children() {
        let started = |thread: Value| json!({"method":"thread/started","params":{"thread":thread}});
        assert_eq!(
            relation(&started(
                json!({"id":"child","parentThreadId":"root","preview":"private"})
            )),
            Some(("root", vec!["child".into()]))
        );
        for frame in [
            started(json!({"id":"root"})),
            started(json!({"id":"side","forkedFromId":"root","attachedToThreadId":"root"})),
            started(json!({"id":"root","parentThreadId":"root"})),
        ] {
            assert!(relation(&frame).is_none());
        }
        let item = |tool: &str, status: &str| json!({"method":"item/completed","params":{"item":{"type":"collabAgentToolCall","tool":tool,"status":status,"senderThreadId":"root","receiverThreadIds":["child"]}}});
        assert!(relation(&item("spawnAgent", "completed")).is_some());
        assert!(relation(&item("spawnAgent", "failed")).is_none());
        assert!(relation(&item("sendInput", "completed")).is_none());
    }

    #[tokio::test]
    async fn child_catalog_pages_follow_only_matching_parents_and_unique_descendants() {
        let rows = [
            json!({"data":[{"id":"child","parentThreadId":"root"},{"id":"foreign","parentThreadId":"another"}],"nextCursor":"page-two"}),
            json!({"data":[{"id":"child","parentThreadId":"root"},{"id":"side","forkedFromId":"root"},{"id":"peer","parentThreadId":"root"}],"nextCursor":null}),
            json!({"data":[{"id":"grandchild","parentThreadId":"child"}]}),
            json!({"data":[]}),
            json!({"data":[]}),
        ];
        let script = rows
            .into_iter()
            .enumerate()
            .map(|(i, result)| json!({"id":i+1,"result":result}).to_string() + "\n")
            .collect::<String>();
        let mut wire = Wire::new(Kind::Codex, BufReader::new(script.as_bytes()), Vec::new());
        wire.session = "root".into();
        wire.reconcile_codex_children().await.unwrap();
        let requests = String::from_utf8(wire.output).unwrap();
        let params: Vec<Value> = requests
            .lines()
            .map(|line| {
                let frame: Value = serde_json::from_str(line).unwrap();
                assert_eq!(frame["method"], "thread/list");
                assert_eq!(
                    frame["params"]["sourceKinds"],
                    json!(["subAgentThreadSpawn"])
                );
                assert_eq!(frame["params"]["limit"], 100);
                frame["params"].clone()
            })
            .collect();
        assert_eq!(
            params
                .iter()
                .map(|p| p["parentThreadId"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["root", "root", "child", "peer", "grandchild"]
        );
        assert_eq!(params[0]["cursor"], Value::Null);
        assert_eq!(params[1]["cursor"], "page-two");
        assert!(params[2]["cursor"].is_null());
    }

    #[tokio::test]
    async fn child_catalog_rejects_repeated_cursors_and_unsupported_method() {
        for (script, expected) in [
            (
                vec![
                    json!({"id":1,"result":{"data":[],"nextCursor":"again"}}),
                    json!({"id":2,"result":{"data":[],"nextCursor":"again"}}),
                ],
                "codex_child_list_cursor_invalid",
            ),
            (
                vec![
                    json!({"id":1,"error":{"code":-32602,"message":"Unsupported parentThreadId"}}),
                ],
                "Unsupported parentThreadId",
            ),
        ] {
            let replies = script
                .into_iter()
                .map(|x| x.to_string() + "\n")
                .collect::<String>();
            let mut wire = Wire::new(Kind::Codex, BufReader::new(replies.as_bytes()), Vec::new());
            wire.session = "root".into();
            assert!(wire
                .reconcile_codex_children()
                .await
                .unwrap_err()
                .contains(expected));
        }
    }
}
