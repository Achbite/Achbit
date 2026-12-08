//! Per-attempt Windows IPC for the existing project mailbox.
use crate::windows_publish::{delete_owned, pin_directory, rename_new};
use achbit_kernel_runtime::file_watch::FileWatch;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::GENERIC_WRITE,
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
    },
};

pub(super) struct Scope {
    // Do not allow renames of the admitted directories during this scope.
    _anchor: File,
    directory: File,
    endpoint: PathBuf,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "member request is not an admitted regular frame",
    )
}

fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| (b.is_ascii_digit() || matches!(b, b'a'..=b'f')))
}

impl Scope {
    #[cfg(any(test, feature = "debug-control"))]
    pub(super) fn open(scratch: &Path) -> io::Result<Self> {
        Self::at(scratch, "member-fixture")
    }

    fn at(scratch: &Path, name: &str) -> io::Result<Self> {
        if !scratch.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let anchor = pin_directory(scratch)?;
        let endpoint = scratch.join(name);
        let dir = pin_directory(&endpoint)?;
        Ok(Self {
            _anchor: anchor,
            directory: dir,
            endpoint,
        })
    }

    fn read_frame(&self, id: &str, extension: &str) -> io::Result<Vec<u8>> {
        if !valid_id(id) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let file = File::options()
            .read(true)
            // A just-published draft may still have its writable handle open.
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(self.endpoint.join(format!("{id}.{extension}")))?;
        let meta = file.metadata()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // The handle is open and uniquely owned; Windows writes this initialized buffer.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if !meta.is_file()
            || info.nNumberOfLinks != 1
            || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || meta.len() > super::MAX_LINE as u64
        {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        file.take(super::MAX_LINE as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > super::MAX_LINE || bytes.last() != Some(&b'\n') {
            return Err(invalid());
        }
        Ok(bytes)
    }

    pub(super) fn request(&self, id: &str) -> io::Result<Value> {
        let bytes = self.read_frame(id, "request")?;
        let (observed, command) = super::member::decode_request(&bytes).ok_or_else(invalid)?;
        if id != observed {
            return Err(invalid());
        }
        Ok(command)
    }
    pub(super) fn reply(&self, id: &str, result: Value) -> io::Result<()> {
        let bytes = super::member::encode_response(id, Ok(result)).map_err(io::Error::other)?;
        self.publish(id, "response", &bytes)
    }

    fn publish(&self, id: &str, extension: &str, bytes: &[u8]) -> io::Result<()> {
        if !valid_id(id) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let draft = self.endpoint.join(format!("{}.draft", correlation_id()?));
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .access_mode(GENERIC_WRITE | DELETE)
            .share_mode(FILE_SHARE_READ)
            .open(draft)?;
        let result = (|| {
            file.write_all(bytes)?;
            file.flush()?;
            rename_new(&file, &self.directory, &format!("{id}.{extension}"))
        })();
        if result.is_err() {
            delete_owned(&file)?;
        }
        result
    }
}

fn correlation_id() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

// Synchronous entry point of the standalone --collaboration-member helper.
pub(super) fn call(scratch: &Path, command: &Value) -> Result<Value, String> {
    if !command.is_object() {
        return Err("member command must be an object".into());
    }
    let scope = Scope::at(scratch, "member-ipc").map_err(|e| e.to_string())?;
    let id = correlation_id().map_err(|e| e.to_string())?;
    let mut bytes =
        serde_json::to_vec(&json!({"id":id,"command":command})).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    if bytes.len() > super::MAX_LINE {
        return Err("member frame too large".into());
    }
    let mut watch = FileWatch::new(&[scope.endpoint.join(format!("{id}.response"))])?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(|e| e.to_string())?;
    scope
        .publish(&id, "request", &bytes)
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        tokio::time::timeout(
            std::time::Duration::from_secs(super::dsh_mcp::DEADLINE_SECONDS),
            async {
                loop {
                    match scope.read_frame(&id, "response") {
                        Ok(bytes) => {
                            let mut frame: Value =
                                serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                            if frame["id"] != id {
                                return Err("member reply ID mismatch".into());
                            }
                            return frame
                                .as_object_mut()
                                .and_then(|o| o.remove("result"))
                                .ok_or_else(|| "invalid member reply".into());
                        }
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => return Err(e.to_string()),
                    }
                    watch.next().await.ok_or("member binding closed")??;
                }
            },
        )
        .await
        .map_err(|_| "member reply timed out")?
    })
}

