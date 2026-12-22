//! Native Windows implementation of the shared workspace permission scope.
//! Shells run as a Low Privilege AppContainer of this Achbit data root. Each
//! token carries one capability per admitted path, so persistent, capability-
//! scoped ACEs grant nothing to a Shell that was not admitted to that path.
//! No dedicated account, elevation, password or firewall change is required.
use super::{
    diagnostics::{Phase, Trace},
    unavailable, windows_policy, SandboxStatus,
};
use crate::executors::WorkspaceWriteTarget;
use crate::file_access::FileAccessScope;
use achbit_kernel_abi::{KernelError, KernelResult};
use std::path::Path;

mod acl;
#[cfg(feature = "debug-git-verifier")]
pub mod codex_probe;
#[cfg(feature = "debug-git-verifier")]
pub mod debug_git;
mod member_bridge;
#[cfg(feature = "debug-git-verifier")]
pub mod member_release;
pub mod member_stdio;
mod os;
#[cfg(feature = "windows-mxc")]
pub(super) use os::quote;
pub mod private_temp;
mod profile;
mod runner;
#[cfg(feature = "windows-mxc")]
pub use runner::mxc_terminal::run_mxc_terminal_worker;
#[cfg(feature = "windows-mxc")]
pub(crate) use runner::mxc_terminal::MxcTerminal;
mod state;
mod token;

pub use acl::capture_tag_grant;
#[cfg(feature = "windows-mxc")]
pub(crate) use acl::TagTransaction;
pub(crate) use runner::Child;
pub use state::{configure, configure_with_cancellation};

pub(crate) const LAUNCH_CANCELLED: &str = "Windows workspace launch cancelled before resume";

/// The dedicated Windows owner has not yet created scratch, streams or a child.
pub fn owner_setup_error(backend: &str, network: bool, error: KernelError) -> KernelError {
    let mut trace = Trace::selected(backend, network);
    trace.at(Phase::Resolve, "ownerSetup");
    trace.error(match error {
        KernelError::Other(reason) => launch_error(reason, KernelError::Other),
        other => other,
    })
}

pub(crate) fn check_launch(cancel: &crate::executors::KernelCancellationToken) -> KernelResult<()> {
    acl::AclLock::check(Some(cancel)).map_err(|e| launch_error(e, KernelError::Other))
}

pub(crate) fn launch_error(
    reason: String,
    other: impl FnOnce(String) -> KernelError,
) -> KernelError {
    if reason == LAUNCH_CANCELLED {
        KernelError::Structured {
            code: "tool_execution_cancelled",
            stage: "execution",
            message: reason,
            details: serde_json::Value::Null,
        }
    } else {
        other(reason)
    }
}

pub(crate) struct Sandbox {
    profile: profile::Profile,
    capabilities: profile::Capabilities,
    grants: Vec<windows_policy::Grant>,
    /// Grant index and its path capability index.
    entries: Vec<(usize, usize)>,
    tag_binding: Option<crate::file_access::GitTagGrant>,
    tag_lease: Option<acl::TagLease>,
    warnings: Vec<String>,
}

fn grant_kind(access: windows_policy::Access) -> &'static str {
    match access {
        windows_policy::Access::Read => "Read",
        windows_policy::Access::Write => "Write",
        windows_policy::Access::GitDirectory => "GitDirectory",
        windows_policy::Access::Traverse => "Traverse",
    }
}

impl Sandbox {
    pub(crate) fn prepare(
        root: &Path,
        mode: &str,
        targets: Option<&[WorkspaceWriteTarget]>,
        temporary: &Path,
        executable: &Path,
        files: &FileAccessScope,
        tool: &str,
        trace: &mut Trace<'_>,
    ) -> KernelResult<Self> {
        trace.at(Phase::Policy, "writeScope");
        let grants = windows_policy::grants(root, mode, targets, temporary, executable, files)?;
        let unavailable = |error| launch_error(error, |reason| unavailable(tool, reason));
        trace.at(Phase::Launch, "ledger");
        let state = state::state().map_err(unavailable)?;
        let profile_name = state.profile_name(files.network_access);
        state.record_profile(&profile_name).map_err(unavailable)?;
        trace.at(Phase::Launch, "profile");
        let profile =
            profile::Profile::open_traced(&profile_name, trace, state.cancellation.as_ref())
                .map_err(unavailable)?;
        trace.at(Phase::Policy, "capabilities");
        let mut names: Vec<String> = windows_policy::capabilities(files.network_access)
            .into_iter()
            .map(String::from)
            .collect();
        let mut entries = Vec::with_capacity(grants.len());
        for (index, grant) in grants.iter().enumerate() {
            let name = match grant.access {
                // Traversal of ancestors reveals no contents and is shared by all.
                windows_policy::Access::Traverse => state.capability_name("Traverse", None),
                windows_policy::Access::GitDirectory => acl::call_name().map_err(unavailable)?,
                access => state.capability_name(grant_kind(access), Some(&grant.path)),
            };
            let capability = names
                .iter()
                .position(|existing| *existing == name)
                .unwrap_or_else(|| {
                    names.push(name);
                    names.len() - 1
                });
            entries.push((index, capability));
        }
        Ok(Self {
            capabilities: profile::Capabilities::derive(&names).map_err(unavailable)?,
            profile,
            grants,
            entries,
            tag_binding: files.git_tag_grant.clone(),
            tag_lease: None,
            warnings: Vec::new(),
        })
    }

