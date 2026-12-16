//! Account-only client for the registered DeepSeek Harness Web Host. The official
//! /connect exchange gives this process a private local Peer. Platform credentials,
//! authorization exchange and wallet queries remain inside the vendor Host.
use super::{account::AccountProcess, next_frame, session_home};
use achbit_host_connection::process::spawn_owned_host_process;
use reqwest::{header, redirect::Policy, Client, Url};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{LazyLock, Mutex},
    time::Duration,
};
use tokio::{
    io::BufReader,
    process::ChildStdout,
    sync::{mpsc, oneshot},
    time::{timeout, Instant},
};

const START_TIMEOUT: Duration = Duration::from_secs(45);
const RPC_TIMEOUT: Duration = Duration::from_secs(25);
const IDLE: Duration = Duration::from_secs(20);
const LOGIN_LIFETIME: Duration = Duration::from_secs(15 * 60);
const INVALID: &str = "dsh_account_invalid_response";

pub(super) struct Host {
    process: AccountProcess,
    program: PathBuf,
    origin: Url,
    http: Client,
    peer: header::HeaderValue,
    sequence: u64,
    _private_profile: Option<tempfile::TempDir>,
}

fn connect_url(entry: &str) -> Result<Url, String> {
    let mut url = Url::parse(entry).map_err(|_| INVALID)?;
    if url.scheme() != "http"
        || !matches!(url.host_str(), Some("127.0.0.1" | "localhost"))
        || url.port().is_none()
        || url.path() != "/"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !url
            .query_pairs()
            .any(|(name, value)| name == "token" && !value.is_empty())
    {
        return Err("dsh_account_invalid_local_host".into());
    }
    url.set_path("/connect");
    url.query_pairs_mut().append_pair("interactions", "none");
    Ok(url)
}

fn authorize_url(value: &Value) -> Result<&str, String> {
    let source = value.as_str().ok_or(INVALID)?;
    let url = Url::parse(source).map_err(|_| INVALID)?;
    if url.scheme() != "https"
        || url.host_str() != Some("platform.deepseek.com")
        || url.port().is_some()
        || url.path() != "/dsh/authorize"
        || url.fragment().is_some()
        || url.password().is_some()
        || !url.username().is_empty()
    {
        return Err("dsh_account_invalid_authorization_url".into());
    }
    Ok(source)
}

