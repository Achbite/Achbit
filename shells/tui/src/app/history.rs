use super::TuiApp;
use serde_json::{json, Value};

fn parse(line: &str) -> Option<Value> {
    let (command, args) = line.split_once(' ')?;
    let args = args.trim();
    match command {
        "/search" if !args.is_empty() => Some(json!({"action":"search","query":args})),
        "/around" => {
            let mut words = args.split_whitespace();
            let session = words.next()?;
            let message = words.next()?;
            let offset = words.next().unwrap_or("0").parse::<u64>().ok()?;
            if words.next().is_some() {
                return None;
            }
            Some(json!({"action":"around","sessionId":session,"messageId":message,"offset":offset}))
        }
        _ => None,
    }
}

impl TuiApp {
    pub(super) async fn show_history(&mut self, line: &str) {
        let language = self.host.language;
        let Some(query) = parse(line) else {
            self.input_failed = true;
            self.status = language.text("tui.historyUsage").into();
            return;
        };
        let page = match self.client.conversation_history(&query).await {
            Ok(page) => page,
            Err(error) => {
                self.input_failed = true;
                self.status = error.to_string();
                return;
            }
        };
        let mut blocks = Vec::new();
        if let Some(hits) = page["hits"].as_array() {
            if page["indexing"] == true {
                blocks.push(language.text("tui.historyBuilding").to_owned());
            }
            if hits.is_empty() {
                blocks.push(language.text("tui.historyEmpty").to_owned());
            }
            for hit in hits {
                let field = |key: &str| hit[key].as_str().unwrap_or_default();
                blocks.push(format!(
                    "{} · {}\n{}\n/around {} {}",
                    field("title"),
                    field("occurredAt"),
                    field("snippet"),
                    field("sessionId"),
                    field("messageId")
                ));
            }
        } else if let Some(messages) = page["messages"].as_array() {
            for message in messages {
                let mut text = format!(
                    "{} · {}\n{}",
                    message["role"].as_str().unwrap_or_default(),
                    message["occurredAt"].as_str().unwrap_or_default(),
                    message["content"].as_str().unwrap_or_default()
                );
                if let Some(offset) = message["nextOffset"].as_u64() {
                    text.push_str(&format!(
                        "\n/around {} {} {offset}",
                        page["sessionId"].as_str().unwrap_or_default(),
                        message["messageId"].as_str().unwrap_or_default()
                    ));
                }
                blocks.push(text);
            }
        }
        self.resource_preview = None;
        self.context_open = false;
        self.tasks_open = false;
        self.detail_scroll.set(0);
        self.detail_preview = Some(
            blocks
                .join("\n\n")
                .chars()
                .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                .collect(),
        );
        self.status = language.text("tui.detailStatus").into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_history_actions_keep_exact_source_and_selection() {
        assert_eq!(parse("/search 缓存 会话").unwrap()["query"], "缓存 会话");
        assert_eq!(
            parse("/around session:a message:x 120"),
            Some(json!({
                "action":"around","sessionId":"session:a","messageId":"message:x","offset":120
            }))
        );
        assert!(parse("/around session:a").is_none());
        assert!(parse("/around session:a message:x 1 other").is_none());
    }
}
