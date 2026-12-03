//! Extract tool-call payloads from the semantic fields of the registered protocol.
//! Model messages, opaque vendor metadata, replay and binary blocks are not read.
use super::{activity::item_id, protocol::Kind};
use crate::collaboration::tool_parts::{text, ToolPart};
use serde_json::{Map, Value};

fn fields(v: &Value, names: &[&str]) -> Option<Value> {
    let mut out = Map::new();
    for &k in names {
        if let Some(val) = v.get(k).filter(|v| !v.is_null()) {
            out.insert(k.into(), val.clone());
        }
    }
    (!out.is_empty()).then_some(Value::Object(out))
}
fn blocks(content: &Value) -> Option<String> {
    let blocks = content.as_array()?;
    let mut parts = Vec::new();
    for block in blocks {
        let block = if block["type"] == "content" {
            &block["content"]
        } else {
            block
        };
        match block["type"].as_str() {
            Some("text" | "inputText" | "output_text" | "input_text") => {
                if let Some(v) = block.get("text").filter(|v| v.is_string()).and_then(text) {
                    parts.push(v)
                }
            }
            Some("diff") => {
                if let Some(v) = fields(block, &["path", "oldText", "newText"])
                    .as_ref()
                    .and_then(text)
                {
                    parts.push(v)
                }
            }
            _ => {}
        }
    }
    (!parts.is_empty() || blocks.is_empty()).then(|| parts.join("\n"))
}
fn result(v: &Value) -> Option<String> {
    if let Some(v) = v.get("content").and_then(blocks) {
        return Some(v);
    }
    if let Some(v) = v.get("structuredContent") {
        return text(v);
    }
    v.as_str().and_then(|_| text(v))
}
fn add(rows: &mut Vec<ToolPart>, item: &str, part: &'static str, body: Option<String>) {
    if let Some(body) = body {
        rows.push(ToolPart {
            item: item.into(),
            part,
            text: body,
            append: false,
        })
    }
}
pub(super) fn extract(kind: Kind, session: &str, turn: &str, v: &Value) -> Vec<ToolPart> {
    let mut rows = Vec::new();
    match kind {
        Kind::Pi => {
            let Some(id) = item_id(&v["toolCallId"]) else {
                return rows;
            };
            match v["type"].as_str() {
                Some("tool_execution_start") => {
                    add(&mut rows, &id, "input", v.get("args").and_then(text))
                }
                Some("tool_execution_end") => {
                    add(&mut rows, &id, "output", v.get("result").and_then(result))
                }
                _ => {}
            }
        }
        Kind::Dsh
            if !session.is_empty()
                && v["method"] == "session/update"
                && v["params"]["sessionId"] == session =>
        {
            let u = &v["params"]["update"];
            if !matches!(
                u["sessionUpdate"].as_str(),
                Some("tool_call" | "tool_call_update")
            ) {
                return rows;
            }
            let Some(id) = item_id(&u["toolCallId"]) else {
                return rows;
            };
            add(
                &mut rows,
                &id,
                "input",
                u.get("rawInput").filter(|v| !v.is_null()).and_then(text),
            );
            // ACP's display content is authoritative. A structured raw result
            // is used only when the adapter supplies no displayable content.
            let out = u.get("content").and_then(blocks).or_else(|| {
                u.get("rawOutput")
                    .filter(|v| !v.is_null())
                    .and_then(|v| result(v).or_else(|| text(v)))
            });
            add(&mut rows, &id, "output", out);
        }
        Kind::Codex
            if !session.is_empty()
                && !turn.is_empty()
                && v["params"]["threadId"] == session
                && v["params"]["turnId"] == turn =>
        {
            let p = &v["params"];
            if v["method"] == "item/commandExecution/outputDelta" {
                if let (Some(id), Some(delta)) = (
                    item_id(&p["itemId"]),
                    p.get("delta").filter(|v| v.is_string()).and_then(text),
                ) {
                    rows.push(ToolPart {
                        item: id.into_owned(),
                        part: "output",
                        text: delta,
                        append: true,
                    });
                }
                return rows;
            }
            if !matches!(
                v["method"].as_str(),
                Some("item/started" | "item/completed")
            ) {
                return rows;
            }
            let i = &p["item"];
            let Some(id) = item_id(&i["id"]) else {
                return rows;
            };
            let (input, output) = match i["type"].as_str() {
                Some("commandExecution") => (
                    fields(i, &["command", "cwd"]).as_ref().and_then(text),
                    i.get("aggregatedOutput")
                        .filter(|v| v.is_string())
                        .and_then(text),
                ),
                Some("mcpToolCall") => (
                    i.get("arguments").and_then(text),
                    i.get("result")
                        .and_then(result)
                        .or_else(|| i["error"].get("message").and_then(text)),
                ),
                Some("dynamicToolCall") => (
                    i.get("arguments").and_then(text),
                    i.get("contentItems").and_then(blocks),
                ),
                Some("fileChange") => (i.get("changes").and_then(text), None),
                Some("webSearch") => (
                    fields(i, &["query", "action"]).as_ref().and_then(text),
                    None,
                ),
                Some("imageView") => (i.get("path").and_then(text), None),
                Some("collabAgentToolCall") => (
                    fields(i, &["tool", "prompt", "receiverThreadIds"])
                        .as_ref()
                        .and_then(text),
                    None,
                ),
                _ => return rows,
            };
            add(&mut rows, &id, "input", input);
            if v["method"] == "item/completed" {
                add(&mut rows, &id, "output", output)
            }
        }
        _ => {}
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn typed_vendor_inputs_and_results_exclude_private_blocks_and_cross_run_packets() {
        let body = |kind, v| {
            extract(kind, "s", "t", &v)
                .into_iter()
                .map(|p| (p.part, p.text))
                .collect::<Vec<_>>()
        };
        let input = body(
            Kind::Pi,
            json!({"type":"tool_execution_start","toolCallId":"c","args":{"path":"file","cookie":"not-public"}}),
        );
        assert!(input[0].1.contains("file"));
        assert!(!input[0].1.contains("not-public"));
        let output = body(
            Kind::Pi,
            json!({"type":"tool_execution_end","toolCallId":"c","result":{"content":[{"type":"text","text":"shown"},{"type":"thinking","thinking":"hidden"}],"details":"hidden"}}),
        );
        assert_eq!(output, vec![("output", "shown".into())]);
        let codex = |thread, turn| json!({"method":"item/completed","params":{"threadId":thread,"turnId":turn,"item":{"id":"c","type":"commandExecution","command":"printf ok","aggregatedOutput":"ok","encrypted_content":"hidden"}}});
        assert!(body(Kind::Codex, codex("wrong", "t")).is_empty());
        assert!(body(Kind::Codex, codex("s", "wrong")).is_empty());
        let parts = body(Kind::Codex, codex("s", "t"));
        assert!(parts[0].1.contains("printf ok"));
        assert_eq!(parts[1], ("output", "ok".into()));
        let acp = |s| json!({"method":"session/update","params":{"sessionId":s,"update":{"sessionUpdate":"tool_call_update","toolCallId":"c","rawInput":{"path":"index"},"content":[{"type":"content","content":{"type":"text","text":"visible"}}],"rawOutput":"not displayed"}}});
        assert!(body(Kind::Dsh, acp("wrong")).is_empty());
        let parts = body(Kind::Dsh, acp("s"));
        assert!(parts[0].1.contains("index"));
        assert_eq!(parts[1], ("output", "visible".into()));
        assert!(body(Kind::Dsh,json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_thought_chunk","toolCallId":"c","rawOutput":"hidden"}}})).is_empty());
    }
}
