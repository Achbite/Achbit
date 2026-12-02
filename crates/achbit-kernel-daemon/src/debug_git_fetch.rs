//! Internal macOS and Windows Debug experiment; never a provider/catalog contribution.
//! Transfer, quarantine and publication are different capability domains.
#![cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
#[cfg_attr(windows, path = "debug_git_fetch/process_windows.rs")]
mod process;
mod repository;
#[cfg(windows)]
mod stage_windows;
mod transport;
mod verify;
use process::Runner;
pub(crate) use repository::Plan;
#[cfg(unix)]
use repository::Snapshot;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use transport::Endpoint;
pub(crate) type Res<T> = Result<T, &'static str>;
const MAX_PACK: usize = 8 * 1024 * 1024;
#[cfg(unix)]
const WORKER: &str = "--debug-git-fetch-worker";
#[cfg(unix)]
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
#[cfg(unix)]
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
#[cfg(unix)]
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

// A writer can finish the object/ref decision and then fail to remove its own temporary file.
struct WriterReceipt {
    operation: Res<&'static str>,
    cleanup_failure: Option<(&'static str, String)>,
}

impl WriterReceipt {
    fn record(
        output: &mut Value,
        field: &str,
        failure_state: &str,
        successful_states: &[&str],
        result: Res<Self>,
    ) -> Res<()> {
        let receipt = match result {
            Ok(receipt) => receipt,
            Err(code) => {
                // A lost Unix worker receipt leaves the persisted effect unknown.
                if worker_error(code).is_some()
                    || matches!(
                        code,
                        "git_fetch_cancelled"
                            | "git_fetch_policy_denied"
                            | "git_fetch_policy_unavailable"
                            | "git_fetch_stage_failed"
                    )
                {
                    output[field] = json!(failure_state);
                }
                return Err(code);
            }
        };
        let cleanup_error = receipt.cleanup_failure.map(|(code, name)| {
            output["writerCleanup"] = json!({
                "step": field, "status": "failed", "errorCode": code, "name": name
            });
            code
        });
        match receipt.operation {
            Ok(state) if successful_states.contains(&state) => output[field] = json!(state),
            Ok(_) => return Err("git_fetch_writer_receipt_invalid"),
            Err(code) => {
                output[field] = json!(failure_state);
                return Err(code);
            }
        }
        cleanup_error.map_or(Ok(()), Err)
    }

    #[cfg(unix)]
    fn completed(state: &'static str) -> Self {
        Self {
            operation: Ok(state),
            cleanup_failure: None,
        }
    }
}

#[cfg(windows)]
impl Runner<'_> {
    fn transfer(&self, endpoint: Endpoint, branch: &str) -> Res<()> {
        // The trusted Debug broker owns the fixed TLS client. Only the private
        // quarantine verifier parses Git objects, without a network grant.
        (self.check)()?;
        let wire = std::fs::File::create_new(self.stage.join("wire"))
            .map_err(|_| "git_fetch_stage_failed")?;
        let rt =
            tokio::runtime::Handle::try_current().map_err(|_| "git_fetch_worker_unavailable")?;
        rt.block_on(async {
            let download = transport::download(endpoint, branch, wire);
            tokio::pin!(download);
            let mut policy_tick = tokio::time::interval(Duration::from_millis(100));
            loop {
                tokio::select! {
                    biased;
                    _ = policy_tick.tick() => {
                        (self.check)()?;
                        if Instant::now() >= self.deadline {
                            return Err("git_fetch_timeout");
                        }
                    }
                    result = &mut download => return result,
                }
            }
        })
    }

    fn install(&self, plan: &Plan, verified: &Verified, ext: &str) -> Res<WriterReceipt> {
        (self.check)()?;
        plan.install(self.quarantine, verified, ext)
    }

    fn publish(&self, plan: &Plan, verified: &Verified) -> Res<WriterReceipt> {
        (self.check)()?;
        plan.publish(verified)
    }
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
    #[cfg(windows)]
    if let Err(error) = stage_windows::validate_parent(&parent) {
        return Execution {
            output: out,
            error: Some(error),
        };
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix("achbit-fetch-");
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let temp = match builder.tempdir_in(parent) {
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
        #[cfg(windows)]
        let stage = stage_windows::create(&stage)?;
        let quarantine = stage.join("quarantine");
        std::fs::create_dir(&quarantine).map_err(|_| "git_fetch_stage_failed")?;
        let runner = Runner {
            stage: &stage,
            quarantine: &quarantine,
            check,
            deadline: Instant::now() + Duration::from_secs(45),
        };
        let e = Endpoint::registered()?;
        if e.url() != s.url {
            return Err("git_fetch_target_changed");
        }
        plan.check()?;
        check()?;
        out["transfer"] = json!("started");
        observe(&out)?;
        runner.transfer(e, &s.branch)?;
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
                check()?;
                out[field] = json!("unknown");
                observe(&out)?;
                WriterReceipt::record(
                    &mut out,
                    field,
                    "notInstalled",
                    &["installed", "alreadyPresent"],
                    runner.install(plan, &verified, ext),
                )?;
                observe(&out)?;
            }
        }
        plan.check()?;
        check()?;
        out["refUpdate"] = json!("unknown");
        observe(&out)?;
        WriterReceipt::record(
            &mut out,
            "refUpdate",
            "notPublished",
            &["unchanged", "created", "fastForwarded"],
            runner.publish(plan, &verified),
        )?;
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

#[cfg(test)]
mod writer_tests {
    use super::*;

    #[test]
    fn cleanup_failure_preserves_decided_object_and_ref_outcomes() {
        for (field, initial, states, operation, cleanup, name) in [
            (
                "pack",
                "notInstalled",
                &["installed", "alreadyPresent"][..],
                Err("git_fetch_object_collision"),
                "git_fetch_import_cleanup_failed",
                "tmp_achbit_abc",
            ),
            (
                "packIndex",
                "notInstalled",
                &["installed", "alreadyPresent"][..],
                Ok("alreadyPresent"),
                "git_fetch_import_cleanup_failed",
                "tmp_achbit_def",
            ),
            (
                "refUpdate",
                "notPublished",
                &["unchanged", "created", "fastForwarded"][..],
                Err("git_fetch_ref_write_failed"),
                "git_fetch_ref_lock_cleanup_failed",
                "a.lock",
            ),
            (
                "refUpdate",
                "notPublished",
                &["unchanged", "created", "fastForwarded"][..],
                Ok("unchanged"),
                "git_fetch_ref_lock_cleanup_failed",
                "a.lock",
            ),
        ] {
            let mut output = json!({"cleanup":"removed"});
            output[field] = json!("unknown");
            let receipt = WriterReceipt {
                operation,
                cleanup_failure: Some((cleanup, name.into())),
            };
            assert_eq!(
                WriterReceipt::record(&mut output, field, initial, states, Ok(receipt)),
                Err(operation.err().unwrap_or(cleanup))
            );
            assert_eq!(output[field], operation.unwrap_or(initial));
            assert_eq!(
                output["writerCleanup"],
                json!({
                    "step":field, "status":"failed", "errorCode":cleanup, "name":name
                })
            );
            assert_eq!(output["cleanup"], "removed");
        }
    }
}