// Caller identity comes from the claimed Run, independent of the request.
pub(super) struct AttemptChannel<'r, 'j> {
    run: &'r super::Run<'j>,
    scope: Scope,
    dispatched: std::collections::HashSet<String>,
}

impl<'r, 'j> AttemptChannel<'r, 'j> {
    #[cfg(test)]
    fn bind(scratch: &Path, run: &'r super::Run<'j>) -> io::Result<Self> {
        Ok(Self {
            run,
            scope: Scope::open(scratch)?,
            dispatched: Default::default(),
        })
    }

    pub(super) fn create(scratch: &Path, run: &'r super::Run<'j>) -> io::Result<Self> {
        std::fs::create_dir(scratch.join("member-ipc"))?;
        Ok(Self {
            run,
            scope: Scope::at(scratch, "member-ipc")?,
            dispatched: Default::default(),
        })
    }

    pub(super) async fn serve(mut self) -> Result<Value, String> {
        let mut watch = FileWatch::new(std::slice::from_ref(&self.scope.endpoint))?;
        let mut cancelled = self.run.cancel.clone();
        loop {
            if *cancelled.borrow() {
                return Err("external_agent_cancelled".into());
            }
            let entries = std::fs::read_dir(&self.scope.endpoint).map_err(|e| e.to_string())?;
            for entry in entries {
                let name = entry.map_err(|e| e.to_string())?.file_name();
                if let Some(id) = name
                    .to_str()
                    .and_then(|n| n.strip_suffix(".request"))
                    .filter(|id| valid_id(id) && !self.dispatched.contains(*id))
                {
                    self.dispatch(id).await?;
                }
            }
            tokio::select! {
                _ = cancelled.wait_for(|stopped| *stopped) => return Err("external_agent_cancelled".into()),
                changed = watch.next() => { changed.ok_or("member binding closed")??; }
            }
        }
    }

    async fn dispatch(&mut self, id: &str) -> Result<(), String> {
        if *self.run.cancel.borrow() {
            return Err("external_agent_cancelled".into());
        }
        if self.dispatched.len() >= 1024 || self.dispatched.contains(id) {
            return Err("windows_member_frame_already_dispatched_or_full".into());
        }
        let command = self.scope.request(id).map_err(|e| e.to_string())?;
        self.dispatched.insert(id.to_owned());
        let result = super::dispatch_member_command(self.run, command).await;
        if *self.run.cancel.borrow() {
            return Err("external_agent_cancelled".into());
        }
        let result = result.unwrap_or_else(|error| serde_json::json!({"error":error}));
        self.scope.reply(id, result).map_err(|e| e.to_string())
    }
}

