//! The per-attempt channel is the authority. No Host token, address, caller
//! identity or target project is placed in the child's environment.
use serde_json::{json, Value};
use std::io::Write;
#[cfg(not(windows))]
use std::path::Path;
use std::path::PathBuf;

use achbit_host_connection::member_mcp;
// The mailbox is scoped by its transport, never by fields selected by the caller.
#[cfg(any(unix, windows, test))]
pub(super) fn decode_request(bytes: &[u8]) -> Option<(String, Value)> {
    let mut frame: Value = serde_json::from_slice(bytes).ok()?;
    let id = frame["id"].as_str()?;
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let id = id.to_owned();
    let command = frame.as_object_mut()?.remove("command")?;
    command.is_object().then_some((id, command))
}

#[cfg(any(unix, windows, test))]
pub(super) fn encode_response(id: &str, result: Result<Value, String>) -> Result<Vec<u8>, String> {
    let result = result.unwrap_or_else(|error| json!({"error":error}));
    let mut bytes =
        serde_json::to_vec(&json!({"id":id,"result":result})).map_err(|e| e.to_string())?;
    // The delimiter counts toward the same frame limit used by the client.
    if bytes.len() >= super::MAX_LINE {
        bytes = json!({"id":id,"result":{"error":"member_response_too_large"}})
            .to_string()
            .into_bytes();
    }
    bytes.push(b'\n');
    Ok(bytes)
}

#[cfg(unix)]
pub(super) struct Channel {
    pub reader: tokio::net::unix::pipe::Receiver,
    pub writer: tokio::net::unix::pipe::Sender,
}
#[cfg(unix)]
impl Channel {
    pub fn create(dir: &Path) -> Result<Self, String> {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::OpenOptionsExt;
        let pipe = |name: &str| {
            let path = dir.join(name);
            let name =
                std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
            if unsafe { libc::mkfifo(name.as_ptr(), 0o600) } != 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
                .open(path)
                .map_err(|e| e.to_string())
        };
        let reader = tokio::net::unix::pipe::Receiver::from_owned_fd(pipe("member-in")?.into())
            .map_err(|e| e.to_string())?;
        let writer = tokio::net::unix::pipe::Sender::from_owned_fd(pipe("member-out")?.into())
            .map_err(|e| e.to_string())?;
        std::fs::File::create_new(dir.join("member-lock")).map_err(|e| e.to_string())?;
        Ok(Self { reader, writer })
    }
}