impl Host {
    async fn open(program: &Path, home: &Path, profile: &Profile) -> Result<Self, String> {
        #[cfg(unix)]
        let mut cmd = match (super::dsh_install::Install::resolve(program), profile) {
            (_, Profile::Managed(_)) => super::dsh_install::private_command(program, home)?,
            (Some(installation), _) => installation.command(),
            (None, _) => return Err("dsh_official_account_installation_unverified".into()),
        };
        #[cfg(not(unix))]
        let mut cmd = super::account::cli_command(super::protocol::Kind::Dsh, program)?;
        // A vendor account query may refer to a legacy file. Never load plugins or
        // project settings from the writable member home that used to contain it.
        let credential = profile.credential_path();
        let private_profile = credential
            .map(|_| tempfile::tempdir())
            .transpose()
            .map_err(|e| e.to_string())?;
        let home = private_profile.as_ref().map_or(home, |dir| dir.path());
        cmd.env_clear()
            .current_dir(home)
            .args(["--profile", "web"])
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for key in [
            "SystemRoot",
            "TMPDIR",
            "TMP",
            "TEMP",
            "LANG",
            "LC_ALL",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "NO_PROXY",
        ] {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        profile.environment(&mut cmd, home)?;
        if let Some(path) = credential {
            let patch = home.join("account.yml");
            let patch_body = serde_json::json!([{"id":"credentials","config":{"path":path}}]);
            std::fs::write(&patch, patch_body.to_string()).map_err(|e| e.to_string())?;
            cmd.arg("--patch").arg(patch);
        }
        // The first web flag ends global option parsing in the vendor launcher.
        cmd.args(["--no-open", "--host", "127.0.0.1", "--port", "0"]);
        let resolved = achbit_kernel_runtime::shell_environment::resolved_agent_shell_path()
            .map_err(|_| "dsh_account_invalid_path")?;
        let mut path: Vec<PathBuf> = std::env::split_paths(&resolved).collect();
        if let Some(dir) = program.parent() {
            path.insert(0, dir.into());
        }
        cmd.env(
            "PATH",
            std::env::join_paths(path).map_err(|_| "dsh_account_invalid_path")?,
        );
        let mut host = Self::attach(cmd, program).await?;
        host._private_profile = private_profile;
        Ok(host)
    }
    pub(super) async fn attach(
        mut cmd: std::process::Command,
        program: &Path,
    ) -> Result<Self, String> {
        let mut owner = AccountProcess::new(
            spawn_owned_host_process(&mut cmd).map_err(|_| "dsh_account_start_failed")?,
        );
        let stdout = ChildStdout::from_std(
            owner
                .0
                .child
                .stdout
                .take()
                .ok_or("dsh_account_missing_stdout")?,
        )
        .map_err(|_| "dsh_account_missing_stdout")?;
        let mut lines = BufReader::new(stdout);
        let connect = timeout(START_TIMEOUT, async {
            while let Some(line) = next_frame(&mut lines).await? {
                if let Some(entry) = std::str::from_utf8(&line)
                    .ok()
                    .and_then(|l| l.trim().strip_prefix("dsh web: http://"))
                {
                    return connect_url(&format!("http://{entry}"));
                }
            }
            Err("dsh_account_host_unavailable".into())
        })
        .await
        .map_err(|_| "dsh_account_host_timeout")??;
        tokio::spawn(async move {
            let _ = tokio::io::copy(&mut lines, &mut tokio::io::sink()).await;
        });
        let origin = connect.join("/").map_err(|_| INVALID)?;
        let http = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(RPC_TIMEOUT)
            .build()
            .map_err(|_| "dsh_account_transport_unavailable")?;
        let response = http
            .get(connect)
            .send()
            .await
            .map_err(|_| "dsh_account_connect_failed")?;
        if response.status() != reqwest::StatusCode::FOUND {
            return Err("dsh_account_operator_unavailable".into());
        }
        // Only the API Peer just issued to our own connection, for this Host's origin.
        let cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .filter(|v| v.contains('='))
            .ok_or("dsh_account_peer_missing")?;
        let mut peer = header::HeaderValue::from_str(cookie).map_err(|_| INVALID)?;
        peer.set_sensitive(true);
        Ok(Self {
            process: owner,
            program: program.into(),
            origin,
            http,
            peer,
            sequence: 0,
            _private_profile: None,
        })
    }

    async fn call(&mut self, method: &str, args: Value) -> Result<Value, String> {
        self.endpoint("account", method, args, 256 * 1024).await
    }
    pub(super) async fn endpoint(
        &mut self,
        namespace: &str,
        method: &str,
        args: Value,
        limit: usize,
    ) -> Result<Value, String> {
        self.sequence += 1;
        let id = self.sequence.to_string();
        let endpoint = format!("{namespace}/{method}");
        let url = self
            .origin
            .join(&format!("api/{endpoint}"))
            .map_err(|_| INVALID)?;
        let mut resp = self.http.post(url).header(header::COOKIE, self.peer.clone())
            .json(&json!({"type":"client-request","method":endpoint,"rpcId":id,"payload":{"args":args}}))
            .send().await.map_err(|_| "dsh_account_transport_failed")?;
        if !resp.status().is_success() {
            return Err(format!("dsh_account_host_http_{}", resp.status().as_u16()));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|_| INVALID)? {
            if bytes.len() + chunk.len() > limit {
                return Err(INVALID.into());
            }
            bytes.extend(chunk);
        }
        let msg: Value = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        if msg["type"] != "server-response" || msg["rpcId"] != id {
            return Err(INVALID.into());
        }
        if msg["result"]["ok"] != true {
            if namespace == "session" {
                let code = msg
                    .pointer("/result/error/code")
                    .and_then(Value::as_str)
                    .unwrap_or("unavailable");
                return Err(format!("dsh_session_read_failed: {code}"));
            }
            return Err(format!("dsh_account_remote_failed_{method}"));
        }
        msg["result"]
            .get("value")
            .cloned()
            .ok_or_else(|| INVALID.into())
    }

    async fn read(&mut self) -> Result<Value, String> {
        self.call("getState", json!({})).await
    }

    async fn cancel_before_switch(&mut self) -> Result<(), String> {
        let view = project_state(&self.read().await?)?;
        if view["state"] == "pending" {
            let settled = self
                .call(
                    "cancelSignIn",
                    json!({"attemptId":view["login"]["attemptId"]}),
                )
                .await?;
            if project_state(&settled)?["state"] == "pending" {
                return Err("dsh_account_program_switch_pending".into());
            }
        }
        Ok(())
    }

    async fn handle(
        &mut self,
        action: &str,
        attempt: Option<&str>,
        client: &Value,
    ) -> Result<Value, String> {
        let mut view = self.read().await?;
        match action {
            "login" if view["status"] != "credential-stored" => {
                let callback = self.origin.origin().ascii_serialization();
                view = self
                    .call(
                        "startSignIn",
                        json!({"client":client,"callbackOrigin":callback,"loginSource":"web"}),
                    )
                    .await?;
                let deadline = Instant::now() + Duration::from_secs(4);
                while view["attempt"]["phase"] == "initializing" && Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(180)).await;
                    view = self.read().await?;
                }
            }
            "cancel" => {
                let id = attempt
                    .filter(|id| !id.is_empty() && Some(*id) == view["attempt"]["id"].as_str())
                    .ok_or("dsh_account_stale_attempt")?;
                view = self.call("cancelSignIn", json!({"attemptId":id})).await?;
            }
            "logout" => {
                view = self.call("signOut", json!({"client":client})).await?;
            }
            "status" | "login" | "usage" => {}
            _ => return Err("external_account_action_unsupported".into()),
        }
        let result = project_state(&view)?;
        if view["status"] != "credential-stored" || result["state"] == "pending" {
            return Ok(result);
        }
        // Presence alone does not prove an accepted, current credential. Only a
        // ready vendor account response supports the 'signedIn' projection.
        let (method, error) = if action == "usage" {
            ("getBalance", "dsh_account_balance_unavailable")
        } else {
            ("getProfile", "dsh_account_profile_unavailable")
        };
        let details = self.call(method, json!({"client":client})).await;
        if let Ok(value) = details {
            if let Some(ready) = account_details(action, &value) {
                return Ok(ready);
            }
        }
        // A rejected grant may have been removed by the vendor. Keep the exit
        // action when details fail and the last known state still held a grant.
        let signed_out = self.read().await.is_ok_and(|v| v["status"] == "signed-out");
        Ok(unavailable_details(signed_out, error))
    }
}

