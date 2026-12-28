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

#[test]
fn a_truncated_read_identifies_the_first_incomplete_page_without_skipping_later_pages() {
    use pdf_extract::Stream;
    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica"
    });
    let resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let mut kids = Vec::new();
    for text in ["FIRST", &"x".repeat(70_000), &"y".repeat(70_000), "LAST"] {
        let data = format!("BT /F1 12 Tf 10 50 Td ({text}) Tj ET");
        let stream = doc.add_object(Stream::new(dictionary! {}, data.into_bytes()));
        kids.push(Object::Reference(doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages, "Contents" => stream, "Resources" => resources,
            "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()]
        })));
    }
    doc.objects.insert(
        pages,
        dictionary! {"Type"=>"Pages","Count"=>4,"Kids"=>kids}.into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", catalog);
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("real.pdf");
    doc.save(&target).unwrap();
    let read = |start| {
        request(
            json!({"name":"read","arguments":{"path":"logical.pdf","startPage":start},
        "context":{"achbit":{"workspaceId":"fixture","resolvedWorkspaceTargets":[target]}}}),
        )
    };
    let first = read(2);
    assert_eq!(first["truncatedOutput"], true);
    assert_eq!(first["endPage"], 4);
    assert_eq!(first["firstIncompletePage"], 3);
    let more = read(3);
    assert_eq!(more["truncatedOutput"], false);
    assert!(more.get("firstIncompletePage").is_none());
    assert!(more["text"].as_str().unwrap().contains("LAST"));
}
