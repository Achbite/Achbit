//! Account-only client to the registered Codex stdio app-server. Protocol replies
//! are projected field by field. OAuth and keyring writes belong to the CLI.
use super::{account::AccountProcess, next_frame, session_home};
use achbit_host_connection::process::spawn_owned_host_process;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStderr, ChildStdin, ChildStdout},
    sync::{oneshot, watch, Mutex as AsyncMutex},
    time::{timeout, Instant},
};

const RPC_TIMEOUT: Duration = Duration::from_secs(18);
const LOGIN_TIMEOUT: Duration = Duration::from_secs(600);
const RECENT: Duration = Duration::from_secs(90);

// The CLI may report startup failures on stderr before it can send any RPC reply.
// Keep recognized diagnostics only. Paths, identities, login URLs and raw frames stay in the CLI.
fn account_diagnostic(message: &str) -> Option<&'static str> {
    let text = message.to_ascii_lowercase();
    if text.contains("unable to open database file") || text.contains("cannot open database") {
        Some("codex_account_sqlite_open")
    } else if text.contains("readonly database") || text.contains("read-only database") {
        Some("codex_account_sqlite_readonly")
    } else if text.contains("database is locked") || text.contains("database is busy") {
        Some("codex_account_sqlite_busy")
    } else if text.contains("failed to initialize sqlite") {
        Some("codex_account_sqlite_initialization")
    } else if (text.contains("not logged in")
        || text.contains("authentication required")
        || text.contains("requires chatgpt authentication"))
        && !text.contains("warning:")
    {
        Some("codex_account_auth_required")
    } else if !text.contains("warning:")
        && !text.contains("path aliases")
        && (text.contains("operation not permitted") || text.contains("permission denied"))
    {
        Some("codex_account_access_denied")
    } else {
        None
    }
}

async fn read_diagnostics(
    input: impl AsyncRead + Unpin,
    output: watch::Sender<Option<&'static str>>,
) {
    let mut input = BufReader::new(input);
    let mut line = Vec::with_capacity(4096);
    loop {
        line.clear();
        match (&mut input).take(4096).read_until(b'\n', &mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if let Some(code) = account_diagnostic(&String::from_utf8_lossy(&line)) {
                    // A specific SQLite reason takes precedence over a general startup notice.
                    output.send_if_modified(|last| {
                        if last.is_none()
                            || code != "codex_account_sqlite_initialization"
                                && code != "codex_account_access_denied"
                        {
                            *last = Some(code);
                            true
                        } else {
                            false
                        }
                    });
                }
            }
        }
    }
}