fn account_details(action: &str, data: &Value) -> Option<Value> {
    if data["status"] != "ready" {
        return None;
    }
    let mut result = json!({"state":"signedIn","canSignOut":true,"account":{"type":"platform"}});
    if action == "usage" {
        result["usage"] = wallets(data).ok()?;
    } else {
        let profile = data.get("value")?.as_object()?;
        if let Some(name) = profile.get("name").and_then(Value::as_str) {
            result["account"]["label"] = json!(name);
        }
    }
    Some(result)
}

fn unavailable_details(signed_out: bool, error: &str) -> Value {
    if signed_out {
        json!({"state":"signedOut"})
    } else {
        json!({"state":"unknown","canSignOut":true,"error":error})
    }
}

fn project_state(view: &Value) -> Result<Value, String> {
    let stored = match view["status"].as_str() {
        Some("signed-out") => false,
        Some("credential-stored") => true,
        _ => return Err(INVALID.into()),
    };
    let a = &view["attempt"];
    let state = match a["phase"].as_str() {
        Some("initializing" | "waiting-browser" | "exchanging" | "committing") => {
            let id = a["id"].as_str().filter(|s| !s.is_empty()).ok_or(INVALID)?;
            let mut reply = json!({"state":"pending","login":{"attemptId":id}});
            if a["phase"] == "waiting-browser" {
                reply["login"]["url"] = json!(authorize_url(&a["authorizeUrl"])?);
            }
            return Ok(reply);
        }
        Some("cancelled") if !stored => "cancelled",
        Some("expired") if !stored => "expired",
        Some("failed") if !stored => {
            let code = match a["errorCode"].as_str() {
                Some(k @ ("no-response" | "network" | "protocol" | "expired" | "storage")) => k,
                _ => "unknown",
            };
            return Ok(json!({"state":"failed","error":format!("dsh_account_signin_{code}")}));
        }
        _ if stored => "unknown",
        _ if a.is_null() || a["phase"] == "succeeded" => "signedOut",
        _ => return Err(INVALID.into()),
    };
    Ok(json!({"state":state}))
}

