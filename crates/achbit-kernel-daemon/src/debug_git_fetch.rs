//! Internal macOS Debug experiment; never a provider/catalog contribution.
//! Transfer, quarantine and publication are different capability domains.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod process;
mod repository;
mod transport;
mod verify;
use process::{Role, Runner};
pub(crate) use repository::Plan;
use repository::Snapshot;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use transport::Endpoint;
pub(crate) type Res<T> = Result<T, &'static str>;
const MAX_PACK: usize = 8 * 1024 * 1024;
const WORKER: &str = "--debug-git-fetch-worker";
const WORKER_ERROR: i32 = 41;
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn oid(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && s.bytes().any(|b| b != b'0')
}
fn simple(s: &str) -> bool {
    (1..=63).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    remote: String,
    branch: String,
}
pub(crate) fn validate_request(params: &Value) -> Result<(), String> {
    if !params.as_object().is_some_and(|p| {
        p.keys()
            .all(|k| matches!(k.as_str(), "input" | "workspace" | "controlId" | "waitMs"))
    }) {
        return Err("git_fetch_input_invalid: unexpected parameter".into());
    }
    let r: Request = serde_json::from_value(params["input"].clone())
        .map_err(|_| "git_fetch_input_invalid: expected remote and branch only")?;
    if r.remote != "origin" || !simple(&r.branch) {
        return Err(
            "git_fetch_input_invalid: expected origin and one lowercase branch component".into(),
        );
    }
    Ok(())
}
pub(crate) fn prepare(root: &Path, branch: &str) -> Res<Plan> {
    Plan::open(root, branch, &Endpoint::registered()?.url())
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Verified {
    tip: String,
    pack: String,
    pack_digest: String,
    idx_digest: String,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", deny_unknown_fields)]
enum Job {
    Transfer {
        endpoint: Endpoint,
        branch: String,
    },
    Install {
        snapshot: Snapshot,
        stage: PathBuf,
        pack: Verified,
        ext: String,
    },
    Publish {
        snapshot: Snapshot,
        verified: Verified,
    },
}
fn worker_error(s: &str) -> Option<&'static str> {
    const CODES: &[&str] = &[
        "git_fetch_transport_rejected",
        "git_fetch_https_failed",
        "git_fetch_transfer_limit",
        "git_fetch_source_branch_missing",
        "git_fetch_target_changed",
        "git_fetch_layout_unsupported",
        "git_fetch_ref_locked",
        "git_fetch_ref_write_failed",
        "git_fetch_ref_lock_cleanup_failed",
        "git_fetch_verified_file_changed",
        "git_fetch_object_collision",
        "git_fetch_cross_device_unsupported",
        "git_fetch_import_failed",
        "git_fetch_import_changed",
        "git_fetch_verify_failed",
    ];
    CODES.iter().copied().find(|code| *code == s)
}
#[cfg(target_os = "macos")]
fn confined() -> bool {
    unsafe extern "C" {
        static SANDBOX_CHECK_NO_REPORT: i32;
        fn sandbox_check(pid: i32, op: *const libc::c_char, filter: u32, ...) -> i32;
    }
    unsafe {
        sandbox_check(
            std::process::id() as i32,
            c"mach-lookup".as_ptr(),
            2 | SANDBOX_CHECK_NO_REPORT as u32,
            c"com.achbit.debug.git-fetch.scope".as_ptr(),
        ) == 1
    }
}
pub(crate) fn worker_entry() -> bool {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(WORKER)) {
        return false;
    }
    #[cfg(target_os = "macos")]
    if !confined() {
        std::process::exit(WORKER_ERROR)
    }
    let run = || -> Res<()> {
        let mut b = Vec::new();
        std::io::stdin()
            .take(32769)
            .read_to_end(&mut b)
            .map_err(|_| "git_fetch_input_invalid")?;
        if b.len() > 32768 {
            return Err("git_fetch_input_invalid");
        }
        match serde_json::from_slice::<Job>(&b).map_err(|_| "git_fetch_input_invalid")? {
            Job::Transfer { endpoint, branch } => transport::transfer(endpoint, &branch),
            Job::Install {
                snapshot,
                stage,
                pack,
                ext,
            } => {
                println!("{}", repository::install(&snapshot, &stage, &pack, &ext)?);
                Ok(())
            }
            Job::Publish { snapshot, verified } => {
                println!("{}", repository::publish(&snapshot, &verified)?);
                Ok(())
            }
        }
    };
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(WORKER_ERROR)
    }
    true
}

