//! User-initiated desktop search. Never submits a provider request or opens a Session.
use serde_json::{json, Map, Value};

pub(super) fn parse(words: &[String], options: &Map<String, Value>) -> Result<Value, String> {
    let usage = || crate::language().text("cli.historyUsage").to_string();
    let action = words.first().ok_or_else(usage)?.as_str();
    let args = &words[1..];
    let mut query = match (action, args) {
        ("search", [first, ..]) if !first.is_empty() => {
            json!({"action":"search","query":args.join(" ")})
        }
        ("around", [session, message]) => {
            json!({"action":"around","sessionId":session,"messageId":message})
        }
        ("run" | "failures", [session, run]) => {
            json!({"action":action,"sessionId":session,"runId":run})
        }
        ("settings" | "rebuild", []) => json!({"action":action}),
        ("sharing", [session, mode]) if matches!(mode.as_str(), "on" | "off") => {
            json!({"action":"configure","sessionId":session,"enabled":mode=="on"})
        }
        _ => return Err(usage()),
    };
    for (key, value) in options {
        match (action, key.as_str()) {
            ("search" | "run" | "failures", "limit" | "offset")
            | ("around", "before" | "offset") => query[key] = value.clone(),
            _ => return Err(usage()),
        }
    }
    Ok(query)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scoped_options_and_no_accidental_writes() {
        let parse = |args: &[&str]| {
            super::super::Args::parse(args.iter().map(|word| word.to_string()).collect())
        };
        let super::super::Command::History { query } =
            parse(&["history", "search", "缓存", "恢复", "--limit", "3"])
                .unwrap()
                .command
        else {
            panic!("expected history");
        };
        assert_eq!(
            query,
            json!({"action":"search","query":"缓存 恢复","limit":3})
        );
        assert!(parse(&[
            "history",
            "around",
            "session:one",
            "message:m",
            "--offset",
            "25"
        ])
        .is_ok());
        let super::super::Command::History { query } = parse(&[
            "history",
            "around",
            "session:one",
            "message:m",
            "--before",
            "0",
        ])
        .unwrap()
        .command
        else {
            panic!("expected history around");
        };
        assert_eq!(query["before"], 0);
        assert!(parse(&["read", "--session", "session:one", "--before", "0"]).is_err());
        assert!(parse(&["history", "rebuild", "--limit", "2"]).is_err());
        assert!(parse(&["history", "sharing", "session:x", "yes"]).is_err());
        assert!(parse(&["history", "search", "one", "--session", "session:x"]).is_err());
    }
}