fn wallets(details: &Value) -> Result<Value, String> {
    let mut balances = Vec::new();
    for (field, kind) in [("value", "recharge"), ("bonusWallets", "bonus")] {
        for row in details[field].as_array().ok_or(INVALID)? {
            let currency = row["currency"]
                .as_str()
                .filter(|c| matches!(*c, "CNY" | "USD"))
                .ok_or(INVALID)?;
            let decimal = row["balance"]
                .as_str()
                .filter(|s| {
                    !s.is_empty() && s.len() <= 128 && s.parse::<f64>().is_ok_and(f64::is_finite)
                })
                .ok_or(INVALID)?;
            balances.push(json!({"currency":currency,"wallet":kind,"total":decimal}));
        }
    }
    Ok(json!({"kind":"balance","balances":balances}))
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum Profile {
    Managed(PathBuf),
    #[cfg(unix)]
    Credential(PathBuf),
    Official,
}

impl Profile {
    fn credential_path(&self) -> Option<&Path> {
        match self {
            #[cfg(unix)]
            Self::Credential(path) => Some(path),
            Self::Managed(_) | Self::Official => None,
        }
    }

    fn environment(&self, cmd: &mut std::process::Command, home: &Path) -> Result<(), String> {
        match self {
            Self::Official => {
                // Let the installed CLI resolve its own profile and credential storage.
                for name in ["HOME", "USERPROFILE", "DSH_HOME", "APPDATA", "LOCALAPPDATA"] {
                    if let Some(value) = std::env::var_os(name) {
                        cmd.env(name, value);
                    }
                }
            }
            _ => {
                let dsh = session_home::directory(home, ".dsh".as_ref())
                    .map_err(|_| "dsh_account_home_invalid")?;
                cmd.env("HOME", home)
                    .env("USERPROFILE", home)
                    .env("DSH_HOME", dsh);
                #[cfg(windows)]
                {
                    let app_data = session_home::directory(home, "AppData".as_ref())
                        .map_err(|_| "dsh_account_home_invalid")?;
                    for (variable, folder) in [("APPDATA", "Roaming"), ("LOCALAPPDATA", "Local")] {
                        let path = session_home::directory(&app_data, folder.as_ref())
                            .map_err(|_| "dsh_account_home_invalid")?;
                        cmd.env(variable, path);
                    }
                }
            }
        }
        Ok(())
    }
}

struct Request {
    owner: PathBuf,
    program: PathBuf,
    action: String,
    client: Value,
    attempt: Option<String>,
    reply: oneshot::Sender<Result<Value, String>>,
}
enum HostRequest {
    Account(Request),
    Release(PathBuf, oneshot::Sender<Result<(), String>>),
}
type Hosts = HashMap<Profile, mpsc::Sender<HostRequest>>;
static HOSTS: LazyLock<Mutex<Hosts>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) async fn command(
    program: &Path,
    home: &Path,
    source: &str,
    action: &str,
    input: &Value,
) -> Result<Value, String> {
    if !matches!(action, "status" | "usage" | "login" | "cancel" | "logout") {
        return Err("external_account_action_unsupported".into());
    }
    let private = Profile::Managed(home.to_owned());
    let (key, other) = match source {
        "official" => (Profile::Official, private),
        "managed" => (private, Profile::Official),
        _ => return Err("dsh_account_profile_invalid".into()),
    };
    release_profile(&other, home).await?;

    enqueue(program, home, key, action, input).await
}

#[cfg(unix)]
pub(super) async fn credential_stored(program: &Path, path: &Path) -> Result<bool, String> {
    let profile = Profile::Credential(path.into());
    let mut host = Host::open(program, path, &profile).await?;
    let state = host.read().await?;
    match state["status"].as_str() {
        Some("credential-stored") => Ok(true),
        Some("signed-out") => Ok(false),
        _ => Err(INVALID.into()),
    }
}

