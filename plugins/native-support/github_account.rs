//! A connection pins a GitHub CLI account independently of gh's active account.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub login: String,
    pub executable: PathBuf,
}

pub fn binding_path(config_dir: &Path) -> PathBuf {
    config_dir.join("plugins").join("github-account.json")
}

pub fn valid_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 100
        && login
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

pub fn command(executable: &Path) -> Command {
    let mut cmd = Command::new(executable);
    for key in [
        "ACHBIT_GITHUB_TOKEN",
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "GH_ENTERPRISE_TOKEN",
        "GITHUB_ENTERPRISE_TOKEN",
        "GH_DEBUG",
        "GH_FORCE_TTY",
        "GH_COLOR_LABELS",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(key);
    }
    cmd.env("LC_ALL", "C")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null());
    cmd
}
