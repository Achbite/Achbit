//! Host-owned account management for the bundled GitHub plugin.
use crate::prelude::*;
use crate::*;
use achbit_first_party_tools::github_account::{self, Account};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::task::JoinHandle;

#[derive(Debug, Default)]
pub(crate) struct Login {
    generation: u64,
    task: Option<JoinHandle<()>>,
    code: Option<String>,
    error: Option<String>,
    verified_generation: Option<u64>,
}

impl Login {
    fn cancel(&mut self) {
        self.generation += 1;
        if let Some(task) = self.task.take() {
            task.abort();
        }
        self.verified_generation = None;
        self.code = None;
        self.error = None;
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn path(gui: &GuiState) -> PathBuf {
    github_account::binding_path(&gui.paths.directories.config_dir)
}

fn status(gui: &GuiState, started: bool) -> Json<ApiResponse> {
    let stored = match crate::read_optional_json_file(&path(gui)) {
        Ok(stored) => stored,
        Err(e) => return ApiResponse::error("github_account_unavailable", &e),
    };
    let account = match stored.as_ref().filter(|v| !v.is_null()) {
        Some(v) => match serde_json::from_value::<Account>(v.clone()) {
            Ok(a) => Some(a.login),
            Err(e) => return ApiResponse::error("github_account_invalid", &e.to_string()),
        },
        None => None,
    };
    let login = &gui.github_login;
    ApiResponse::ok(
        json!({"account":account, "pending":login.task.is_some(), "code":login.code, "error":login.error,
            "started":started,"generation":login.generation,"connected":login.verified_generation == Some(login.generation)}),
    )
}

pub(crate) async fn get(ReadyState(state): ReadyState) -> Json<ApiResponse> {
    status(&state.gui.lock().expect("gui state lock"), false)
}

pub(crate) async fn start(ReadyState(state): ReadyState) -> Json<ApiResponse> {
    connect(state, false).await
}

pub(crate) async fn link(ReadyState(state): ReadyState) -> Json<ApiResponse> {
    connect(state, true).await
}

fn login_conflict() -> Json<ApiResponse> {
    ApiResponse::error(
        "github_login_conflict",
        "Another GitHub connection action is in progress or has changed. Check the current status and retry.",
    )
}

async fn connect(state: AppState, existing: bool) -> Json<ApiResponse> {
    let (revision, requested_generation) = {
        let gui = state.gui.lock().expect("gui state lock");
        if gui.github_login.task.is_some() {
            return login_conflict();
        }
        (
            gui.user_settings["agent.environmentRevision"]
                .as_u64()
                .unwrap_or(0),
            gui.github_login.generation,
        )
    };
    let executable = tokio::task::spawn_blocking(move || {
        let path = crate::session_environment::host_execution_path(revision)?;
        let dirs = std::env::split_paths(&path).collect::<Vec<_>>();
        let executable = achbit_kernel_runtime::shell_environment::find_command_in("gh", &dirs)
            .ok_or_else(|| "Install GitHub CLI (gh) to connect an account.".to_string())?;
        std::path::absolute(executable).map_err(|error| error.to_string())
    })
    .await;
    let executable = match executable {
        Ok(Ok(path)) => path,
        Ok(Err(e)) => return ApiResponse::error("github_cli_unavailable", &e),
        Err(e) => return ApiResponse::error("github_cli_unavailable", &e.to_string()),
    };
    begin_login(&state.gui, requested_generation, executable, existing)
}

// Only the POST that installs the task may resume the caller's pending read.
// Another action may have started or cancelled during executable discovery.
fn begin_login(
    state: &Arc<Mutex<GuiState>>,
    requested_generation: u64,
    executable: PathBuf,
    existing: bool,
) -> Json<ApiResponse> {
    let mut gui = state.lock().expect("gui state lock");
    if gui.github_login.generation != requested_generation || gui.github_login.task.is_some() {
        return login_conflict();
    }
    gui.github_login.cancel();
    let generation = gui.github_login.generation;
    let owner = Arc::downgrade(state);
    gui.github_login.task = Some(tokio::spawn(async move {
        let result = tokio::time::timeout(Duration::from_secs(16 * 60), async {
            let expected = if existing {
                None
            } else {
                Some(authenticate(&owner, generation, executable.clone()).await?)
            };
            verify(executable, expected.as_ref()).await
        })
        .await
        .map_err(|_| "GitHub authorization expired".to_string())
        .and_then(|v| v);
        if let Some(owner) = owner.upgrade() {
            let mut gui = owner.lock().expect("gui state lock");
            if gui.github_login.generation == generation {
                let result = result
                    .and_then(|account| crate::atomic_write_json(&path(&gui), &json!(account)));
                gui.github_login.verified_generation = result.is_ok().then_some(generation);
                gui.github_login.error = result.err();
                gui.github_login.task = None;
                gui.github_login.code = None;
            }
        }
    }));
    status(&gui, true)
}

// Probe the current CLI identity only on an explicit user action, never at
// startup or on public reads. Persist no token, stderr, or unverified login.
async fn verify(executable: PathBuf, expected: Option<&Account>) -> Result<Account, String> {
    let mut base = github_account::command(&executable);
    base.args(["api", "--hostname", "github.com", "user", "--jq", ".login"])
        .stderr(std::process::Stdio::null());
    let output = tokio::time::timeout(
        Duration::from_secs(25),
        tokio::process::Command::from(base)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| "GitHub account verification timed out")?
    .map_err(|e| e.to_string())?;
    let login = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() || !github_account::valid_login(&login) {
        return Err(
            "No verified GitHub CLI account. Check connectivity or sign in with the browser."
                .into(),
        );
    }
    if expected.is_some_and(|a| !a.login.eq_ignore_ascii_case(&login)) {
        return Err("The active GitHub CLI account changed during sign-in. Reconnect.".into());
    }
    Ok(Account { executable, login })
}

async fn authenticate(
    owner: &Weak<Mutex<GuiState>>,
    generation: u64,
    executable: PathBuf,
) -> Result<Account, String> {
    let mut base = github_account::command(&executable);
    base.args([
        "auth",
        "login",
        "--hostname",
        "github.com",
        "--git-protocol",
        "https",
        "--web",
    ])
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::piped());
    let mut child = tokio::process::Command::from(base)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or("GitHub CLI did not open its status stream")?;
    let mut lines = BufReader::new(stderr).lines();
    let mut account = None;

    while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
        if let Some((_, code)) = line.split_once("one-time code: ") {
            let code = code.trim();
            if code.len() == 9
                && code.as_bytes()[4] == b'-'
                && code
                    .bytes()
                    .enumerate()
                    .all(|(i, b)| i == 4 || b.is_ascii_uppercase() || b.is_ascii_digit())
            {
                if let Some(owner) = owner.upgrade() {
                    let mut gui = owner.lock().expect("gui state lock");
                    if gui.github_login.generation == generation {
                        gui.github_login.code = Some(code.to_owned());
                    }
                }
            }
        } else if let Some((_, user)) = line.split_once("Logged in as ") {
            if github_account::valid_login(user.trim()) {
                account = Some(user.trim().to_owned());
            }
        }
    }
    let exit = child.wait().await.map_err(|e| e.to_string())?;
    if !exit.success() {
        return Err(format!("GitHub CLI sign-in failed ({exit})."));
    }
    Ok(Account {
        executable,
        login: account.ok_or("GitHub CLI did not identify the signed-in account")?,
    })
}

