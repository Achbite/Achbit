#[test]
fn session_identities_use_full_values_for_tool_execution_and_portable_directory_names() {
    use super::*;
    let long = "会话资料".repeat(512);
    let mut request: LocalToolExecutionRequest = serde_json::from_value(json!({
        "schemaVersion": KERNEL_REQUEST_VERSION, "type":"tool.execute",
        "requestId":long,"sessionId":long,"runId":long,"extensionGenerationRef":long,
        "kernelCatalogSnapshotRef":long,"toolBindingRef":long,"callId":long,
        "attemptId":long,"toolName":"read","input":{},"workspaceBindings":[long]
    }))
    .unwrap();
    validate_request(&request).unwrap();
    assert!(output_directory_key(&long).len() < 255);
    assert_ne!(
        output_directory_key(&long),
        output_directory_key(&format!("{long}x"))
    );
    request.tool_name = long.clone();
    assert!(validate_request(&request).is_err());
    request.tool_name = "read".into();
    request.call_id.push('\0');
    assert!(validate_request(&request).is_err());
}

#[test]
fn output_names_are_portable_components() {
    let identity = "session:record/with/path";
    let component = super::output_directory_key(identity);
    assert!(!component.is_empty());
    assert!(!component
        .chars()
        .any(|character| r#"<>:\"/\|?*"#.contains(character)));
}