#[cfg(all(test, feature = "debug-control"))]
#[path = "windows_mailbox_helper_tests.rs"]
mod helper_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{collaboration, external_agent::Run};
    use serde_json::{Value, json};
    use tokio::sync::watch;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn windows_member_helper_roundtrips_through_existing_catalog() {
        let st = collaboration::tests::Store::new();
        st.run_command(
            json!({"action":"registry.save","expectedRevision":0,"entity":{
            "id":"cli","kind":"dsh","name":"ACP","executable":"dsh"}}),
            false,
        );
        st.save("bob", "native", None, Some("b"));
        st.save("sender", "cli", Some("bob"), None);
        st.run_command(
            json!({"action":"task.create","projectId":"p","requestId":"start",
            "memberId":"sender","title":"Send the project report"}),
            false,
        );
        let job = collaboration::claimed_external(&st.c, &st.s)
            .unwrap()
            .unwrap();
        let area = tempfile::tempdir().unwrap();
        let scratch = area.path().canonicalize().unwrap();
        let (stop, cancel) = watch::channel(false);
        let run = Run {
            job: &job,
            home: scratch.clone(),
            catalog: &st.c,
            session: &st.s,
            settings: area.path(),
            cancel,
        };
        let channel = AttemptChannel::create(&scratch, &run).unwrap();
        let caller = tokio::task::spawn_blocking(move || {
            let send = json!({"action":"message.send","requestId":"from-helper","to":["bob"],
                "text":"关于本轮的回邮","projectId":"unbound","memberId":"bob"});
            let first = call(&scratch, &send).unwrap();
            assert!(first["messageId"].is_string(), "{first}");
            assert_eq!(
                first["messageId"],
                call(&scratch, &send).unwrap()["messageId"]
            );
            stop.send_replace(true);
        });
        let (served, client) = tokio::join!(channel.serve(), caller);
        client.unwrap();
        assert_eq!(served.unwrap_err(), "external_agent_cancelled");
        let inbox = st.run_command(
            json!({"action":"message.recv","projectId":"p","sessionId":"b"}),
            true,
        );
        let mail = inbox["deliveries"].as_array().unwrap();
        assert_eq!(mail.len(), 1);
        assert_eq!(mail[0]["from"], "sender");
        assert_eq!(mail[0]["text"], "关于本轮的回邮");
    }

    #[tokio::test]
    async fn windows_mailbox_dispatch_binds_run_dedupes_and_stops() {
        let st = collaboration::tests::Store::new();
        st.run_command(
            json!({"action":"registry.save","expectedRevision":0,"entity":{
            "id":"pi","kind":"pi","name":"Pi","enabled":true,"executable":"pi"}}),
            false,
        );
        st.save("bob", "native", None, Some("b"));
        st.save("pi", "pi", Some("bob"), None);
        let task=st.run_command(json!({"action":"task.create","projectId":"p","requestId":"start","memberId":"pi","title":"collect report"}),false);
        let job = collaboration::claimed_external(&st.c, &st.s)
            .unwrap()
            .unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let dir = scratch.path().join("member-fixture");
        std::fs::create_dir(&dir).unwrap();
        let (notify, cancel) = watch::channel(false);
        let run = Run {
            job: &job,
            home: scratch.path().to_owned(),
            catalog: &st.c,
            session: &st.s,
            settings: scratch.path(),
            cancel,
        };
        let mut channel = AttemptChannel::bind(scratch.path(), &run).unwrap();
        let send = json!({"action":"message.send","requestId":"hello","to":["bob"],"text":"归鹤","projectId":"another-project","memberId":"bob"});
        let submit = |n: u8, command: &Value| {
            let id = format!("{n:032x}");
            std::fs::write(
                dir.join(format!("{id}.request")),
                format!("{}\n", json!({"id":id,"command":command})),
            )
            .unwrap();
            id
        };
        let reply = |id: &str| -> Value {
            serde_json::from_slice(&std::fs::read(dir.join(format!("{id}.response"))).unwrap())
                .unwrap()
        };
        assert!(!valid_id("0000000000000000000000000000000A"));
        assert!(valid_id("0000000000000000000000000000000a"));
        let first = submit(1, &send);
        channel.dispatch(&first).await.unwrap();
        let first_result = reply(&first)["result"].clone();
        assert!(first_result["messageId"].is_string(), "{first_result}");
        assert!(channel.dispatch(&first).await.is_err());
        let retry = submit(2, &send);
        channel.dispatch(&retry).await.unwrap();
        assert_eq!(
            reply(&retry)["result"]["messageId"],
            first_result["messageId"]
        );
        let accepted = st.run_command(
            json!({"action":"message.recv","projectId":"p","sessionId":"b"}),
            true,
        );
        let mails = accepted["deliveries"].as_array().unwrap();
        assert_eq!(mails.len(), 1, "{mails:?}");
        assert_eq!(mails[0]["text"], "归鹤");
        assert_eq!(mails[0]["from"], "pi");
        let cancelled = submit(
            3,
            &json!({"action":"message.send","requestId":"cancelled","to":["bob"],"text":"not sent"}),
        );
        notify.send_replace(true);
        assert_eq!(
            channel.dispatch(&cancelled).await.unwrap_err(),
            "external_agent_cancelled"
        );
        assert!(!dir.join(format!("{cancelled}.response")).exists());
        st.run_command(
            json!({"action":"task.cancel","projectId":"p","taskId":task["id"],"requestId":"stop"}),
            false,
        );
        let retired = submit(
            4,
            &json!({"action":"message.send","requestId":"retired","to":["bob"],"text":"not sent"}),
        );
        notify.send_replace(false);
        channel.dispatch(&retired).await.unwrap();
        assert!(
            reply(&retired)["result"]["error"]
                .as_str()
                .unwrap()
                .contains("No active mandate")
        );
        let accepted = st.run_command(
            json!({"action":"message.recv","projectId":"p","sessionId":"b"}),
            true,
        );
        assert_eq!(accepted["deliveries"].as_array().unwrap().len(), 1);
    }

    #[cfg(feature = "debug-control")]
    #[test]
    #[ignore = "requires a provisioned PC0-style Windows native Debug fixture"]
    fn windows_mailbox_native_child_roundtrip_and_cancel() {
        use achbit_kernel_runtime::workspace_sandbox::windows::codex_probe;
        use std::{path::PathBuf, time::Duration};
        use tokio::io::{AsyncBufReadExt, BufReader};
        use windows_sys::Win32::{
            Foundation::{CloseHandle, WAIT_OBJECT_0, WAIT_TIMEOUT},
            System::Threading::{OpenProcess, WaitForSingleObject},
        };
        struct ChildProof(windows_sys::Win32::Foundation::HANDLE);
        impl Drop for ChildProof {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { CloseHandle(self.0) };
                }
            }
        }
        let binary = PathBuf::from(std::env::var_os("ACHBIT_TEST_WINDOWS_MAILBOX_EXE").unwrap());
        let root = tempfile::tempdir().unwrap();
        let scratch = root.path().join("scratch");
        let dir = scratch.join("member-fixture");
        std::fs::create_dir_all(&dir).unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let st = collaboration::tests::Store::new();
        st.run_command(
            json!({"action":"registry.save","expectedRevision":0,"entity":{
            "id":"pi","kind":"pi","name":"Pi","enabled":true,"executable":"pi"}}),
            false,
        );
        st.save("bob", "native", None, Some("b"));
        st.save("pi", "pi", Some("bob"), None);
        st.run_command(json!({"action":"task.create","projectId":"p","requestId":"native-bus","memberId":"pi","title":"fixture"}), false);
        let job = collaboration::claimed_external(&st.c, &st.s)
            .unwrap()
            .unwrap();
        let (stop, cancel) = watch::channel(false);
        let run = Run {
            job: &job,
            home: scratch.clone(),
            catalog: &st.c,
            session: &st.s,
            settings: &scratch,
            cancel,
        };
        let mut handle = None;
        let handle_slot = &mut handle;
        let scratch_ref = &scratch;
        let run_ref = &run;
        let id = |n: u8| format!("{n:032x}");
        codex_probe::run(
            &binary,
            &scratch,
            runtime.handle().clone(),
            None,
            |stream, _, _| async move {
                let mut channel =
                    AttemptChannel::bind(scratch_ref, run_ref).map_err(|e| e.to_string())?;
                let mut lines = BufReader::new(stream).lines();
                let read =
                    |line: Option<String>| line.ok_or_else(|| "fixture ended early".to_owned());
                let pid = read(lines.next_line().await.map_err(|e| e.to_string())?)?
                    .parse::<u32>()
                    .map_err(|e| e.to_string())?;
                // SYNCHRONIZE alone permits a wait without reading process state.
                let child = ChildProof(unsafe { OpenProcess(0x0010_0000, 0, pid) });
                if child.0.is_null() || unsafe { WaitForSingleObject(child.0, 0) } != WAIT_TIMEOUT {
                    return Err("native child pid was not live while dispatching".into());
                }
                *handle_slot = Some(child);
                for n in [10, 11, 12] {
                    let id = id(n);
                    let ready = read(lines.next_line().await.map_err(|e| e.to_string())?)?;
                    if ready != id {
                        return Err(format!("unexpected ready frame {ready:?}"));
                    }
                    if n == 12 {
                        stop.send_replace(true);
                        if channel.dispatch(&id).await.err().as_deref()
                            != Some("external_agent_cancelled")
                        {
                            return Err("cancelled frame unexpectedly dispatched".into());
                        }
                    } else {
                        channel.dispatch(&id).await?;
                        if read(lines.next_line().await.map_err(|e| e.to_string())?)? != "ack" {
                            return Err(
                                "native fixture did not validate the catalog receipt".into()
                            );
                        }
                    }
                }
                Ok(())
            },
        )
        .unwrap();
        let handle = handle.unwrap();
        assert_eq!(
            unsafe { WaitForSingleObject(handle.0, Duration::from_secs(2).as_millis() as u32) },
            WAIT_OBJECT_0
        );
        assert!(!dir.join(format!("{}.response", id(12))).exists());
        let response = st.run_command(
            json!({"action":"message.recv","projectId":"p","sessionId":"b"}),
            true,
        );
        let deliveries = response["deliveries"].as_array().unwrap();
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0]["from"], "pi");
        assert_eq!(deliveries[0]["text"], "native catalog receipt");
    }
}
