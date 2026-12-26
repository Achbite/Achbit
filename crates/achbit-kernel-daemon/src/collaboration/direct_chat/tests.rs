use super::*;
use crate::collaboration::tests::Store;

struct Fixture {
    st: Store,
    chats: DirectChats,
}

impl Fixture {
    fn new(program: &str, args: &[&str]) -> Self {
        let st = Store::new();
        let dir = st.c.parent().unwrap().join("project");
        std::fs::create_dir(&dir).unwrap();
        let db = Connection::open(&st.c).unwrap();
        db.execute(
            "UPDATE workspaces SET canonical_root=? WHERE workspace_id='w'",
            [dir.to_str().unwrap()],
        )
        .unwrap();
        st.run_command(json!({"action":"registry.save","expectedRevision":0,"entity":{"id":"plain","name":"Plain","kind":"custom","transport":"oneshot-stdio","executable":program,"args":args,"timeoutMs":20000}}),false);
        Self {
            st,
            chats: DirectChats::default(),
        }
    }
    fn probe(&self) {
        transaction(&self.st.c, &self.st.s, |db| {
            let info = registration(db, "plain")?;
            let result = crate::external_agent::probe_oneshot(req(&info, "executable")?);
            save_probe(db, &info, &result)
        })
        .unwrap();
    }
    fn run(&self, v: Value) -> R<Receipt> {
        transaction(&self.st.c, &self.st.s, |db| prepare(db, &self.chats, &v))
    }
    fn create(&self) -> Value {
        json!({"action":"direct.create","requestId":"create-1","registrationId":"plain","projectId":"p","nativeSandbox":"none"})
    }
    fn open(&self) -> Value {
        self.probe();
        self.run(self.create()).unwrap().value["sessionId"].clone()
    }
    fn read(&self, session: &Value) -> Value {
        self.run(json!({"action":"direct.read","sessionId":session}))
            .unwrap()
            .value
    }
    async fn request(&self, value: Value) -> Value {
        command(
            self.chats.clone(),
            (self.st.c.clone(), self.st.s.clone()),
            value,
        )
        .await
        .unwrap()
    }
}

fn send(session: &Value, request: &str) -> Value {
    json!({"action":"direct.send","sessionId":session,"requestId":request,"text":"  A\n中文\n"})
}

