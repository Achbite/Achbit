use super::TuiApp;
use crate::i18n::Language;
use serde_json::{json, Value};

fn history_query(command: &str, args: &str) -> Option<Value> {
    match command {
        "search" if !args.is_empty() => Some(json!({"action":"search","query":args})),
        // Keep all /search arguments literal, including queries that begin with numbers.
        "search-next" => {
            let (offset, query) = args.split_once(char::is_whitespace)?;
            let offset = offset.parse::<i64>().ok()?;
            let query = query.trim_start();
            (offset > 0 && !query.is_empty())
                .then(|| json!({"action":"search","query":query,"offset":offset}))
        }
        "around" => {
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

fn render_page(language: Language, query: &Value, page: &Value) -> String {
    let mut blocks = Vec::new();
    if page["truncated"] == true {
        blocks.push(language.text("tui.historyTruncated").to_owned());
    }
    if let Some(hits) = page["hits"].as_array() {
        if page["indexing"] == true {
            blocks.push(language.text("tui.historyBuilding").to_owned());
        }
        if hits.is_empty() {
            blocks.push(language.text("tui.historyEmpty").to_owned());
        }
        for hit in hits {
            let field = |key: &str| hit[key].as_str().unwrap_or_default();
            let mut block = format!(
                "{} · {}\n{}",
                field("title"),
                field("occurredAt"),
                field("snippet")
            );
            if hit["archived"] == true {
                block.push_str(&format!("\n{}", language.text("tui.historyArchived")));
            }
            if hit["pasteUnavailable"] == true {
                block.push_str(&format!(
                    "\n{}",
                    language.text("tui.historyPasteUnavailable")
                ));
            }
            block.push_str(&format!(
                "\n/around {} {}",
                field("sessionId"),
                field("messageId")
            ));
            blocks.push(block);
        }
        if let (Some(offset), Some(keywords)) =
            (page["nextOffset"].as_u64(), query["query"].as_str())
        {
            blocks.push(format!("/search-next {offset} {keywords}"));
        }
    } else if let Some(messages) = page["messages"].as_array() {
        for message in messages {
            let mut text = format!(
                "{} · {}\n{}",
                message["role"].as_str().unwrap_or_default(),
                message["occurredAt"].as_str().unwrap_or_default(),
                message["content"].as_str().unwrap_or_default()
            );
            if message["pasteUnavailable"] == true {
                text.push_str(&format!(
                    "\n{}",
                    language.text("tui.historyPasteUnavailable")
                ));
            }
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
    blocks
        .join("\n\n")
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

impl TuiApp {
    pub(super) async fn show_history(&mut self, command: &str, args: &str) {
        let language = self.host.language;
        let Some(query) = history_query(command, args) else {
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
        self.resource_preview = None;
        self.context_open = false;
        self.tasks_open = false;
        self.detail_scroll.set(0);
        self.detail_preview = Some(render_page(language, &query, &page));
        self.status = language.text("tui.detailStatus").into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Option<Value> {
        let (command, argument) = crate::conversation_input::slash_command(line)?;
        history_query(command, argument)
    }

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

    #[test]
    fn search_continues_at_the_returned_offset_with_literal_keywords() {
        let query = parse("/search\t　--offset 2 缓存  会话").unwrap();
        let page = json!({"hits":[{"sessionId":"session:a","messageId":"message:x",
            "snippet":"partial","pasteUnavailable":true,"archived":true}],"nextOffset":3});
        let output = render_page(Language::EnUs, &query, &page);
        assert!(output.contains(Language::EnUs.text("tui.historyPasteUnavailable")));
        assert!(output.contains(Language::EnUs.text("tui.historyArchived")));
        assert!(output.contains("/around session:a message:x"));
        let next = parse(output.lines().last().unwrap()).unwrap();
        assert_eq!(
            next,
            json!({"action":"search","offset":3,"query":"--offset 2 缓存  会话"})
        );
        let end = render_page(Language::EnUs, &next, &json!({"hits":[]}));
        assert_eq!(end, Language::EnUs.text("tui.historyEmpty"));
    }

    #[test]
    fn around_continues_the_selected_message_and_marks_incomplete_content() {
        let page = json!({"sessionId":"session:a","truncated":true,"messages":[
            {"messageId":"message:x","content":"partial","pasteUnavailable":true,"nextOffset":2400}
        ]});
        let query = parse("/around　session:a\tmessage:x").unwrap();
        let output = render_page(Language::ZhCn, &query, &page);
        assert!(output.contains(Language::ZhCn.text("tui.historyTruncated")));
        assert!(output.contains(Language::ZhCn.text("tui.historyPasteUnavailable")));
        assert_eq!(
            parse(output.lines().last().unwrap()),
            parse("/around session:a message:x 2400")
        );
        assert!(!output.contains("/search-next"));
    }

    #[test]
    fn invalid_pages_do_not_restart_or_change_the_search() {
        for line in [
            "/search-next",
            "/search-next 1",
            "/search-next -1 query",
            "/search-next 0 query",
            "/search-next 9223372036854775808 query",
            " /search-next 2 test",
            "/around a b -1",
        ] {
            assert!(parse(line).is_none(), "{line}");
        }
    }
}
