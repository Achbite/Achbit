//! Scoped client for an independently launched CLI. Never load the Host shell
//! connection file or pass an operator token to an external process.
use achbit_host_connection::member_mcp;
use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};
use std::net::SocketAddr;
use std::path::Path;

const MAX: usize = 1024 * 1024;
fn line(input: &mut impl BufRead) -> Result<Option<Value>, String> {
    let mut buf = Vec::new();
    let n = input
        .take((MAX + 1) as u64)
        .read_until(b'\n', &mut buf)
        .map_err(|e| e.to_string())?;
    if n == 0 {
        return Ok(None);
    }
    if n > MAX {
        return Err("member frame too large".into());
    }
    serde_json::from_slice(&buf)
        .map(Some)
        .map_err(|e| e.to_string())
}
fn document(input: &mut impl BufRead) -> Result<Value, String> {
    let mut bytes = Vec::new();
    loop {
        let remaining = MAX + 1 - bytes.len();
        if input
            .take(remaining as u64)
            .read_until(b'\n', &mut bytes)
            .map_err(|e| e.to_string())?
            == 0
        {
            return serde_json::from_slice(&bytes).map_err(|e| e.to_string());
        }
        if bytes.len() > MAX {
            return Err("member document too large".into());
        }
        match serde_json::from_slice(&bytes) {
            Ok(value) => return Ok(value),
            Err(incomplete) if incomplete.is_eof() => {}
            Err(e) => return Err(e.to_string()),
        }
    }
}
fn endpoint(address: &Value) -> Result<String, String> {
    let addr = address
        .as_str()
        .and_then(|s| s.strip_prefix("http://"))
        .and_then(|s| s.parse::<SocketAddr>().ok())
        .filter(|s| s.ip().is_loopback() && s.port() != 0)
        .ok_or("member endpoint must be HTTP on a numeric loopback address")?;
    Ok(format!("http://{addr}/api/external-agent/member"))
}
async fn post(
    client: &reqwest::Client,
    url: &str,
    token: Option<&str>,
    command: &Value,
) -> Result<Value, String> {
    let mut req = client.post(url).json(command);
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    let mut response = req.send().await.map_err(|e| e.to_string())?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if body.len() + chunk.len() > MAX {
            return Err("member reply too large".into());
        }
        body.extend_from_slice(&chunk);
    }
    let value: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    if value["ok"] != true {
        return Err(value["message"]
            .as_str()
            .unwrap_or("member operation rejected")
            .into());
    }
    Ok(value["data"].clone())
}
pub(super) async fn run(args: Vec<String>) -> Result<(), String> {
    let usage="achbit-cli member pair|call|mcp BINDING_FILE (pair and call read one JSON object from stdin)";
    if matches!(args.as_slice(),[arg] if arg=="--help" || arg=="-h") {
        println!("{usage}");
        return Ok(());
    }
    let [mode, file] = args.as_slice() else {
        return Err(usage.into());
    };
    if !matches!(mode.as_str(), "pair" | "call" | "mcp") {
        return Err(usage.into());
    }
    let mut stdin = std::io::stdin().lock();
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(35))
        .build()
        .map_err(|e| e.to_string())?;
    let path = Path::new(file);
    if mode == "pair" {
        let invite = document(&mut stdin)?;
        let url = endpoint(&invite["address"])?;
        // Reserve the private, non-existing file before redeeming the one-time code.
        let mut output = achbit_host_connection::private_file(path).map_err(|e| e.to_string())?;
        let mut redeem = json!({"action":"pairing.redeem"});
        for key in ["code", "projectId", "memberId", "taskId", "attemptId"] {
            redeem[key] = invite[key].clone();
        }
        let saved = async {
            let mut grant = post(&client, &url, None, &redeem).await?;
            if !grant["memberToken"].is_string() {
                return Err("invalid pairing reply".into());
            }
            grant["address"] = invite["address"].clone();
            let mut buf = serde_json::to_vec(&grant).map_err(|e| e.to_string())?;
            buf.push(b'\n');
            output
                .write_all(&buf)
                .and_then(|_| output.sync_all())
                .map_err(|e| e.to_string())?;
            grant.as_object_mut().unwrap().remove("memberToken");
            println!("{grant}");
            Ok(())
        }
        .await;
        drop(output);
        if saved.is_err() {
            let _ = std::fs::remove_file(path);
        }
        return saved;
    }
    let mut binding =
        std::io::BufReader::new(std::fs::File::open(path).map_err(|e| e.to_string())?);
    let grant = line(&mut binding)?.ok_or("empty member binding")?;
    let url = endpoint(&grant["address"])?;
    let token = grant["memberToken"]
        .as_str()
        .ok_or("invalid member binding")?;
    if mode == "call" {
        println!(
            "{}",
            post(&client, &url, Some(token), &document(&mut stdin)?).await?
        );
        return Ok(());
    }
    let identities = member_mcp::CallIdentities::new()?;
    while let Some(raw) = line(&mut stdin)? {
        let Some(id) = raw.get("id") else { continue };
        let result = match member_mcp::control(&raw, true) {
            Some(value) => value,
            None => post(&client, &url, Some(token), &identities.arguments(&raw))
                .await
                .map(member_mcp::tool_result),
        };
        writeln!(
            std::io::stdout().lock(),
            "{}",
            member_mcp::reply(id, result)
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}
