use super::{CodexDelete, Kind};
use crate::external_agent::protocol::Wire;
use serde_json::{json, Value};
use tokio::io::BufReader;

#[tokio::test]
async fn codex_release_requires_the_matching_id_code_and_thread() {
    let missing = |code: i64, msg: &str| json!({"id":2,"error":{"code":code,"message":msg}});
    for (reply, expected) in [
        (json!({"id":2,"result":{}}), Some(CodexDelete::DeletedTree)),
        (
            missing(-32600, "no rollout found for thread id exact"),
            Some(CodexDelete::AlreadyAbsent),
        ),
        (
            missing(-32600, "thread not found: exact"),
            Some(CodexDelete::AlreadyAbsent),
        ),
        (missing(-32600, "thread not found: exact-neighbor"), None),
        (missing(-32601, "thread not found: exact"), None),
        (json!({"id":7,"result":{}}), None),
        (json!({"id":2,"result":"ok"}), None),
        (
            json!({"id":2,"error":{"code":-32600,"message":"thread not found: exact"},"result":{}}),
            None,
        ),
    ] {
        let frames = format!(
            "{}\n{}\n",
            json!({"id":1,"result":{"userAgent":"test"}}),
            reply
        );
        let mut out = Vec::new();
        let actual = Wire::new(Kind::Codex, BufReader::new(frames.as_bytes()), &mut out)
            .delete_thread("exact")
            .await
            .ok();
        assert_eq!(actual, expected, "{reply}");
        let commands: Vec<Value> = std::str::from_utf8(&out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            commands
                .iter()
                .map(|cmd| cmd["method"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["initialize", "initialized", "thread/delete"]
        );
        assert_eq!(
            commands.last().unwrap()["params"],
            json!({"threadId":"exact"})
        );
    }
}
