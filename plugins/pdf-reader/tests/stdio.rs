use pdf_extract::{dictionary, Document, Object};
use serde_json::{json, Value};
use std::process::{Command, Stdio};

const PROGRAM: &str = env!("CARGO_BIN_EXE_achbit-plugin-pdf");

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
fn binary_has_an_independent_version_and_reads_only_the_resolved_target() {
    let version = Command::new(PROGRAM).arg("--version").output().unwrap();
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        format!("achbit-plugin-pdf {}", env!("CARGO_PKG_VERSION"))
    );

    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages,
        "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()]
    });
    doc.objects.insert(
        pages,
        dictionary! {
            "Type" => "Pages", "Count" => 1, "Kids" => vec![Object::Reference(page)]
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", catalog);
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("real.pdf");
    doc.save(&target).unwrap();
    let mut input = json!({"name":"read","arguments":{"path":"logical.pdf"}});
    assert_eq!(
        request(input.clone())["error"]["code"],
        "workspace_binding_required"
    );
    input["context"] =
        json!({"achbit":{"workspaceId":"fixture","resolvedWorkspaceTargets":[target]}});
    let output = request(input.clone());
    assert_eq!(output["totalPages"], 1, "{output}");
    assert_eq!(output["workspaceId"], "fixture");
    assert_eq!(output["path"], "logical.pdf");
    assert_eq!(output["sizeBytes"], target.metadata().unwrap().len());
    input["name"] = json!("write");
    assert_eq!(request(input)["error"]["code"], "tool_not_found");
}

#[test]
fn malformed_transport_is_distinct_from_tool_failure() {
    for args in [vec!["--call"], vec!["--plugin", "pdf", "--call"]] {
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