pub(crate) struct Execution {
    pub output: Value,
    pub error: Option<&'static str>,
}
pub(crate) fn execute(
    plan: &Plan,
    check: &dyn Fn() -> Res<()>,
    observe: &dyn Fn(&Value) -> Res<()>,
) -> Execution {
    let s = &plan.snapshot;
    let mut out = json!({"target":s.target,"oldOid":s.old_oid,"transfer":"notStarted","verification":"notStarted","pack":"notInstalled","packIndex":"notInstalled","refUpdate":"notPublished","cleanup":"notCreated"});
    let parent = match std::env::temp_dir().canonicalize() {
        Ok(path) if !path.starts_with(&s.root) => path,
        _ => {
            return Execution {
                output: out,
                error: Some("git_fetch_stage_scope_invalid"),
            }
        }
    };
    let temp = match tempfile::Builder::new()
        .prefix("achbit-fetch-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in(parent)
    {
        Ok(v) => v,
        Err(_) => {
            return Execution {
                output: out,
                error: Some("git_fetch_stage_failed"),
            }
        }
    };
    out["cleanup"] = json!("pending");
    let work = || -> Res<()> {
        let stage = temp
            .path()
            .canonicalize()
            .map_err(|_| "git_fetch_stage_failed")?;
        if stage.starts_with(&s.root) || s.root.starts_with(&stage) {
            return Err("git_fetch_stage_scope_invalid");
        }
        let quarantine = stage.join("quarantine");
        std::fs::create_dir(&quarantine).map_err(|_| "git_fetch_stage_failed")?;
        let runner = Runner {
            stage: &stage,
            quarantine: &quarantine,
            check,
            deadline: Instant::now() + Duration::from_secs(45),
        };
        let exe = std::env::current_exe()
            .and_then(|p| p.canonicalize())
            .map_err(|_| "git_fetch_worker_unavailable")?;
        let e = Endpoint::registered()?;
        if e.url() != s.url {
            return Err("git_fetch_target_changed");
        }
        plan.check()?;
        check()?;
        let port = e.port;
        let input = runner.control_file(&Job::Transfer {
            endpoint: e,
            branch: s.branch.clone(),
        })?;
        out["transfer"] = json!("started");
        observe(&out)?;
        runner.run(Role::Transport(port), &exe, &[WORKER], Some(input), "wire")?;
        out["transfer"] = json!("received");
        out["verification"] = json!("started");
        observe(&out)?;
        let verified = runner.verify()?;
        out["newOid"] = json!(verified.tip);
        if let Some(old) = s.old_oid.as_deref() {
            runner.ancestry(old, &verified.tip)?;
        }
        out["verification"] = json!("verified");
        observe(&out)?;
        plan.check()?;
        {
            for (ext, field) in [("pack", "pack"), ("idx", "packIndex")] {
                let path = s
                    .root
                    .join(".git/objects/pack")
                    .join(format!("pack-{}.{ext}", verified.pack));
                let input = runner.control_file(&Job::Install {
                    snapshot: s.clone(),
                    stage: quarantine.clone(),
                    pack: verified.clone(),
                    ext: ext.into(),
                })?;
                check()?;
                out[field] = json!("unknown");
                observe(&out)?;
                let source = quarantine
                    .join("objects/pack")
                    .join(path.file_name().expect("derived pack basename"));
                let result = runner.run(
                    Role::Write(plan, &[path], Some(&source)),
                    &exe,
                    &[WORKER],
                    Some(input),
                    "writer-out",
                );
                if let Err(code) = result {
                    if worker_error(code).is_some()
                        || matches!(
                            code,
                            "git_fetch_cancelled"
                                | "git_fetch_policy_denied"
                                | "git_fetch_policy_unavailable"
                                | "git_fetch_stage_failed"
                        )
                    {
                        out[field] = json!("notInstalled")
                    }
                    return Err(code);
                }
                let receipt = runner.text("writer-out", 32)?;
                let state = receipt.trim_end();
                if !matches!(state, "installed" | "alreadyPresent") {
                    return Err("git_fetch_writer_receipt_invalid");
                }
                out[field] = json!(state);
                observe(&out)?;
            }
        }
        plan.check()?;
        check()?;
        let path = s.root.join(".git").join(&s.target);
        let input = runner.control_file(&Job::Publish {
            snapshot: s.clone(),
            verified: verified.clone(),
        })?;
        out["refUpdate"] = json!("unknown");
        observe(&out)?;
        let result = runner.run(
            Role::Write(plan, &[path.with_extension("lock"), path], None),
            &exe,
            &[WORKER],
            Some(input),
            "writer-out",
        );
        if let Err(code) = result {
            if worker_error(code).is_some()
                || matches!(
                    code,
                    "git_fetch_cancelled"
                        | "git_fetch_policy_denied"
                        | "git_fetch_policy_unavailable"
                        | "git_fetch_stage_failed"
                )
            {
                out["refUpdate"] = json!("notPublished")
            }
            return Err(code);
        }
        let receipt = runner.text("writer-out", 32)?;
        let state = receipt.trim_end();
        if !matches!(state, "unchanged" | "created" | "fastForwarded") {
            return Err("git_fetch_writer_receipt_invalid");
        }
        out["refUpdate"] = json!(state);
        Ok(())
    }();
    if ["pack", "packIndex", "refUpdate"]
        .iter()
        .any(|field| out[*field] == "unknown")
    {
        out["refObservation"] = match plan.observe_ref() {
            Ok(oid) => json!({"observed":true,"oid":oid}),
            Err(_) => json!({"observed":false}),
        };
    }
    let cleanup = temp.close();
    out["cleanup"] = json!(if cleanup.is_ok() { "removed" } else { "failed" });
    let error = work
        .err()
        .or_else(|| cleanup.err().map(|_| "git_fetch_stage_cleanup_failed"));
    Execution { output: out, error }
}
