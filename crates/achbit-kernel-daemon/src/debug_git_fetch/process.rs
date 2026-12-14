//! Every external process, including the final writer, runs in its own Seatbelt.
//! There is no Host executor fallback. The fixed Git binary is the Apple CLT binary,
//! not xcrun, a login PATH entry, a repository helper, or a caller-supplied command.
use super::*;
use achbit_kernel_runtime::workspace_sandbox::MACOS_SANDBOX_EXEC;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Instant;

pub(super) const GIT: &str = "/Library/Developer/CommandLineTools/usr/bin/git";
fn quote(s: &Path) -> Res<String> {
    let s = s.to_str().ok_or("git_fetch_path_unsupported")?;
    if s.chars().any(char::is_control) {
        return Err("git_fetch_path_unsupported");
    }
    Ok(format!(
        "\"{}\"",
        s.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}
pub(super) enum Role<'a> {
    Transport(u16),
    Verify,
    Write(&'a Plan, &'a [PathBuf], Option<&'a Path>),
}
fn profile(exe: &Path, cwd: &Path, stage: &Path, role: &Role) -> Res<String> {
    let mut p=String::from("(version 1) (deny default) (allow sysctl-read)\n(allow file-read-data (literal \"/\") (literal \"/dev/urandom\") (literal \"/dev/random\"))\n(allow file-read* file-write* (literal \"/dev/null\"))\n(allow file-read* file-map-executable (subpath \"/usr/lib\") (subpath \"/System/Library\") (subpath \"/Library/Developer/CommandLineTools/usr/lib\"))\n");
    let bin = quote(exe)?;
    p += &format!("(allow process-exec file-read* file-map-executable (literal {bin}))\n");
    for path in [cwd, exe, stage] {
        for ancestor in path.ancestors() {
            p += &format!(
                "(allow file-read-metadata (literal {}))\n",
                quote(ancestor)?
            );
        }
    }
    match role {
        Role::Transport(port) => {
            p += &format!("(allow network-outbound (remote tcp \"localhost:{port}\"))\n")
        }
        Role::Verify => {
            p += &format!(
                "(allow file-read* file-write* (subpath {}))\n",
                quote(stage)?
            )
        }
        Role::Write(plan, paths, source) => {
            let root = &plan.snapshot.root;
            for ancestor in root.ancestors() {
                p += &format!(
                    "(allow file-read-metadata (literal {}))\n",
                    quote(ancestor)?
                );
            }
            p += &format!(
                "(allow file-read* (literal {}) (subpath {}) (subpath {}))\n",
                quote(root)?,
                quote(&root.join(".git"))?,
                quote(stage)?
            );
            for path in *paths {
                p += &format!("(allow file-write* (literal {}))\n", quote(path)?);
            }
            if let Some(source) = source {
                p += &format!("(allow file-write-unlink (literal {}))\n", quote(source)?);
            }
        }
    }
    Ok(p)
}

pub(super) struct Runner<'a> {
    /// Parent-owned communication files. Never granted to the untrusted parser.
    pub stage: &'a Path,
    pub quarantine: &'a Path,
    pub check: &'a dyn Fn() -> Res<()>,
    pub deadline: Instant,
}
impl Runner<'_> {
    pub(super) fn transfer(&self, endpoint: Endpoint, branch: &str) -> Res<()> {
        let port = endpoint.port;
        let input = self.control_file(&Job::Transfer {
            endpoint,
            branch: branch.into(),
        })?;
        self.worker(Role::Transport(port), input, "wire")
    }

    pub(super) fn install(
        &self,
        plan: &Plan,
        verified: &Verified,
        ext: &str,
    ) -> Res<WriterReceipt> {
        let name = format!("pack-{}.{ext}", verified.pack);
        let target = plan.snapshot.root.join(".git/objects/pack").join(&name);
        let source = self.quarantine.join("objects/pack").join(name);
        let input = self.control_file(&Job::Install {
            snapshot: plan.snapshot.clone(),
            stage: self.quarantine.into(),
            pack: verified.clone(),
            ext: ext.into(),
        })?;
        self.worker(
            Role::Write(plan, &[target], Some(&source)),
            input,
            "writer-out",
        )?;
        match self.text("writer-out", 32)?.trim_end() {
            "installed" => Ok(WriterReceipt::completed("installed")),
            "alreadyPresent" => Ok(WriterReceipt::completed("alreadyPresent")),
            _ => Err("git_fetch_writer_receipt_invalid"),
        }
    }

    pub(super) fn publish(&self, plan: &Plan, verified: &Verified) -> Res<WriterReceipt> {
        let target = plan.snapshot.root.join(".git").join(&plan.snapshot.target);
        let input = self.control_file(&Job::Publish {
            snapshot: plan.snapshot.clone(),
            verified: verified.clone(),
        })?;
        self.worker(
            Role::Write(plan, &[target.with_extension("lock"), target], None),
            input,
            "writer-out",
        )?;
        match self.text("writer-out", 32)?.trim_end() {
            "created" => Ok(WriterReceipt::completed("created")),
            "fastForwarded" => Ok(WriterReceipt::completed("fastForwarded")),
            "unchanged" => Ok(WriterReceipt::completed("unchanged")),
            _ => Err("git_fetch_writer_receipt_invalid"),
        }
    }

    fn worker(&self, role: Role<'_>, input: File, output: &str) -> Res<()> {
        let exe = std::env::current_exe()
            .and_then(|p| p.canonicalize())
            .map_err(|_| "git_fetch_worker_unavailable")?;
        self.run(role, &exe, &[WORKER], Some(input), output)
    }
    pub fn run(
        &self,
        role: Role,
        exe: &Path,
        args: &[&str],
        input: Option<File>,
        output: &str,
    ) -> Res<()> {
        (self.check)()?;
        if Instant::now() >= self.deadline {
            return Err("git_fetch_timeout");
        }
        let mutating = matches!(role, Role::Write(..));
        let cwd = if matches!(role, Role::Verify) {
            self.quarantine
        } else {
            Path::new("/")
        };
        let policy = profile(exe, cwd, self.quarantine, &role)?;
        let stdout = File::create(self.stage.join(output)).map_err(|_| "git_fetch_stage_failed")?;
        let stderr =
            File::create(self.stage.join("diagnostic")).map_err(|_| "git_fetch_stage_failed")?;
        let mut cmd = Command::new(MACOS_SANDBOX_EXEC);
        cmd.args(["-p", &policy])
            .arg(exe)
            .args(args)
            .env_clear()
            .env("LC_ALL", "C")
            .env("HOME", "/var/empty")
            .current_dir(cwd)
            .stdin(input.map(Stdio::from).unwrap_or_else(Stdio::null))
            .stdout(stdout)
            .stderr(stderr)
            .process_group(0);
        if matches!(role, Role::Verify) {
            cmd.env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_NO_REPLACE_OBJECTS", "1")
                .env("GIT_ALLOW_PROTOCOL", "")
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("GIT_ALLOC_LIMIT", "64m")
                .env("PATH", "/nonexistent");
        }
        // Bound native Git's work as well as bytes received from the HTTP peer.
        unsafe {
            cmd.pre_exec(|| {
                for (r, n) in [
                    (libc::RLIMIT_FSIZE, 10 * 1024 * 1024),
                    (libc::RLIMIT_CPU, 15),
                    (libc::RLIMIT_CORE, 0),
                ] {
                    let limit = libc::rlimit {
                        rlim_cur: n,
                        rlim_max: n,
                    };
                    if libc::setrlimit(r, &limit) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().map_err(|_| "git_fetch_worker_unavailable")?;
        let local_deadline = Instant::now() + Duration::from_secs(if mutating { 5 } else { 20 });
        let result = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Err(_) => break Err("git_fetch_worker_unavailable"),
                Ok(None) => (),
            }
            if !mutating {
                if let Err(e) = (self.check)() {
                    break Err(e);
                }
            }
            if Instant::now() >= self.deadline || Instant::now() >= local_deadline {
                break Err("git_fetch_timeout");
            }
            std::thread::sleep(Duration::from_millis(15));
        };
        let status = match result {
            Ok(s) => s,
            Err(e) => {
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                child.wait().map_err(|_| "git_fetch_worker_reap_failed")?;
                return Err(e);
            }
        };
        if status.success() {
            return Ok(());
        }
        if !matches!(role, Role::Verify) && status.code() == Some(WORKER_ERROR) {
            let mut s = String::new();
            if File::open(self.stage.join("diagnostic"))
                .and_then(|f| f.take(256).read_to_string(&mut s))
                .is_ok()
            {
                if let Some(code) = worker_error(s.trim()) {
                    return Err(code);
                }
            }
        }
        if matches!(role, Role::Verify) {
            Err("git_fetch_verify_failed")
        } else {
            Err("git_fetch_worker_unavailable")
        }
    }
    pub fn control_file(&self, obj: &impl Serialize) -> Res<File> {
        let path = self.stage.join("control-in");
        fs::write(
            &path,
            serde_json::to_vec(obj).map_err(|_| "git_fetch_stage_failed")?,
        )
        .and_then(|_| File::open(path))
        .map_err(|_| "git_fetch_stage_failed")
    }
    pub fn text(&self, name: &str, limit: usize) -> Res<String> {
        let mut s = String::new();
        File::open(self.stage.join(name))
            .and_then(|f| f.take(limit as u64 + 1).read_to_string(&mut s))
            .map_err(|_| "git_fetch_verify_failed")?;
        if s.len() > limit {
            return Err("git_fetch_verify_failed");
        }
        Ok(s)
    }
    pub fn git(&self, args: &[&str], input: Option<File>) -> Res<()> {
        self.git_to(args, input, "git-out")
    }
    pub fn git_to(&self, args: &[&str], input: Option<File>, output: &str) -> Res<()> {
        self.run(Role::Verify, Path::new(GIT), args, input, output)
    }
}