struct Server {
    owner: Arc<Mutex<AccountProcess>>,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    sequence: u64,
}
impl Server {
    async fn open(
        program: &Path,
        home: &Path,
        profile: Option<&Path>,
        member_profile: bool,
    ) -> Result<Self, String> {
        let mut command = super::account::cli_command(super::protocol::Kind::Codex, program)?;
        command
            .env_clear()
            .current_dir(home)
            .arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for name in [
            "HOME",
            "USER",
            "PATH",
            "TMPDIR",
            "TMP",
            "TEMP",
            "USERPROFILE",
            "LOCALAPPDATA",
            "APPDATA",
            "SystemRoot",
            "XDG_RUNTIME_DIR",
            "DBUS_SESSION_BUS_ADDRESS",
            "LANG",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        match profile {
            Some(path) => {
                command
                    .args([
                        "-c",
                        if member_profile {
                            "cli_auth_credentials_store=\"file\""
                        } else {
                            "cli_auth_credentials_store=\"keyring\""
                        },
                    ])
                    .env("CODEX_HOME", path);
            }
            None => {
                if let Some(path) = std::env::var_os("CODEX_HOME") {
                    command.env("CODEX_HOME", path);
                }
            }
        }
        let mut owner = AccountProcess::new(
            spawn_owned_host_process(&mut command).map_err(|_| "codex_account_start_failed")?,
        );
        let input = ChildStdin::from_std(
            owner
                .0
                .child
                .stdin
                .take()
                .ok_or("codex_account_stdin_unavailable")?,
        )
        .map_err(|_| "codex_account_stdin_unavailable")?;
        let output = BufReader::new(
            ChildStdout::from_std(
                owner
                    .0
                    .child
                    .stdout
                    .take()
                    .ok_or("codex_account_stdout_unavailable")?,
            )
            .map_err(|_| "codex_account_stdout_unavailable")?,
        );
        let stderr = owner
            .0
            .child
            .stderr
            .take()
            .ok_or("codex_account_stderr_unavailable")?;
        let stderr =
            ChildStderr::from_std(stderr).map_err(|_| "codex_account_stderr_unavailable")?;
        let (diagnostics, mut startup) = watch::channel(None);
        tokio::spawn(read_diagnostics(stderr, diagnostics));
        let mut server = Self {
            owner: Arc::new(Mutex::new(owner)),
            input,
            output,
            sequence: 0,
        };
        if let Err(error) = server.rpc("initialize",json!({"clientInfo":{"name":"achbit","title":"Achbit","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}})).await {
            if matches!(error.as_str(), "codex_account_disconnected" | "codex_account_rpc_timeout") {
                // stdout EOF and the final stderr diagnostic can arrive in either order.
                let _ = timeout(Duration::from_millis(150), startup.wait_for(Option::is_some)).await;
                if let Some(code) = *startup.borrow() { return Err(code.to_owned()); }
            }
            return Err(error);
        }
        server.write(json!({"method":"initialized"})).await?;
        Ok(server)
    }
    async fn write(&mut self, msg: Value) -> Result<(), String> {
        let mut bytes = serde_json::to_vec(&msg).map_err(|_| "codex_account_invalid_request")?;
        bytes.push(b'\n');
        self.input
            .write_all(&bytes)
            .await
            .map_err(|_| "codex_account_disconnected")?;
        self.input
            .flush()
            .await
            .map_err(|_| "codex_account_disconnected".into())
    }
    async fn message(&mut self) -> Result<Value, String> {
        let frame = next_frame(&mut self.output)
            .await
            .map_err(|_| "codex_account_invalid_frame")?
            .ok_or("codex_account_disconnected")?;
        serde_json::from_slice(&frame).map_err(|_| "codex_account_invalid_reply".into())
    }
    async fn rpc(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.sequence += 1;
        let id = self.sequence;
        let deadline = if method == "initialize" {
            Duration::from_secs(75)
        } else {
            RPC_TIMEOUT
        };
        timeout(deadline, async {
            self.write(json!({"id":id,"method":method,"params":params}))
                .await?;
            loop {
                let reply = self.message().await?;
                if reply["id"].as_u64() != Some(id) || reply.get("method").is_some() {
                    continue;
                }
                return reply.get("result").cloned().ok_or_else(|| {
                    reply["error"]["message"]
                        .as_str()
                        .and_then(account_diagnostic)
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("codex_account_rpc_failed: {method}"))
                });
            }
        })
        .await
        .map_err(|_| "codex_account_rpc_timeout")?
    }
    async fn state(&mut self) -> Result<Value, String> {
        let reply = self
            .rpc("account/read", json!({"refreshToken":false}))
            .await?;
        match reply.get("account") {
            Some(Value::Null) => Ok(json!({"state":"signedOut"})),
            Some(account) if account["type"].is_string() => {
                Ok(json!({"state":"signedIn","account":{
                    "type":account["type"],"label":account["email"].as_str(),"plan":account["planType"].as_str()
                }}))
            }
            _ => Err("codex_account_invalid_status".into()),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Pending,
    SignedIn,
    Cancelled,
    Expired,
    Failed(&'static str),
}
impl Outcome {
    fn completed(params: &Value) -> Self {
        if params["success"] == true {
            return Self::SignedIn;
        }
        let message = params["error"].as_str().unwrap_or("").to_ascii_lowercase();
        if message == "login timed out" || message.contains("timed out waiting for browser") {
            Self::Expired
        } else if matches!(
            message.as_str(),
            "login cancelled"
                | "login canceled"
                | "login cancelled by user"
                | "login canceled by user"
        ) {
            Self::Cancelled
        } else if message.starts_with("login server error:") {
            Self::Failed("codex_account_login_callback_failed")
        } else {
            Self::Failed("codex_account_login_failed")
        }
    }

    fn state(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::SignedIn => "signedIn",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
            Self::Failed(_) => "failed",
        }
    }
}

struct Login {
    owner: PathBuf,
    process: Arc<Mutex<AccountProcess>>,
    attempt: String,
    url: String,
    cancel: Option<oneshot::Sender<()>>,
    result: watch::Receiver<Outcome>,
    started: Instant,
}
impl Login {
    async fn cancel_and_wait(&mut self) -> Result<(), String> {
        if *self.result.borrow() != Outcome::Pending {
            return Ok(());
        }
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
        timeout(
            RPC_TIMEOUT * 2 + Duration::from_secs(8),
            self.result.wait_for(|o| *o != Outcome::Pending),
        )
        .await
        .map_err(|_| "codex_account_cancel_timeout")?
        .map_err(|_| "codex_account_cancel_failed")?;
        Ok(())
    }
    fn snapshot(&self) -> Value {
        let outcome = *self.result.borrow();
        if outcome == Outcome::Pending {
            json!({"state":"pending","login":{"attemptId":self.attempt,"url":self.url}})
        } else if let Outcome::Failed(error) = outcome {
            json!({"state":"failed","error":error})
        } else {
            json!({"state":outcome.state()})
        }
    }
}
type Slot = Arc<AsyncMutex<Option<Login>>>;
#[derive(Default)]
struct ProfileSlot {
    login: Slot,
    owner: Option<PathBuf>,
}
static LOGINS: LazyLock<Mutex<HashMap<PathBuf, ProfileSlot>>> = LazyLock::new(Mutex::default);
fn set_slot_owner(profile: &Path, owner: Option<&Path>) -> Result<(), String> {
    // The caller holds a strong slot reference and its async lock, so it cannot be retired.
    LOGINS
        .lock()
        .map_err(|_| "codex_account_lock_failed")?
        .get_mut(profile)
        .ok_or("codex_account_slot_missing")?
        .owner = owner.map(Path::to_owned);
    Ok(())
}
fn slot(home: &Path) -> Result<Slot, String> {
    let mut slots = LOGINS.lock().map_err(|_| "codex_account_lock_failed")?;
    slots.retain(|_, s| {
        Arc::strong_count(&s.login) > 1
            || s.login.try_lock().map_or(true, |lock| {
                lock.as_ref()
                    .is_some_and(|l| l.started.elapsed() < LOGIN_TIMEOUT + RECENT)
            })
    });
    Ok(slots.entry(home.to_owned()).or_default().login.clone())
}
/// A shared official profile may hold another registration's browser flow.
pub(super) async fn release(home: &Path) -> Result<(), String> {
    let slots: Vec<_> = LOGINS
        .lock()
        .map_err(|_| "codex_account_lock_failed")?
        .iter()
        .filter(|(_, entry)| entry.owner.as_deref() == Some(home))
        .map(|(profile, entry)| (profile.clone(), entry.login.clone()))
        .collect();
    for (profile, slot) in slots {
        let mut active = slot.lock().await;
        if let Some(login) = active.as_mut().filter(|login| login.owner == home) {
            // An aborted monitor leaves the OS process handle with the registration.
            if let Err(error) = login.cancel_and_wait().await {
                if login.result.has_changed().is_ok() {
                    return Err(error);
                }
            }
            login
                .process
                .lock()
                .map_err(|_| "codex_account_lock_failed")?
                .stop()?;
            set_slot_owner(&profile, None)?;
            *active = None;
        }
    }
    Ok(())
}

fn authorization_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.username().is_empty()
            && u.password().is_none()
            && u.port_or_known_default() == Some(443)
            && matches!(
                u.host_str(),
                Some("auth.openai.com") | Some("auth0.openai.com")
            )
    })
}
async fn monitor(
    mut server: Server,
    attempt: String,
    mut cancel: oneshot::Receiver<()>,
) -> Outcome {
    let read = async {
        loop {
            let message = server.message().await?;
            let params = &message["params"];
            if message["method"] == "account/login/completed" && params["loginId"] == attempt {
                return Ok::<_, String>(Outcome::completed(params));
            }
        }
    };
    let outcome = tokio::select! { biased;
        result = timeout(LOGIN_TIMEOUT, read) => match result { Ok(Ok(o)) => return o, Ok(Err(_)) => return Outcome::Failed("codex_account_login_transport_failed"), Err(_) => Outcome::Expired },
        _ = &mut cancel => Outcome::Cancelled,
    };
    // A callback can win the race with cancellation. Read the account when the
    // CLI no longer recognizes this login instead of asserting a cancellation.
    let reply = server
        .rpc("account/login/cancel", json!({"loginId":attempt}))
        .await;
    if reply.is_ok_and(|r| r["status"] == "canceled") {
        return outcome;
    }
    match server.state().await {
        Ok(v) if v["state"] == "signedIn" => Outcome::SignedIn,
        _ => outcome,
    }
}
fn windows(reply: &Value) -> Result<Value, String> {
    let mut all = Vec::new();
    let mut credits = Vec::new();
    let buckets: Vec<(&str, &Value)> = match reply["rateLimitsByLimitId"]
        .as_object()
        .filter(|b| !b.is_empty())
    {
        Some(map) => map.iter().map(|(k, v)| (k.as_str(), v)).collect(),
        None if reply["rateLimits"].is_object() => vec![("codex", &reply["rateLimits"])],
        _ => return Err("codex_account_invalid_limits".into()),
    };
    for (bucket, value) in buckets {
        let label = value["limitName"].as_str().unwrap_or(bucket);
        if let Some(item) = value["credits"].as_object() {
            credits.push(json!({
                "label":label,"hasCredits":item.get("hasCredits").and_then(Value::as_bool),
                "unlimited":item.get("unlimited").and_then(Value::as_bool),"balance":item.get("balance").and_then(Value::as_str)
            }));
        }
        for period in ["primary", "secondary"] {
            let item = &value[period];
            if let Some(percent) = item["usedPercent"].as_f64() {
                all.push(json!({"label":format!("{label} · {period}"),
                    "usedPercent":percent,"windowMinutes":item["windowDurationMins"].as_i64(),"resetsAt":item["resetsAt"].as_i64()}));
            }
        }
    }
    Ok(json!({"kind":"rateLimits","windows":all,"credits":credits}))
}
#[cfg(target_os = "macos")]
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Identity(String, Option<String>);
#[cfg(target_os = "macos")]
impl Identity {
    pub(super) fn from_reply(value: &Value) -> Result<Self, String> {
        if value["account"]["type"] != "chatgpt" {
            return Err("codex_official_account_unavailable".into());
        }
        let user = value["userId"]
            .as_str()
            .filter(|p| !p.is_empty())
            .ok_or("codex_official_identity_unavailable")?;
        Ok(Self(
            user.into(),
            value["workspaceRouting"]["chatgptAccountId"]
                .as_str()
                .map(str::to_owned),
        ))
    }
}
#[cfg(target_os = "macos")]
pub(super) async fn official_identity(
    program: &Path,
    work: &Path,
) -> Result<Option<Identity>, String> {
    let mut server = Server::open(program, work, None, false).await?;
    let reply = server
        .rpc("account/read", json!({"refreshToken":false}))
        .await?;
    if reply["account"].is_null() || reply["account"]["type"] != "chatgpt" {
        return Ok(None);
    }
    Identity::from_reply(&reply).map(Some)
}
#[cfg(target_os = "macos")]
pub(super) async fn member_signed_in(
    program: &Path,
    work: &Path,
    profile: &Path,
) -> Result<bool, String> {
    let mut server = Server::open(program, work, Some(profile), true).await?;
    Ok(server.state().await?["state"] == "signedIn")
}

pub(super) async fn command(
    program: &Path,
    home: &Path,
    source: &str,
    action: &str,
    input: &Value,
) -> Result<Value, String> {
    #[cfg(target_os = "macos")]
    if source == "member-auto" {
        if let Some((profile, current)) = super::codex_controller::source(program, home).await? {
            if action == "logout" || action == "cancel" {
                return Err("codex_shared_account_logout_unavailable".into());
            }
            if !matches!(action, "status" | "usage" | "login") {
                return Err("external_account_action_unsupported".into());
            }
            let trusted = tempfile::tempdir().map_err(|_| "codex_account_profile_unavailable")?;
            let mut file = Server::open(program, trusted.path(), Some(&profile), true).await?;
            let observed = file
                .rpc("account/read", json!({"refreshToken":false}))
                .await?;
            if current != Identity::from_reply(&observed)? {
                return Err("codex_official_identity_mismatch".into());
            }
            let mut result = json!({"state":"signedIn","sharedLogin":true,"canSignOut":false,
                "accountProfile":"official","account":{"type":"chatgpt","label":observed["account"]["email"],"plan":observed["account"]["planType"]}});
            if action == "usage" {
                match file
                    .rpc("account/rateLimits/read", json!({}))
                    .await
                    .and_then(|r| windows(&r))
                {
                    Ok(r) => result["usage"] = r,
                    Err(e) => result["error"] = Value::from(e),
                }
            }
            return Ok(result);
        }
    }
    let source = if source == "member-auto" {
        "member"
    } else {
        source
    };
    let managed = match source {
        "managed" | "member" => Some(
            session_home::directory(home, ".codex".as_ref())
                .map_err(|_| "codex_account_profile_invalid")?,
        ),
        "official" => None,
        _ => return Err("codex_account_profile_invalid".into()),
    };
    let profile = managed
        .clone()
        .or_else(|| std::env::var_os("CODEX_HOME").map(PathBuf::from))
        .or_else(|| std::env::home_dir().map(|p| p.join(".codex")))
        .filter(|p| p.is_absolute())
        .ok_or("codex_account_profile_invalid")?;
    let profile = profile.canonicalize().unwrap_or(profile);
    let slot = slot(&profile)?;
    let mut active = slot.lock().await;
    if let Some(login) = active.as_mut() {
        if login.owner != home && *login.result.borrow() == Outcome::Pending {
            if matches!(action, "status" | "usage") {
                return Ok(json!({"state":"pending"}));
            }
            return Err("codex_account_login_in_other_registration".into());
        }
        let outcome = *login.result.borrow();
        if action == "cancel" && input["attemptId"].as_str() != Some(&login.attempt) {
            return Err("codex_account_stale_attempt".into());
        }
        if matches!(action, "cancel" | "logout") && outcome == Outcome::Pending {
            login.cancel_and_wait().await?;
        }
        if action == "cancel" || (action != "logout" && *login.result.borrow() == Outcome::Pending)
        {
            return Ok(login.snapshot());
        }
        if action == "status"
            && matches!(
                *login.result.borrow(),
                Outcome::Expired | Outcome::Failed(_) | Outcome::Cancelled
            )
        {
            let outcome = login.snapshot();
            set_slot_owner(&profile, None)?;
            *active = None;
            return Ok(outcome);
        }
        set_slot_owner(&profile, None)?;
        *active = None;
    } else if action == "cancel" {
        return Err("codex_account_stale_attempt".into());
    }
    let mut server = match Server::open(program, home, managed.as_deref(), source == "member").await
    {
        Ok(server) => server,
        Err(error) if matches!(action, "status" | "usage") => {
            return Ok(json!({"state":"unknown","error":error}))
        }
        Err(error) => return Err(error),
    };
    match action {
        "status" | "usage" => {
            let mut state = match server.state().await {
                Ok(state) => state,
                Err(error) => return Ok(json!({"state":"unknown","error":error})),
            };
            if action == "usage" && state["state"] == "signedIn" {
                match server
                    .rpc("account/rateLimits/read", json!({}))
                    .await
                    .and_then(|raw| windows(&raw))
                {
                    Ok(usage) => state["usage"] = usage,
                    Err(error) => state["error"] = json!(error),
                }
            }
            Ok(state)
        }
        "login" => {
            let state = server.state().await?;
            if state["state"] == "signedIn" {
                return Ok(state);
            }
            let login = server
                .rpc("account/login/start", json!({"type":"chatgpt"}))
                .await?;
            let url = login["authUrl"]
                .as_str()
                .filter(|s| authorization_url(s))
                .ok_or("codex_account_invalid_auth_url")?;
            let attempt = login["loginId"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256)
                .ok_or("codex_account_invalid_login")?
                .to_owned();
            let (cancel, rx) = oneshot::channel();
            let (write, result) = watch::channel(Outcome::Pending);
            let id = attempt.clone();
            set_slot_owner(&profile, Some(home))?;
            let process = Arc::clone(&server.owner);
            let cleanup = Arc::clone(&process);
            tokio::spawn(async move {
                let outcome = monitor(server, id, rx).await;
                // Publish completion after reaping the process tree. The handle stays
                // with the registration so removal can retry failed process cleanup.
                let stopped = cleanup.lock().is_ok_and(|mut p| p.stop().is_ok());
                write.send_replace(if stopped {
                    outcome
                } else {
                    Outcome::Failed("external_account_process_cleanup_failed")
                });
            });
            let pending = Login {
                process,
                owner: home.to_owned(),
                attempt,
                url: url.to_owned(),
                cancel: Some(cancel),
                result,
                started: Instant::now(),
            };
            let view = pending.snapshot();
            *active = Some(pending);
            Ok(view)
        }
        "logout" => {
            server.rpc("account/logout", Value::Null).await?;
            server.state().await
        }
        _ => Err("codex_account_action_unsupported".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_login_timeout_and_callback_failure_keep_distinct_receipts() {
        assert!(matches!(
            Outcome::completed(&json!({"success":false,"error":"Login timed out"})),
            Outcome::Expired
        ));
        assert!(matches!(
            Outcome::completed(
                &json!({"success":false,"error":"Login server error: private callback detail"})
            ),
            Outcome::Failed("codex_account_login_callback_failed")
        ));
        assert!(matches!(
            Outcome::completed(&json!({"success":false})),
            Outcome::Failed("codex_account_login_failed")
        ));
        assert!(matches!(
            Outcome::completed(&json!({"success":true})),
            Outcome::SignedIn
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn account_receipts_preserve_identity_and_only_safe_official_diagnostics() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let cli = tmp.path().join("fixture-cli");
        let private = "private-fixture-data";
        let write_cli = |text| {
            std::fs::write(&cli, text).unwrap();
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        };
        write_cli(
            r#"#!/bin/sh
read -r init
echo 'WARNING: unable to create PATH aliases: Operation not permitted' >&2
echo 'Error: failed to initialize sqlite state runtime: unable to open database file private-fixture-data' >&2
exit 1
"#,
        );
        let startup = command(&cli, tmp.path(), "managed", "status", &Value::Null)
            .await
            .unwrap();
        assert_eq!(
            startup,
            json!({"state":"unknown","error":"codex_account_sqlite_open"})
        );

        write_cli(
            r#"#!/bin/sh
read -r init
echo '{"id":1,"result":{}}'
read -r initialized
read -r account
echo '{"id":2,"result":{"account":{"type":"chatgpt","planType":"plus"}}}'
read -r usage
echo '{"id":3,"error":{"code":-32000,"message":"attempt to write a readonly database private-fixture-data"}}'
"#,
        );
        let partial = command(&cli, tmp.path(), "managed", "usage", &Value::Null)
            .await
            .unwrap();
        assert_eq!(partial["state"], "signedIn");
        assert_eq!(partial["account"]["type"], "chatgpt");
        assert_eq!(partial["error"], "codex_account_sqlite_readonly");
        assert!(partial.get("usage").is_none() && !partial.to_string().contains(private));
        assert_eq!(
            account_diagnostic("database is locked"),
            Some("codex_account_sqlite_busy")
        );
        assert_eq!(
            account_diagnostic("Error: Operation not permitted"),
            Some("codex_account_access_denied")
        );
        assert_eq!(account_diagnostic("WARNING: proceeding, even though we could not create PATH aliases: Operation not permitted"),None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn release_targets_the_login_owner_even_for_a_shared_profile() {
        let dirs = tempfile::tempdir().unwrap();
        let home = dirs.path().join("owner");
        let shared = dirs.path().join("shared-official-profile");
        let profile = slot(&shared).unwrap();
        set_slot_owner(&shared, Some(&home)).unwrap();
        let unrelated = slot(&dirs.path().join("another-profile")).unwrap();
        let _busy_request = unrelated.lock().await;
        let (cancel, mut cancellation) = oneshot::channel();
        let (outcome, result) = watch::channel(Outcome::Pending);
        let mut cmd = std::process::Command::new("/bin/sleep");
        cmd.arg("60");
        let process = Arc::new(Mutex::new(AccountProcess::new(
            spawn_owned_host_process(&mut cmd).unwrap(),
        )));
        *profile.lock().await = Some(Login {
            owner: home.clone(),
            process: process.clone(),
            attempt: "local-test".into(),
            url: String::new(),
            cancel: Some(cancel),
            result,
            started: Instant::now(),
        });
        release(&dirs.path().join("different-owner")).await.unwrap();
        assert!(matches!(
            cancellation.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        let release_task = tokio::spawn(async move { release(&home).await });
        timeout(Duration::from_secs(2), cancellation)
            .await
            .unwrap()
            .unwrap();
        assert!(!release_task.is_finished());
        outcome.send_replace(Outcome::Cancelled);
        release_task.await.unwrap().unwrap();
        assert!(profile.lock().await.is_none());
        assert!(process
            .lock()
            .unwrap()
            .0
            .child
            .try_wait()
            .unwrap()
            .is_some());
    }

    #[test]
    fn official_browser_origin_and_rate_limit_projection() {
        assert!(authorization_url(
            "https://auth.openai.com/oauth/authorize?state=example"
        ));
        for url in [
            "http://auth.openai.com",
            "https://auth.openai.com.example.org",
            "https://user@auth.openai.com",
            "https://auth.openai.com:444/redirect",
            "javascript:alert(1)",
        ] {
            assert!(!authorization_url(url), "{url}");
        }
        let result = windows(&json!({
            "rateLimits":{"primary":{"usedPercent":99}},
            "rateLimitsByLimitId":{
                "standard":{"limitName":"Standard","credits":{"hasCredits":true,"unlimited":false,"balance":"8.5","private":"fixture-private"},"primary":{"usedPercent":14,"windowDurationMins":300,"resetsAt":123}},
                "review":{"primary":null,"secondary":{"usedPercent":0,"windowDurationMins":10080},"extra":"fixture-private"}
            }
        })).unwrap();
        let items = result["windows"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(result["credits"][0]["balance"], "8.5");
        assert!(items
            .iter()
            .any(|x| x["usedPercent"] == 14.0 && x["resetsAt"] == 123));
        assert!(items
            .iter()
            .any(|x| x["usedPercent"] == 0.0 && x["resetsAt"].is_null()));
        assert!(!result.to_string().contains("fixture-private"));
        assert!(windows(&json!({})).is_err());
    }
}
