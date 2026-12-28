use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Output, Stdio};

fn request(mode: &str, body: &[u8]) -> Output {
    let mut renderer = Command::new(env!("CARGO_BIN_EXE_achbit-documents"))
        .env_clear()
        .arg(mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    renderer.stdin.take().unwrap().write_all(body).unwrap();
    renderer.wait_with_output().unwrap()
}

#[test]
fn compiled_guide_and_template_are_available_without_filesystem_access() {
    let image = std::fs::read(env!("CARGO_BIN_EXE_achbit-documents")).unwrap();
    for path in [
        "SKILL.md",
        "assets/document.typ",
        "assets/document.html",
        "references/design.md",
        "references/formats.md",
        "references/inline-diagrams.md",
        "THIRD_PARTY_NOTICES.md",
        "licenses/typst-0.13.1-LICENSE.txt",
        "licenses/typst-assets-0.13.1-LICENSE.txt",
        "licenses/typst-assets-0.13.1-NOTICE.txt",
        "licenses/typst-assets-0.13.1-font-copyrights.txt",
        "licenses/LPPL-1.3c.txt",
    ] {
        let query = json!({"name":"skill.read","arguments":{"path":path}});
        let result = request("--read-skill", &serde_json::to_vec(&query).unwrap());
        assert!(result.status.success());
        let value: Value = serde_json::from_slice(&result.stdout).unwrap();
        let shipped = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../skills/achbit-documents")
                .join(path),
        )
        .unwrap();
        assert_eq!(value["text"], shipped);
        let entry = format!("\0Achbit.Documents.v1/{path}\0{shipped}\0");
        assert!(
            image.windows(entry.len()).any(|w| w == entry.as_bytes()),
            "{path}"
        );
    }
    for path in ["../../Cargo.toml", "/etc/hosts", "assets/../SKILL.md"] {
        let query = json!({"name":"skill.read","arguments":{"path":path}});
        let result = request("--read-skill", &serde_json::to_vec(&query).unwrap());
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
    }
}

#[test]
fn isolated_renderer_returns_pdf_bytes_and_rejects_external_inputs() {
    let valid = request("--render-pdf", "= Document\n正文".as_bytes());
    assert!(
        valid.status.success(),
        "{}",
        String::from_utf8_lossy(&valid.stderr)
    );
    assert!(valid.stdout.starts_with(b"%PDF-"));
    let invalid = request("--render-pdf", br#"#read("Cargo.toml")"#);
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("self-contained"));
}
