use serde_json::{json, Value};
use std::process::{Command, Stdio};

const PROGRAM: &str = env!("CARGO_BIN_EXE_achbit-arxiv");

fn request(input: Value) -> Value {
    let mut child = Command::new(PROGRAM)
        .arg("--call")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    serde_json::to_writer(child.stdin.take().unwrap(), &input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn versioned_call_uses_the_hosts_paper_cache_without_a_workspace_tool() {
    let version = Command::new(PROGRAM).arg("--version").output().unwrap();
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        format!("achbit-arxiv {}", env!("CARGO_PKG_VERSION"))
    );
    let area = tempfile::tempdir().unwrap();
    let url = "https://arxiv.org/pdf/1706.03762v7";
    let cached = json!({
        "id":"1706.03762v7", "format":"pdf", "source_url":url,
        "blocks":[{"label":"Page 1","text":"printed text"},{"label":"Page 2","text":"next page"}]
    });
    std::fs::write(
        area.path().join("1706.03762v7.json"),
        serde_json::to_vec(&cached).unwrap(),
    )
    .unwrap();
    let input = json!({
        "name":"read", "arguments":{"id":url,"view":"fullText","page":2},
        "context":{"achbit":{"arxivPaperCache":area.path()}}
    });
    let output = request(input);
    assert_eq!(output["arxivId"], "1706.03762v7");
    assert_eq!(output["sourceUrl"], url);
    assert_eq!(output["location"], "Page 2");
    assert_eq!(output["text"], "next page");
    assert!(output["next"].is_null());
}

#[test]
fn a_legacy_continuation_can_cross_sections_without_switching_renderings() {
    let area = tempfile::tempdir().unwrap();
    let id = "1706.03762v7";
    let cached = json!({
        "id":id, "format":"html", "html_revision":1, "source_url":format!("https://arxiv.org/html/{id}"),
        "blocks":[{"label":"A","text":"first"},{"label":"B","text":"second"}]
    });
    let path = area.path().join(format!("{id}.json"));
    let bytes = serde_json::to_vec(&cached).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let read = |arguments: Value| {
        request(json!({
            "name":"read", "arguments":arguments,
            "context":{"achbit":{"arxivPaperCache":area.path()}}
        }))
    };
    let first = read(json!({"id":id,"view":"fullText","section":1,"offset":1}));
    assert_eq!(first["text"], "irst");
    assert_eq!(first["next"]["htmlRevision"], 1);
    assert_eq!(first["next"]["offset"], 0);
    let second = read(first["next"].clone());
    assert_eq!(second["text"], "second");
    assert!(second["cacheWarning"]["message"].is_string());
    assert!(second["cacheWarning"].get("refreshError").is_none());
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    let expired = request(json!({"name":"read","arguments":first["next"]}));
    assert_eq!(expired["error"]["code"], "arxiv_cursor_stale");
}

#[test]
fn rejects_wrong_bindings_and_invalid_inputs_before_any_network_request() {
    for input in [
        json!({"name":"read","arguments":{"id":"https://example.org/abs/1706.03762"}}),
        json!({"name":"read","arguments":{"id":"1706.03762","path":"local.pdf"}}),
        json!({"name":"read","arguments":{"id":"1706.03762v7","htmlRevision":0}}),
        json!({"name":"read","arguments":{"id":"1706.03762v7","view":"fullText","section":1,"offset":2,"htmlRevision":"1"}}),
        json!({"name":"read","arguments":{"id":"1706.03762","view":"fullText","section":1,"offset":2,"htmlRevision":1}}),
        json!({"name":"search","arguments":{"query":"topic","limit":31}}),
        json!({"name":"search","arguments":{"query":"topic","arxivRateDirectory":"/tmp"}}),
    ] {
        assert_eq!(request(input)["error"]["code"], "tool_input_invalid");
    }
    let search = request(json!({"name":"search","arguments":{"query":"topic"}}));
    assert_eq!(search["error"]["code"], "arxiv_rate_state_unavailable");
    let write = request(json!({"name":"write","arguments":{}}));
    assert_eq!(write["error"]["code"], "tool_not_found");
    for args in [vec!["--call"], vec!["--plugin", "arxiv", "--call"]] {
        let output = Command::new(PROGRAM)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
}

#[test]
fn the_directory_locates_captioned_grids_without_changing_cached_evidence() {
    let area = tempfile::tempdir().unwrap();
    let id = "1706.03762v7";
    let grid = "| A | B |\n| --- | --- |\n| 1 | 2 |";
    let text = format!(
        "Table 8 shows the result.\n{grid}\n\nTable 4: Score.\n\n{grid}\nTable 4: Continued."
    );
    let many = (5..90)
        .map(|n| format!("{grid}\nTable {n}: Sample\n"))
        .collect::<String>();
    let cached = json!({
        "id":id, "format":"html", "html_revision":2, "source_url":format!("https://arxiv.org/html/{id}"),
        "blocks":[
            {"label":"First","text":"Table 7: plain reference\n| in prose |"},
            {"label":"Second","text":text},
            {"label":"Third","text":format!("Table 90000000000: malformed\n{grid}\nSee Table 3: Example.")},
            {"label":"Last","text":many}
        ]
    });
    let path = area.path().join(format!("{id}.json"));
    let bytes = serde_json::to_vec(&cached).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let read = |arguments: Value| {
        request(json!({
            "name":"read", "arguments":arguments,
            "context":{"achbit":{"arxivPaperCache":area.path()}}
        }))
    };
    let first = read(json!({"id":id,"view":"fullText"}));
    let sections = &first["sections"];
    assert_eq!(sections[1]["tables"], json!([4]));
    assert!(sections[0].get("tables").is_none());
    assert!(sections[2].get("tables").is_none());
    assert_eq!(sections[3]["tables"].as_array().unwrap().len(), 31);
    let next = read(first["next"].clone());
    assert!(next.get("sections").is_none());
    assert_eq!(next["text"], text);
    assert_eq!(next["section"], sections[1]["section"]);
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}
