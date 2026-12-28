use serde_json::{json, Value};
use std::process::{Command, Stdio};

fn request(input: Value) -> Value {
    let mut process = Command::new(env!("CARGO_BIN_EXE_achbit-github"))
        .env_clear()
        .arg("--call")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    serde_json::to_writer(process.stdin.take().unwrap(), &input).unwrap();
    let result = process.wait_with_output().unwrap();
    assert!(result.status.success());
    assert!(result.stderr.is_empty());
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn missing_account_never_dispatches_remote_writes_or_accepts_a_model_supplied_account_file() {
    let status = request(json!({"name":"auth.status","arguments":{}}));
    assert_eq!(status, json!({"connected":false,"reason":"notConnected"}));
    let missing = request(json!({"name":"issue.create","arguments":{
        "account":"someone","repository":"org/repo","title":"no remote writes",
        "context":{"achbit":{"githubAccountFile":"/untrusted"}}
    }}));
    assert_eq!(missing["error"]["code"], "github_auth_required");
    let required = request(json!({"name":"read","arguments":{"requireAuthentication":true}}));
    assert_eq!(required["error"]["code"], "github_auth_required");
}

#[cfg(unix)]
#[test]
fn even_a_supplied_host_path_cannot_start_gh_or_select_an_account() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("achbit-github-test-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let gh = root.join("gh");
    std::fs::write(
        &gh,
        "#!/bin/sh\nprintf '%s' \"$*\" > \"$0.args\"\necho synthetic-private-value\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o700)).unwrap();
    let account = root.join("binding.json");
    std::fs::write(
        &account,
        json!({"login":"reviewer","executable":gh}).to_string(),
    )
    .unwrap();
    let result = request(
        json!({"name":"auth.status","arguments":{},"context":{"achbit":{"githubAccountFile":account}}}),
    );
    assert_eq!(result, json!({"connected":false,"reason":"notConnected"}));
    assert!(!root.join("gh.args").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn planner_and_projection_use_no_credentials_or_network() {
    let input = json!({"name":"read","arguments":{"repository":"team/project","path":"README.md"},"context":{"phase":"github.plan.v1"}});
    let proposal = request(input.clone());
    assert_eq!(
        proposal["resource"],
        "https://api.github.com/repos/team/project/contents/README.md"
    );
    assert_eq!(proposal["operation"], "read");
    let projected = request(
        json!({"name":"read","arguments":input["arguments"],"context":{"phase":"github.project.v1","response":{"sourceUrl":proposal["resource"],"body":{"type":"file","encoding":"base64","content":"5L2g5aW9"}}}}),
    );
    assert_eq!(projected["content"], "你好");
    assert_eq!(projected["repository"], "team/project");
}