pub(super) fn entry() -> Result<(), String> {
    let mut args = std::env::args().skip(2);
    let mode = args.next().ok_or("member mode required")?;
    let dir = PathBuf::from(args.next().ok_or("member binding required")?);
    let stdin = std::io::stdin();
    if mode == "call" {
        let command = args.next().ok_or("member command required")?;
        let result = call(
            &dir,
            &serde_json::from_str(&command).map_err(|e| e.to_string())?,
        )?;
        println!("{result}");
        return Ok(());
    }
    if mode != "mcp" && mode != "mcp-files" {
        return Err("unknown member mode".into());
    }
    let mut input = stdin.lock();
    let ids = member_mcp::CallIdentities::new()?;
    while let Some(line) = super::read_sync_frame(&mut input)? {
        let raw: Value = serde_json::from_slice(&line).map_err(|e| e.to_string())?;
        let Some(id) = raw.get("id") else { continue };
        let result = member_mcp::control_with_files(&raw, false, mode == "mcp-files")
            .unwrap_or_else(|| call(&dir, &ids.arguments(&raw)).map(member_mcp::tool_result));
        let response = member_mcp::reply(id, result);
        writeln!(std::io::stdout().lock(), "{response}").map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn call(dir: &Path, command: &Value) -> Result<Value, String> {
    use std::os::fd::AsRawFd;
    let lock = std::fs::File::open(dir.join("member-lock")).map_err(|e| e.to_string())?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let mut writer = std::fs::OpenOptions::new()
        .write(true)
        .open(dir.join("member-in"))
        .map_err(|e| e.to_string())?;
    let reader = std::fs::File::open(dir.join("member-out")).map_err(|e| e.to_string())?;
    let mut entropy = [0u8; 16];
    getrandom::fill(&mut entropy).map_err(|e| e.to_string())?;
    let id = format!("{:032x}", u128::from_be_bytes(entropy));
    let mut frame =
        serde_json::to_vec(&json!({"id":id,"command":command})).map_err(|e| e.to_string())?;
    if frame.len() > super::MAX_LINE - 2 {
        return Err("member frame too large".into());
    }
    frame.insert(0, b'\n');
    frame.push(b'\n');
    // A killed previous caller may have left a partial command or unread reply.
    // Drain simultaneously with writing so either FIFO can make progress.
    std::thread::scope(|scope| {
        let write = scope.spawn(move || writer.write_all(&frame));
        let mut input = std::io::BufReader::new(reader);
        loop {
            let line = super::read_sync_frame(&mut input)?.ok_or("member binding closed")?;
            let Ok(reply) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            if reply["id"] == id {
                write
                    .join()
                    .map_err(|_| "member writer failed")?
                    .map_err(|e| e.to_string())?;
                return reply
                    .get("result")
                    .cloned()
                    .ok_or_else(|| "invalid member reply".into());
            }
        }
    })
}
#[cfg(windows)]
use super::windows_mailbox::call;

#[cfg(not(any(unix, windows)))]
fn call(_: &Path, _: &Value) -> Result<Value, String> {
    Err("member transport unavailable".into())
}

#[cfg(unix)]
pub(super) fn pi_extension(helper: &Path, dir: &Path) -> String {
    use member_mcp::{schema, DESCRIPTION};

    format!(
        r#"import {{ randomUUID, createHash }} from 'node:crypto';
export default function(pi) {{
    const client = randomUUID();
    pi.registerTool({{
        name: "project_mailbox", label: "Project mailbox", description: {description}, parameters: {schema},
        async execute(callId, args, signal) {{
            const command = {{ ...args }};
            if (command.requestId === undefined && ["message.send","task.create","task.review","task.retry","evidence.read"].includes(command.action)) {{
                command.requestId = "pi-" + createHash("sha256").update(client + ":" + callId).digest("hex");
            }}
            const result = await pi.exec({helper}, ["--collaboration-member", "call", {dir}, JSON.stringify(command)], {{signal}});
            if (result.code !== 0) throw Error(result.stderr || "Project mailbox failed");
            const receipt = JSON.parse(result.stdout);
            if (receipt.error || receipt.readSucceeded === false) throw Error(result.stdout);
            return {{content:[{{type:"text", text:result.stdout}}]}};
        }}
    }});
}}"#,
        description = json!(format!(
            "{DESCRIPTION} {}",
            member_mcp::EVIDENCE_READ_DESCRIPTION
        )),
        schema = schema(),
        helper = json!(helper),
        dir = json!(dir)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn mailbox_requires_a_correlatable_request_object() {
        let bytes = |id: &str, command: Value| json!({"id":id,"command":command}).to_string();
        let cmd = json!({"action":"message.send","text":"归鹤"});
        assert_eq!(
            decode_request(bytes(ID, cmd.clone()).as_bytes()),
            Some((ID.into(), cmd))
        );
        assert!(decode_request(bytes("other", json!({})).as_bytes()).is_none());
        assert!(decode_request(bytes(ID, Value::Null).as_bytes()).is_none());
        assert!(decode_request(b"{partial").is_none());
    }

    #[test]
    fn mailbox_response_counts_delimiter_against_limit() {
        let base = encode_response(ID, Ok(json!(""))).unwrap().len();
        let max_payload = super::super::MAX_LINE - base;
        let exact = encode_response(ID, Ok(json!("x".repeat(max_payload)))).unwrap();
        assert_eq!(exact.len(), super::super::MAX_LINE);
        let mut reader = std::io::Cursor::new(exact);
        assert!(super::super::read_sync_frame(&mut reader)
            .unwrap()
            .is_some());

        let rejected = encode_response(ID, Ok(json!("x".repeat(max_payload + 1)))).unwrap();
        let notice: Value = serde_json::from_slice(&rejected).unwrap();
        assert_eq!(notice["id"], ID);
        assert_eq!(notice["result"]["error"], "member_response_too_large");
    }
}
