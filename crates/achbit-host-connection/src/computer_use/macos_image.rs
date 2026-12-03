//! An App swap can preserve contents and mtime but unlink the running executable.
//! ScreenCaptureKit also needs its original launch path to stop existing streams.
mod signed_bundle;
#[cfg(test)]
mod tests;

use super::{ComputerUseHost, Connection};
use fs2::FileExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    ffi::OsStr,
    fs::{self, File},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Copy, Clone, PartialEq, Eq)]
pub(super) struct FileIdentity {
    device: u64,
    inode: u64,
    modified: SystemTime,
}
impl FileIdentity {
    pub(super) fn at(path: &Path) -> io::Result<Self> {
        let m = fs::metadata(path)?;
        Ok(Self {
            device: m.dev(),
            inode: m.ino(),
            modified: m.modified()?,
        })
    }
    fn for_process(pid: libc::pid_t) -> io::Result<Self> {
        let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let len = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as _) };
        if len <= 0 {
            return Err(io::Error::last_os_error());
        }
        Self::at(Path::new(OsStr::from_bytes(&path[..len as usize])))
    }
}

const EXECUTABLE: &str = "Contents/MacOS/Achbit-Computer-Use";
/// The shared lease on the cloned executable protects its launch path until exit.
pub(super) struct LaunchImage {
    _lease: File,
    pub(super) app: PathBuf,
    source: PathBuf,
    installed: FileIdentity,
    launched: FileIdentity,
}

impl LaunchImage {
    pub(super) fn pin(source: &Path, installed: FileIdentity) -> Result<Self, String> {
        crate::UserDirectories::resolve()
            .and_then(|dirs| Self::pin_in(source, installed, &dirs.cache_dir))
            .map_err(|e| format!("computer_component_image_prepare_failed: {e}"))
    }

    fn pin_in(source: &Path, installed: FileIdentity, cache: &Path) -> io::Result<Self> {
        let source_path = std::path::absolute(source)?;
        let resolved = source.canonicalize()?;
        let container = enclosing_app(&resolved);
        let helper = resolved.strip_prefix(container).expect("enclosing App");

        // Bind the slot to the logical installation and the location of the
        // leased executable inside its signed hierarchy. An override that
        // switches layouts must leave the previous helper's path intact.
        let key = Sha256::new()
            .chain_update(source_path.as_os_str().as_bytes())
            .chain_update([0])
            .chain_update(helper.as_os_str().as_bytes())
            .finalize();
        let slot = cache.join("computer-use").join(format!("{key:x}"));
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&slot)?;
        let preparation = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&slot)?;
        let metadata = preparation.metadata()?;
        if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o022 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Computer Use launch directory must be owned and writable only by the current user",
            ));
        }
        FileExt::lock_exclusive(&preparation)?;

        // Name the stable location from the logical installation. A symlink
        // such as Current.app may switch between differently named releases.
        let logical = enclosing_app(&source_path);
        let name = if logical.extension() == Some(OsStr::new("app")) {
            logical.file_name().expect("App bundle name")
        } else {
            // A suffixless override still needs an enclosing App for LaunchServices.
            OsStr::new("Computer Use.app")
        };
        let root = slot.join(name);
        let staging = slot.join(".staging");
        if staging.try_exists()? {
            // On a filesystem without atomic exchange, a crashed publisher may
            // have moved the working image aside without installing its successor.
            let previous = staging.join(".previous");
            if previous.try_exists()? && !root.try_exists()? {
                fs::rename(previous, &root)?;
            }
            fs::remove_dir_all(&staging)?;
        }

        let app = root.join(helper);
        let executable = app.join(EXECUTABLE);
        let signature = signed_bundle::Signature::verified(container, helper)?;
        if signed_bundle::Signature::verified(&root, helper)
            .ok()
            .as_ref()
            != Some(&signature)
        {
            // The directory lock serializes Host launch preparation. The Mach-O
            // lock additionally covers running Hosts and helpers draining after
            // a Host crash. Keep the old inode locked throughout publication.
            let _previous = match File::open(&executable) {
                Ok(file) => {
                    FileExt::try_lock_exclusive(&file).map_err(|error| {
                        if error.kind() == io::ErrorKind::WouldBlock {
                            io::Error::new(error.kind(), "the previous Computer Use image is still in use; retry after its executor exits")
                        } else {
                            error
                        }
                    })?;
                    Some(file)
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            };
            fs::create_dir(&staging)?;
            let staged = staging.join(name);
            signed_bundle::stage(container, &staged)?;
            if signed_bundle::Signature::verified(&staged, helper)? != signature
                || FileIdentity::at(&source.join(EXECUTABLE))? != installed
            {
                return Err(io::Error::other(
                    "installed image changed during preparation; observe again",
                ));
            }
            signed_bundle::publish(&staged, &root)?;
            fs::remove_dir_all(staging)?;
        }

        let lease = File::open(&executable)?;
        FileExt::try_lock_shared(&lease)?;
        let launched = FileIdentity::at(&executable)?;
        if FileIdentity::at(&source.join(EXECUTABLE))? != installed {
            return Err(io::Error::other(
                "installed image changed during preparation; observe again",
            ));
        }
        Ok(Self {
            _lease: lease,
            app,
            source: source.to_owned(),
            installed,
            launched,
        })
    }
}

