use super::*;
#[cfg(unix)]
#[test]
fn failed_pinned_login_reports_expiry_without_disclosing_command_output() {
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
    let input = json!({});
    let Reply::Receipt(result) = execute(
        "auth.status",
        &input,
        &plan("auth.status", &input).unwrap(),
        Some(&account),
        &|| Ok(()),
    )
    .unwrap() else {
        panic!("Expected auth receipt")
    };
    assert_eq!(result, json!({"connected":false,"reason":"expired"}));
    let args = std::fs::read_to_string(root.join("gh.args")).unwrap();
    assert_eq!(args, "auth token --hostname github.com --user reviewer");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn altered_proposal_is_rejected_before_credentials_or_network() {
    let input = json!({"repository":"owner/repo","account":"a","number":9,"body":"approved"});
    let approved = plan("comment", &input).unwrap();
    for (path, value) in [
        ("/arguments/repository", json!("outside/repo")),
        ("/arguments/account", json!("different")),
        ("/arguments/number", json!(11)),
        ("/arguments/body", json!("changed")),
        ("/operation", json!("pr.merge")),
        ("/resource", json!("https://untrusted.invalid")),
    ] {
        let mut edited = approved.clone();
        *edited.pointer_mut(path).unwrap() = value;
        let error = execute("comment", &input, &edited, None, &|| {
            panic!("must fail before credential access")
        })
        .unwrap_err();
        assert_eq!(error.code, "github_plan_mismatch");
    }
}

#[test]
fn disconnected_and_invalid_bindings_never_consume_legacy_environment_credentials() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("account.json");
    let fallback = || Some("synthetic-only".to_string());
    assert!(
        matches!(connection(Some(&file),fallback).unwrap(),Connection::Missing(Some(token)) if token=="synthetic-only")
    );
    std::fs::write(&file, b"null").unwrap();
    assert!(matches!(
        connection(Some(&file), || panic!()).unwrap(),
        Connection::Disconnected
    ));
    std::fs::write(&file, b"{").unwrap();
    assert!(
        matches!(connection(Some(&file),||panic!()),Err(error) if error.code=="github_account_invalid")
    );
    let input =
        json!({"account":"approved","repository":"owner/repo","number":1,"body":"approved"});
    std::fs::write(
        &file,
        json!({"login":"other","executable":"/never/start"}).to_string(),
    )
    .unwrap();
    assert_eq!(
        execute(
            "comment",
            &input,
            &plan("comment", &input).unwrap(),
            Some(&file),
            &|| Ok(())
        )
        .unwrap_err()
        .code,
        "github_account_changed"
    );
}

#[test]
fn cancellation_is_terminal_before_lookup() {
    let args = json!({});
    let error = execute(
        "auth.status",
        &args,
        &plan("auth.status", &args).unwrap(),
        None,
        &|| Err(ToolError::new("tool_cancelled", "cancel")),
    )
    .unwrap_err();
    assert_eq!(error.code, "tool_cancelled");
}

#[test]
fn credential_material_stays_out_of_projection() {
    let mut data = json!({"Authorization":"private","items":[{"download_url":"https://raw.githubusercontent.com/file?auth=private","value":"dummy-token"}]});
    scrub(&mut data, Some("dummy-token"));
    assert!(!data.to_string().contains("private"));
    assert!(!data.to_string().contains("dummy-token"));
}