pub(crate) async fn cancel(ReadyState(state): ReadyState) -> Json<ApiResponse> {
    let mut gui = state.gui.lock().expect("gui state lock");
    gui.github_login.cancel();
    status(&gui, false)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn only_the_post_that_installs_a_github_login_owns_it() {
        let tmp = tempfile::tempdir().unwrap();
        let gui = Arc::new(Mutex::new(GuiState::open_at(tmp.path()).unwrap()));
        let begin = || begin_login(&gui, 0, tmp.path().join("gh"), true).0;
        let check_conflict = |reply: ApiResponse| {
            assert!(!reply.ok);
            assert_eq!(reply.error.as_deref(), Some("github_login_conflict"));
            assert!(reply.data.is_none());
        };
        let current = || status(&gui.lock().unwrap(), false).0.data.unwrap();
        // Both clients finished discovery from the same generation.
        let winner = begin().data.unwrap();
        check_conflict(begin());
        let other = current();
        assert_eq!(winner["started"], true);
        assert_eq!(other["started"], false);
        assert_eq!(other["generation"], winner["generation"]);
        assert_eq!(other["pending"], true);
        gui.lock().unwrap().github_login.cancel();
        check_conflict(begin());
        let late = current();
        assert_eq!(late["started"], false);
        assert_eq!(late["pending"], false);
        assert_eq!(late["connected"], false);
    }

    #[tokio::test]
    async fn github_link_checks_active_identity_and_does_not_persist_a_token() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("gh");
        std::fs::write(&exe, "#!/bin/sh\n[ \"$*\" = 'api --hostname github.com user --jq .login' ] || exit 1\necho fixture-user\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut account = verify(exe.clone(), None).await.unwrap();
        assert_eq!(account.login, "fixture-user");
        assert_eq!(
            json!(account),
            json!({"login":"fixture-user","executable":exe})
        );
        account.login = "different".into();
        assert!(verify(exe.clone(), Some(&account)).await.is_err());
        std::fs::write(&exe, "#!/bin/sh\necho private-diagnostic >&2\nexit 1\n").unwrap();
        let error = verify(exe, None).await.err().unwrap();
        assert!(!error.contains("private-diagnostic"));
    }
}

pub(crate) async fn disconnect(ReadyState(state): ReadyState) -> Json<ApiResponse> {
    let mut gui = state.gui.lock().expect("gui state lock");
    gui.github_login.cancel();
    match crate::atomic_write_json(&path(&gui), &Value::Null) {
        Ok(()) => status(&gui, false),
        Err(e) => ApiResponse::error("github_account_disconnect_failed", &e),
    }
}
