//! ACP's stdio MCP declaration has no per-tool deadline. Published npm builds
//! also expose the official scoped MCP client as a Cordis plugin.
#[cfg(unix)]
use std::path::Path;

pub(super) const DEADLINE_SECONDS: u64 = 630;
pub(super) const RECEIPT: &str = "achbit-mcp-session";

#[cfg(unix)]
pub(super) fn append_args(
    args: &mut Vec<String>,
    program: &Path,
    helper: &Path,
    cwd: &Path,
    scratch: &Path,
) -> Result<bool, String> {
    let installed = program.canonicalize().map_err(|e| e.to_string())?;
    let Some(modules) = installed
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "node_modules"))
    else {
        return Ok(false);
    };
    let client = modules.join("@deepseek-ai/dsh-mcp-client/lib/index.js");
    if !client.is_file() {
        return Ok(false);
    }
    let plugin = scratch.join("achbit-member-mcp.mjs");
    std::fs::write(&plugin, include_bytes!("dsh_member_mcp.mjs")).map_err(|e| e.to_string())?;
    // JSON is a YAML document. Quoted paths and arguments survive spaces unchanged.
    let doc = serde_json::json!([{"insert":[{"id":"achbit-member-mcp","name":plugin,"config":{
        "vendorClient":client,"command":helper,"args":["--collaboration-member","mcp-files",scratch],
        "birthSocket":scratch.join("birth.sock"),"cwd":cwd,"timeoutMs":DEADLINE_SECONDS*1000,"receipt":scratch.join(RECEIPT)
    }}]}]);
    let patch = scratch.join("achbit-member-mcp.yml");
    std::fs::write(&patch, doc.to_string()).map_err(|e| e.to_string())?;
    args.extend(["--patch".into(), patch.to_string_lossy().into_owned()]);
    Ok(true)
}

/// Private protocol notifications are separate from the member's model tools.
/// The interactive member transport only exists on POSIX today, so the listener
/// and its lifecycle loop are gated with it instead of naming a Unix type on
/// every other target.
#[cfg(unix)]
pub(super) async fn births(
    listener: Option<tokio::net::UnixListener>,
    run: &super::Run<'_>,
) -> Result<serde_json::Value, String> {
    let Some(listener) = listener else {
        return std::future::pending().await;
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    loop {
        let (socket, _) = listener.accept().await.map_err(|e| e.to_string())?;
        let (input, mut output) = socket.into_split();
        let mut bytes = Vec::new();
        match tokio::time::timeout(
            std::time::Duration::from_secs(2),
            input.take(4097).read_to_end(&mut bytes),
        )
        .await
        {
            Ok(Ok(n)) if n > 0 && n <= 4096 => {}
            _ => continue,
        }
        let Ok(note) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            continue;
        };
        let (Some(parent), Some(child)) = (note["parent"].as_str(), note["child"].as_str()) else {
            continue;
        };
        if parent.is_empty() || child.is_empty() {
            continue;
        }
        let (c, s, j) = (
            run.catalog.to_path_buf(),
            run.session.to_path_buf(),
            run.job.clone(),
        );
        let (parent, child) = (parent.to_owned(), child.to_owned());
        tokio::task::spawn_blocking(move || {
            crate::collaboration::vendor_routes::spawn(&c, &s, &j, &parent, &[child])
        })
        .await
        .map_err(|e| e.to_string())??;
        let _ = output.write_all(b"ok").await;
    }
}