#[cfg(unix)]
pub(super) async fn shared_command(
    program: &Path,
    registration: &Path,
    path: &Path,
    action: &str,
    input: &Value,
) -> Result<Value, String> {
    if action == "logout" {
        return Err("external_account_logout_at_source".into());
    }
    let mut view = enqueue(
        program,
        registration,
        Profile::Credential(path.to_owned()),
        action,
        input,
    )
    .await?;
    view["sharedLogin"] = true.into();
    view["canSignOut"] = false.into();
    Ok(view)
}

async fn enqueue(
    program: &Path,
    home: &Path,
    key: Profile,
    action: &str,
    input: &Value,
) -> Result<Value, String> {
    // Insert and enqueue under the same lock as idle removal. A request arriving
    // as a host becomes idle starts a fresh one or keeps its current owner alive.
    let language = input["locale"].as_str().filter(|s| {
        !s.is_empty() && s.len() <= 40 && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    });
    let zone = input["timezoneOffsetSeconds"]
        .as_i64()
        .filter(|s| (-50400..=50400).contains(s))
        .unwrap_or(0);
    let client = json!({"version":env!("CARGO_PKG_VERSION"),"locale":language.unwrap_or("en"),"timezoneOffsetSeconds":zone});
    let (reply, result) = oneshot::channel();
    {
        let mut hosts = HOSTS.lock().map_err(|_| "dsh_account_busy")?;
        let sender = hosts.entry(key.clone()).or_insert_with(|| {
            let (tx, rx) = mpsc::channel(16);
            tokio::spawn(serve(key, rx));
            tx
        });
        sender
            .try_send(HostRequest::Account(Request {
                owner: home.into(),
                program: program.into(),
                action: action.to_owned(),
                client,
                attempt: input["attemptId"].as_str().map(str::to_owned),
                reply,
            }))
            .map_err(|_| "dsh_account_busy")?;
    }
    result.await.map_err(|_| "dsh_account_host_closed")?
}

pub(super) async fn release(home: &Path) -> Result<(), String> {
    let credentials: Vec<_> = HOSTS
        .lock()
        .map_err(|_| "dsh_account_busy")?
        .keys()
        .filter(|p| p.credential_path().is_some())
        .cloned()
        .collect();
    for profile in credentials {
        release_profile(&profile, home).await?;
    }
    release_profile(&Profile::Managed(home.into()), home).await?;
    release_profile(&Profile::Official, home).await
}

async fn release_profile(profile: &Profile, home: &Path) -> Result<(), String> {
    let (reply, result) = oneshot::channel();
    {
        let hosts = HOSTS.lock().map_err(|_| "dsh_account_busy")?;
        let Some(sender) = hosts.get(profile) else {
            return Ok(());
        };
        sender
            .try_send(HostRequest::Release(home.into(), reply))
            .map_err(|_| "dsh_account_busy")?;
    }
    result.await.map_err(|_| "dsh_account_host_closed")?
}

// One queue owns the registration directory even when its executable changes.
// Stop the old process tree before opening another Host or releasing the queue.
fn stop_host(host: &mut Option<Host>) -> Result<(), String> {
    if let Some(running) = host {
        running.process.stop()?;
    }
    *host = None;
    Ok(())
}