    pub(crate) fn spawn(
        &mut self,
        command: &std::process::Command,
        terminal: bool,
        trace: &mut Trace<'_>,
    ) -> Result<Child, String> {
        self.spawn_and_record(command, terminal, trace, || Ok(()))
    }

    /// Record actual sandbox policy after token/Job/ACL verification while the
    /// child is still suspended. No vendor instruction or task input can race it.
    pub(crate) fn spawn_and_record(
        &mut self,
        command: &std::process::Command,
        terminal: bool,
        trace: &mut Trace<'_>,
        record_ready: impl FnOnce() -> Result<(), String>,
    ) -> Result<Child, String> {
        trace.at(Phase::Launch, "ledger");
        let state = state::state()?;
        let (tag, grants): (Vec<_>, Vec<_>) = self
            .entries
            .iter()
            .map(|(grant, capability)| (&self.grants[*grant], self.capabilities.sid(*capability)))
            .partition(|(grant, _)| grant.access == windows_policy::Access::GitDirectory);
        let binding = self.tag_binding.as_ref();
        let lease = &mut self.tag_lease;
        let warnings = &mut self.warnings;
        runner::spawn(
            command,
            terminal,
            &self.profile,
            &self.capabilities,
            trace,
            |token, _job| {
                *warnings = acl::ensure(&grants, token, state)?;
                state.check_launch()?;
                match (binding, tag.as_slice()) {
                    (None, []) => {}
                    (Some(b), [(g, sid)]) if g.path == b.metadata.join("refs/tags") => {
                        acl::TagLease::install(lease, b, *sid, token, state)?;
                    }
                    _ => return Err("Tag binding and admitted directory differ".into()),
                }
                record_ready()?;
                state.check_launch()
            },
        )
    }

    /// Skipped optional grants, for the invocation's output.
    pub(crate) fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The process job is finished before the one-call ACE is removed. Ordinary
    /// path capabilities keep their existing persistent lifecycle.
    pub(crate) fn cleanup(&mut self) -> Result<(), String> {
        if let Some(lease) = self.tag_lease.take() {
            lease.release(state::state()?)?;
        }
        Ok(())
    }
}

pub fn probe() -> SandboxStatus {
    SandboxStatus::observed("windows-lpac", request_setup())
}

/// Retain the operator check endpoint. The backend needs no administrator setup.
/// Probe the actual LPAC launch path instead of treating an API import as support.
pub fn request_setup() -> Result<(), String> {
    let state = state::state()?;
    let name = state.profile_name(false);
    state.record_profile(&name)?;
    let profile = profile::Profile::open(&name)?;
    let capabilities = profile::Capabilities::derive(
        &windows_policy::capabilities(false)
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>(),
    )?;
    runner::probe(&profile, &capabilities)
}

/// Debug-only verification of the Windows subprocess pipe lifecycle.
#[cfg(feature = "debug-git-verifier")]
pub fn request_stdio_probe() -> Result<(), String> {
    let state = state::state()?;
    let name = state.profile_name(false);
    state.record_profile(&name)?;
    let profile = profile::Profile::open(&name)?;
    let capabilities = profile::Capabilities::derive(
        &windows_policy::capabilities(false)
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>(),
    )?;
    runner::probe_stdio(&profile, &capabilities)
}

/// Remove every recorded grant and this data root's profiles. Shells started
/// afterwards grant their access again; run it with Achbit closed (uninstall).
pub fn reset() -> Result<(), String> {
    // Keep the snapshot, ACL revocation and retained ledger in one transaction
    // with concurrent grants; otherwise an append can be forgotten.
    let _lock = acl::AclLock::acquire()?;
    let state = state::state()?;
    let mut entries = state.entries()?;
    let mut names = state.profiles()?;
    let failures = acl::revoke_all(&mut entries);
    let failed: Vec<_> = failures.iter().map(|(entry, _)| entry.clone()).collect();
    state.retain(&failed)?;
    let mut errors: Vec<String> = failures.into_iter().map(|(_, error)| error).collect();
    for network in [false, true] {
        let name = state.profile_name(network);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let mut kept = Vec::new();
    for name in names {
        if let Err(error) = profile::Profile::delete(&name) {
            errors.push(error);
            kept.push(name);
        }
    }
    state.forget_profiles(&kept)?;
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Windows sandbox reset incomplete: {}",
            errors.join("; ")
        ))
    }
}

fn finish<T>(result: Result<T, String>, cleanup: Result<(), String>) -> Result<T, String> {
    match (result, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(cleanup)) => Err(format!("{error}; cleanup failed: {cleanup}")),
    }
}