#[test]
fn direct_chat_requires_a_verified_program_and_an_explicit_sandbox_choice() {
    let f = Fixture::new("/bin/cat", &[]);
    assert!(f.run(f.create()).is_err());
    let session = f.open();
    let mut v = f.create();
    v["nativeSandbox"] = json!("unknown");
    assert!(f.run(v).is_err());
    let mut v = f.create();
    v["title"] = json!("Different");
    assert!(f.run(v).is_err());
    let mut v = send(&session, "first");
    v["author"] = json!("agent");
    assert!(f.run(v).is_err());
    assert_eq!(session, f.run(f.create()).unwrap().value["sessionId"]);
    let list = f
        .run(json!({"action":"direct.read","projectId":"p"}))
        .unwrap()
        .value;
    assert_eq!(list["sessions"][0]["sessionId"], session);
    assert!(!list.to_string().contains("/bin/cat"));
    assert!(f
        .run(json!({"action":"direct.read","projectId":"other"}))
        .unwrap()
        .value["sessions"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(f.st.rejected(send(&session, "model")));
    let db = Connection::open(&f.st.c).unwrap();
    assert!(db
        .query_row(
            "SELECT profile_id IS NULL FROM session_catalog WHERE session_id=?",
            [session.as_str().unwrap()],
            |r| r.get::<_, bool>(0)
        )
        .unwrap());
    for table in ["collab_members", "collab_tasks", "collab_attempts"] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    let catalog = crate::conversation_catalog::ConversationCatalog::load(&f.st.c).unwrap();
    assert!(catalog.session(session.as_str().unwrap()).is_none());
    assert_eq!(f.read(&session)["sessionId"], session);
}

#[test]
fn direct_chat_retries_recover_the_same_turn_and_never_guess_a_lost_outcome() {
    let f = Fixture::new("/bin/cat", &[]);
    let session = f.open();
    let first = f.run(send(&session, "one")).unwrap();
    assert!(first.start.is_some() && f.chats.active());
    assert_eq!(first.value, f.run(send(&session, "one")).unwrap().value);
    assert!(f.run(send(&session, "two")).is_err());
    let mut conflict = send(&session, "one");
    conflict["text"] = json!("changed");
    assert!(f.run(conflict).is_err());
    drop(first);
    let retry = f.run(send(&session, "one")).unwrap();
    assert!(retry.start.is_none());
    assert_eq!(retry.value["status"], "unknown");
    assert_eq!(f.read(&session)["turns"][0]["text"], "  A\n中文\n");
    let next = f.run(send(&session, "two")).unwrap();
    assert_ne!(next.value["turnId"], retry.value["turnId"]);
    let cmd = json!({"action":"direct.stop","sessionId":session,"turnId":next.value["turnId"],"requestId":"stop"});
    let mut stale = cmd.clone();
    stale["turnId"] = retry.value["turnId"].clone();
    assert!(f.run(stale).is_err());
    let stop = f.run(cmd.clone()).unwrap();
    assert_eq!(stop.value["status"], "stopping");
    assert!(stop.stop.is_some() && f.run(cmd).unwrap().stop.is_none());
}

#[test]
fn direct_chat_existing_input_stays_bound_when_registration_or_workspace_changes() {
    let f = Fixture::new("/bin/cat", &[]);
    let session = f.open();
    let first = f.run(send(&session, "one")).unwrap();
    let work = first.start.unwrap();
    assert_eq!(work.job.prompt, "  A\n中文\n");
    let db = Connection::open(&f.st.c).unwrap();
    db.execute("UPDATE collab_registry SET data=json_set(data,'$.instanceId','replacement') WHERE id='plain'",[]).unwrap();
    settle(&db, &work.lease.turn, Ok("only answer".into()), true).unwrap();
    drop(work);
    assert!(f.run(send(&session, "two")).is_err());
    assert!(f.run(send(&session, "one")).unwrap().start.is_none());
    let data = f.read(&session);
    assert_eq!(data["turns"][0]["answer"], "only answer");
    assert_eq!(data["turns"][0]["released"], true);
    let mut new = f.create();
    new["requestId"] = json!("fresh");
    let fresh = f.run(new).unwrap().value["sessionId"].clone();
    db.execute("UPDATE workspaces SET canonical_root='/different'", [])
        .unwrap();
    assert!(f.run(send(&fresh, "another")).is_err());
}

#[test]
fn direct_chat_pagination_does_not_mix_sessions_or_restart_programs() {
    let f = Fixture::new("/bin/cat", &[]);
    let session = f.open();
    let db = Connection::open(&f.st.c).unwrap();
    for n in 0..22 {
        let work = f
            .run(send(&session, &format!("send-{n}")))
            .unwrap()
            .start
            .unwrap();
        settle(&db, &work.lease.turn, Ok(n.to_string()), true).unwrap();
    }
    let recent = f.read(&session);
    assert_eq!(recent["turns"].as_array().unwrap().len(), 20);
    assert_eq!(recent["turns"][0]["answer"], "2");
    let page=f.run(json!({"action":"direct.read","sessionId":session,"beforeTurnId":recent["turns"][0]["turnId"]})).unwrap().value;
    assert_eq!(page["turns"].as_array().unwrap().len(), 2);
    assert_eq!(page["turns"][1]["answer"], "1");
    assert_eq!(page["hasEarlier"], false);
    assert!(!f.chats.active());
}

// Called by the existing native Bubblewrap check, using a temporary Host catalog.
pub(crate) async fn native_round_trip() {
    for (program, args) in [
        ("/bin/cat", vec![]),
        ("/bin/sh", vec!["-c", "cat >/dev/null; sleep 25"]),
    ] {
        let f = Fixture::new(program, &args);
        let session = f.open();
        let receipt = f.request(send(&session, "first")).await;
        assert_eq!(receipt["status"], "running");
        if program == "/bin/sh" {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let stopped=f.request(json!({"action":"direct.stop","sessionId":session,"turnId":receipt["turnId"],"requestId":"stop"})).await;
            assert_eq!(stopped["status"], "stopping");
        }
        tokio::time::timeout(Duration::from_secs(14), async {
            while f.chats.active() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        let data = f.read(&session);
        let row = &data["turns"][0];
        assert_eq!(row["released"], true, "{row}");
        assert_eq!(row["turnId"], receipt["turnId"]);
        if program == "/bin/cat" {
            assert_eq!(row["status"], "completed", "{row}");
            assert_eq!(row["answer"], "  A\n中文\n");
        } else {
            assert_eq!(row["status"], "cancelled", "{row}");
        }
        let retry = f.request(send(&session, "first")).await;
        assert_eq!(retry["turnId"], receipt["turnId"]);
        assert!(!f.chats.active());
        assert_eq!(f.read(&session)["turns"].as_array().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn direct_chat_shutdown_requires_confirmed_release_and_settlement() {
    let chats = DirectChats::default();
    let mut lease = chats.claim("active".into()).unwrap();
    lease.unconfirmed = true;
    let shutdown = tokio::spawn({
        let chats = chats.clone();
        async move { chats.shutdown().await }
    });
    lease.cancel.changed().await.unwrap();
    assert!(chats.claim("later".into()).is_err());
    drop(lease);
    assert!(!shutdown.await.unwrap());
    let idle = DirectChats::default();
    drop(idle.claim("rolled-back".into()).unwrap());
    assert!(idle.shutdown().await);
}

#[tokio::test]
async fn direct_chat_rejects_a_redirected_project_before_launch() {
    let f = Fixture::new("/bin/cat", &[]);
    let session = f.open();
    let work = f.run(send(&session, "bound")).unwrap().start.unwrap();
    let root = &work.job.workspace;
    let target = tempfile::tempdir().unwrap();
    std::fs::remove_dir(root).unwrap();
    std::os::unix::fs::symlink(target.path(), root).unwrap();
    let mut released = true;
    let result = crate::external_agent::direct_once(
        &work.job,
        &f.st.c,
        &f.st.s,
        work.lease.cancel.clone(),
        &mut released,
    )
    .await;
    assert_eq!(result.unwrap_err(), "direct_workspace_changed");
    assert!(released);
}

mod detached;
mod isolation;