fn enclosing_app(source: &Path) -> &Path {
    source
        .ancestors()
        .skip(1)
        .find(|p| p.extension() == Some(OsStr::new("app")))
        .unwrap_or(source)
}

pub(super) struct ExecutorImage {
    pid: libc::pid_t,
    launch: LaunchImage,
    // A failed observation can still own a stream if only its screenshot failed.
    owners: HashSet<(String, String)>,
}
impl ExecutorImage {
    pub(super) fn new(pid: libc::pid_t, launch: LaunchImage) -> Self {
        Self {
            pid,
            launch,
            owners: HashSet::new(),
        }
    }
    pub(super) fn current(&self, installed: FileIdentity) -> Result<bool, String> {
        if self.launch.installed != installed {
            return Ok(false);
        }
        match FileIdentity::for_process(self.pid) {
            Ok(running) => Ok(running == self.launch.launched),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(format!(
                "computer_executor_image_unverifiable: pid {}: {e}; no input dispatched",
                self.pid
            )),
        }
    }
    fn key(binding: &Value) -> Option<(String, String)> {
        Some((
            binding["sessionId"].as_str()?.into(),
            binding["runId"].as_str()?.into(),
        ))
    }
    pub(super) fn owns(&self, binding: &Value) -> bool {
        Self::key(binding).is_some_and(|owner| self.owners.contains(&owner))
    }
    pub(super) fn acquire(&mut self, binding: &Value) {
        if let Some(key) = Self::key(binding) {
            self.owners.insert(key);
        }
    }
    pub(super) fn release(&mut self, binding: &Value) {
        if let Some(key) = Self::key(binding) {
            self.owners.remove(&key);
        }
    }
    pub(super) fn status(&self, result: &mut Value) {
        let location = if result["ok"] == true {
            &mut result["data"]["executor"]
        } else {
            &mut result["diagnostics"]["native"]["executor"]
        };
        if location.is_object() {
            location["installedBundlePath"] = json!(self.launch.source);
        }
    }
    fn facts(&self, action: &Value) -> Value {
        json!({"stage":"executorImage","reason":"executorImageReplaced","phase":action,"executorPid":self.pid,"dispatched":false})
    }
    pub(super) fn rejection(&self, action: &Value, detail: &str) -> Value {
        json!({"ok":false,"message":format!("Computer Use executor image replaced (pid {}); {detail}", self.pid),"diagnostics":self.facts(action)})
    }
}

/// Some(reply) refuses to dispatch the original request. None authorizes retirement,
/// never replay of a grounded action. Called under the physical execute channel lock.
pub(super) fn prepare_retirement(
    c: &mut Connection,
    binding: &Value,
    input: &Value,
) -> Result<Option<Value>, String> {
    let action = &input["action"];
    if !matches!(
        action.as_str(),
        Some(
            "computer:status"
                | "computer:observe"
                | "computer:capture"
                | "computer:listApps"
                | "computer:listWindows"
        )
    ) {
        return Ok(Some(c.image.rejection(
            action,
            "no input dispatched. Observe the exact window again before acting.",
        )));
    }
    if c.image.owners.is_empty() {
        return Ok(None);
    }
    if action == "computer:status" {
        // Catalog readiness does not drop an active share or authorize a new one.
        let mut status = ComputerUseHost::exchange(c, binding, input)?;
        if status["ok"] == true {
            status["data"]["executorImage"] = c.image.facts(action);
        }
        c.image.status(&mut status);
        return Ok(Some(status));
    }
    let owner = ExecutorImage::key(binding);
    if c.image.owners.iter().any(|key| Some(key) != owner.as_ref()) {
        return Ok(Some(c.image.rejection(action, "another run still owns sharing. Wait for its release, then observe again. No input dispatched.")));
    }
    if action != "computer:observe" {
        return Ok(Some(c.image.rejection(action, "use a fresh observe to replace this run's sharing, or finish the run. No input dispatched.")));
    }
    // Check the OS selection in the native operation that starts release.
    let released = ComputerUseHost::exchange(
        c,
        binding,
        &json!({"action":"computer:releaseRun", "forImageReplacement":true}),
    )?;
    if released["ok"] != true {
        return Ok(Some(released));
    }
    if released["data"]["released"] != true {
        return Err("computer_run_release_not_acknowledged".into());
    }
    c.image.release(binding);
    Ok(None)
}