async fn serve(profile: Profile, mut rx: mpsc::Receiver<HostRequest>) {
    let mut host = None;
    let mut owner: Option<PathBuf> = None;
    let mut lifetime = IDLE;
    loop {
        let req = match timeout(lifetime, rx.recv()).await {
            Ok(Some(r)) => r,
            _ => {
                if stop_host(&mut host).is_err() {
                    lifetime = IDLE;
                    continue;
                }
                let mut hosts = HOSTS.lock().expect("account host registry");
                match rx.try_recv() {
                    Ok(r) => r,
                    Err(_) => {
                        hosts.remove(&profile);
                        break;
                    }
                }
            }
        };
        let req = match req {
            HostRequest::Account(req) => req,
            HostRequest::Release(releasing, reply) => {
                if owner.as_ref() != Some(&releasing) {
                    let _ = reply.send(Ok(()));
                    continue;
                }
                // Allow the vendor to finish a credential commit already in progress
                // before stopping our web host. This operation never signs out the account.
                if lifetime == LOGIN_LIFETIME {
                    if let Some(running) = &mut host {
                        if let Err(error) = running.cancel_before_switch().await {
                            let _ = reply.send(Err(error));
                            continue;
                        }
                    }
                }
                match stop_host(&mut host) {
                    Ok(()) => {
                        owner = None;
                        lifetime = IDLE;
                        let _ = reply.send(Ok(()));
                    }
                    Err(error) => {
                        let _ = reply.send(Err(error));
                    }
                }
                continue;
            }
        };
        if req.reply.is_closed() {
            continue;
        }
        if owner.as_ref().is_some_and(|current| current != &req.owner) && lifetime == LOGIN_LIFETIME
        {
            // The other registration can observe a live login, but cannot acquire its URL,
            // cancel it, or replace the official process until the vendor has settled it.
            if let Some(running) = &mut host {
                match running.read().await.and_then(|v| project_state(&v)) {
                    Ok(view) if view["state"] == "pending" => {
                        let shared = if matches!(req.action.as_str(), "status" | "usage") {
                            Ok(json!({"state":"pending"}))
                        } else {
                            Err("dsh_account_login_in_other_registration".into())
                        };
                        let _ = req.reply.send(shared);
                        continue;
                    }
                    Err(error) => {
                        let _ = req.reply.send(Err(error));
                        continue;
                    }
                    Ok(_) => lifetime = IDLE,
                }
            }
        }
        if let Some(previous) = host
            .as_mut()
            .filter(|h| h.program != req.program || owner.as_ref() != Some(&req.owner))
        {
            if lifetime == LOGIN_LIFETIME {
                // DSH waits for a credential commit already in progress. Do not
                // interrupt that write merely because the registration was edited.
                if previous.cancel_before_switch().await.is_err() {
                    let _ = req
                        .reply
                        .send(Err("dsh_account_program_switch_pending".into()));
                    continue;
                }
            }
            if let Err(e) = stop_host(&mut host) {
                let _ = req.reply.send(Err(e));
                continue;
            }
            lifetime = IDLE;
        }
        if host.is_none() {
            match Host::open(&req.program, &req.owner, &profile).await {
                Ok(opened) => {
                    owner = Some(req.owner.clone());
                    host = Some(opened);
                }
                Err(err) => {
                    let _ = req.reply.send(Err(err));
                    continue;
                }
            }
        }
        if let Some(running) = &mut host {
            let outcome = running
                .handle(&req.action, req.attempt.as_deref(), &req.client)
                .await;
            match &outcome {
                Ok(view) => {
                    lifetime = if view["state"] == "pending" {
                        LOGIN_LIFETIME
                    } else {
                        IDLE
                    }
                }
                Err(err) if err == "dsh_account_transport_failed" => {
                    if let Err(e) = stop_host(&mut host) {
                        let _ = req.reply.send(Err(e));
                        continue;
                    }
                    lifetime = IDLE;
                }
                _ => {}
            }
            let _ = req.reply.send(outcome);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn official_account_uses_vendor_environment_while_managed_keeps_its_private_home() {
        let home = tempfile::tempdir().unwrap();
        let env = |profile: Profile| {
            let mut cmd = std::process::Command::new("dsh");
            cmd.env_clear();
            profile.environment(&mut cmd, home.path()).unwrap();
            cmd.get_envs()
                .map(|(k, v)| (k.to_owned(), v.unwrap().to_owned()))
                .collect::<HashMap<_, _>>()
        };
        let official = env(Profile::Official);
        let managed = env(Profile::Managed(home.path().into()));
        for name in ["HOME", "DSH_HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
            assert_eq!(
                official.get(std::ffi::OsStr::new(name)),
                std::env::var_os(name).as_ref()
            );
        }
        assert_eq!(
            Path::new(&managed[std::ffi::OsStr::new("DSH_HOME")]),
            home.path().join(".dsh")
        );
        assert_eq!(
            Path::new(&managed[std::ffi::OsStr::new("HOME")]),
            home.path()
        );
    }

    #[test]
    fn unavailable_vendor_details_allow_sign_out_only_when_grant_may_remain() {
        assert!(account_details("status", &json!({"status":"failed","error":"secret"})).is_none());
        assert!(account_details(
            "usage",
            &json!({"status":"ready","value":[],"bonusWallets":"invalid"})
        )
        .is_none());
        assert_eq!(
            unavailable_details(false, "dsh_account_profile_unavailable"),
            json!({"state":"unknown","canSignOut":true,"error":"dsh_account_profile_unavailable"})
        );
        assert_eq!(
            unavailable_details(true, "dsh_account_balance_unavailable"),
            json!({"state":"signedOut"})
        );
    }

    #[tokio::test]
    async fn a_changed_registration_program_enters_the_existing_home_queue() {
        let home = tempfile::tempdir().unwrap();
        let (tx, mut rx) = mpsc::channel(2);
        HOSTS
            .lock()
            .unwrap()
            .insert(Profile::Managed(home.path().into()), tx);
        let consume = async {
            for program in ["first", "replacement"] {
                let HostRequest::Account(req) = rx.recv().await.unwrap() else {
                    panic!("expected an account command");
                };
                assert_eq!(req.program, Path::new(program));
                req.reply.send(Ok(json!({"state":"signedOut"}))).unwrap();
            }
        };
        let calls = async {
            for program in ["first", "replacement"] {
                command(
                    Path::new(program),
                    home.path(),
                    "managed",
                    "status",
                    &Value::Null,
                )
                .await
                .unwrap();
            }
        };
        tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(consume, calls)
        })
        .await
        .unwrap();
        HOSTS
            .lock()
            .unwrap()
            .remove(&Profile::Managed(home.path().into()));
    }

    #[tokio::test]
    async fn release_waits_for_the_owned_queue_receipt() {
        let home = tempfile::tempdir().unwrap();
        let (tx, mut rx) = mpsc::channel(2);
        HOSTS
            .lock()
            .unwrap()
            .insert(Profile::Managed(home.path().into()), tx);
        let path = home.path().to_owned();
        let release = tokio::spawn(async move { release(&path).await });
        let HostRequest::Release(releasing, reply) = rx.recv().await.unwrap() else {
            panic!("expected release");
        };
        assert_eq!(releasing, home.path());
        assert!(!release.is_finished());
        reply
            .send(Err("fixture tree still running".into()))
            .unwrap();
        assert_eq!(
            release.await.unwrap().unwrap_err(),
            "fixture tree still running"
        );
        HOSTS
            .lock()
            .unwrap()
            .remove(&Profile::Managed(home.path().into()));
        super::release(home.path()).await.unwrap();
    }

    #[test]
    fn projects_only_the_official_login_and_vendor_status() {
        for (vendor, state) in [
            ("initializing", "pending"),
            ("cancelled", "cancelled"),
            ("expired", "expired"),
            ("failed", "failed"),
        ] {
            assert_eq!(project_state(&json!({"status":"signed-out","attempt":{"phase":vendor,"id":"a","token":"private"}})).unwrap()["state"],state);
        }
        let mut view = json!({"status":"signed-out","attempt":{"id":"abc","phase":"waiting-browser","authorizeUrl":"https://platform.deepseek.com/dsh/authorize?k=1","token":"private"}});
        assert_eq!(
            project_state(&view).unwrap(),
            json!({"state":"pending","login":{"attemptId":"abc","url":"https://platform.deepseek.com/dsh/authorize?k=1"}})
        );
        view["attempt"]["authorizeUrl"] = json!("https://localhost/dsh/authorize");
        assert!(project_state(&view).is_err());
        assert_eq!(
            project_state(&json!({"status":"credential-stored"})).unwrap()["state"],
            "unknown"
        );
        assert!(connect_url("http://example.org:8080/?token=local").is_err());
        assert!(connect_url("http://127.0.0.1:8080/?token=local").is_ok());
    }
    #[test]
    fn projects_cash_and_bonus_independently_without_fabricating_missing_amounts() {
        let input = json!({"value":[{"currency":"CNY","balance":"0E-16"}],"bonusWallets":[{"currency":"CNY","balance":"123456789.01234567890123456"}]});
        assert_eq!(
            wallets(&input).unwrap()["balances"],
            json!([{"currency":"CNY","total":"0E-16","wallet":"recharge"},{"currency":"CNY","total":"123456789.01234567890123456","wallet":"bonus"}])
        );
        assert!(wallets(&json!({"status":"failed"})).is_err());
    }
}
