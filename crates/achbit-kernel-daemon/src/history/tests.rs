use super::*;

struct Fixture {
    _dir: tempfile::TempDir,
    history: History,
    db: Connection,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::HostPaths::at(dir.path());
        crate::conversation_catalog::ConversationCatalog::load(&paths.catalog_store_path).unwrap();
        crate::local_agent_store::SessionCatalogReader::open(&paths.session_store_path).unwrap();
        let history = History::new(&paths);
        let db = history.db().unwrap();
        db.execute_batch(
            "INSERT INTO directory.projects VALUES ('A','A','now','now'),('B','B','now','now');",
        )
        .unwrap();
        Self {
            _dir: dir,
            history,
            db,
        }
    }

    fn session(&self, id: &str, project: Option<&str>) {
        self.db.execute("INSERT INTO sessions(session_id,display_title,created_at) VALUES(?1,'title','now')",[id]).unwrap();
        self.db.execute("INSERT INTO directory.session_catalog(session_id,title,project_id,workspace_bindings_json,created_at,updated_at)
           VALUES(?1,?1,?2,'[]','now','now')",params![id,project]).unwrap();
        self.event(id, "session.created", None, json!({}));
    }

    fn event(&self, id: &str, kind: &str, run: Option<&str>, payload: Value) {
        self.db.execute("INSERT INTO session_events(session_id,sequence,event_id,event_type,run_id,payload_json,occurred_at)
            SELECT ?1,coalesce(max(sequence),0)+1,hex(randomblob(16)),?2,?3,?4,'2026-12-12T22:00:00Z'
            FROM session_events WHERE session_id=?1",params![id,kind,run,payload.to_string()]).unwrap();
    }

    fn message(&self, session: &str, message: &str, text: &str) {
        self.event(
            session,
            "input.accepted",
            None,
            json!({"messageId":message,"text":text}),
        );
        self.event(
            session,
            "message.committed",
            None,
            json!({"messageId":message,"role":"user","content":text}),
        );
        self.event(
            session,
            "run.started",
            Some(message),
            json!({"inputMessageId":message,"runtimeSnapshot":{"provider":{"profileId":"test"}}}),
        );
    }

    fn drain(&self) {
        for _ in 0..20 {
            if !self.history.next_batch(&self.db).unwrap() {
                return;
            }
        }
        panic!("history worker did not finish");
    }

    fn query(&self, caller: &str, query: Value) -> Result<Value> {
        self.history.tool(caller, false, query, |q| Ok(q))
    }
}

#[test]
fn cold_backfill_live_visibility_edits_and_cascade() {
    let f = Fixture::new();
    f.session("session:source", Some("A"));
    f.session("session:same", Some("A"));
    f.session("session:other", Some("B"));
    f.session("session:plain", None);
    f.session("session:another", None);
    f.message(
        "session:source",
        "message:first",
        "用户消息里提到清理缓存 src/Session_DB.rs",
    );
    f.event("session:source","tool.completed",Some("message:first"),json!({"record":{"recordId":"record:broken","toolName":"fs.read","outcome":"failed","error":{"code":"missing","message":"not here"}}}));
    f.event(
        "session:source",
        "message.committed",
        Some("message:first"),
        json!({"role":"assistant","messageId":"message:answer","content":"assistantOnly"}),
    );
    f.event(
        "session:source",
        "run.settled",
        Some("message:first"),
        json!({"outcome":"completed","finalMessageId":"message:answer"}),
    );
    f.message("session:plain", "message:plain", "普通聊天");
    index::initialize(&f.db).unwrap();
    f.drain();
    let search = json!({"view":"search","query":"缓存 Session_DB.rs","failed":true});
    let run = json!({"view":"failures","sessionId":"session:source","runId":"message:first"});
    let around = json!({"view":"around","sessionId":"session:source","messageId":"message:first"});
    let result = f.query("session:same", search.clone()).unwrap();
    assert_eq!(result["hits"].as_array().unwrap().len(), 1);
    assert_eq!(result["hits"][0]["outcome"], "completed");
    assert_eq!(result["hits"][0]["failed"], true);
    assert_eq!(
        f.query("session:same", run.clone()).unwrap()["events"][0]["recordId"],
        "record:broken"
    );
    assert_eq!(
        f.query("session:same", around.clone()).unwrap()["messages"][1]["messageId"],
        "message:answer"
    );
    assert_eq!(
        f.query(
            "session:same",
            json!({"view":"search","query":"assistantOnly"})
        )
        .unwrap()["hits"],
        json!([])
    );
    assert_eq!(
        f.query("session:other", search.clone()).unwrap()["hits"],
        json!([])
    );
    assert_eq!(
        f.query(
            "session:another",
            json!({"view":"search","query":"普通聊天"})
        )
        .unwrap()["hits"][0]["sessionId"],
        "session:plain"
    );
    assert_eq!(
        f.query("session:plain", run.clone()).unwrap_err().code,
        "history_access_denied"
    );
    assert!(f.query("session:other", around.clone()).is_err());
    assert!(f
        .history
        .tool("session:same", true, search.clone(), |q| Ok(q))
        .is_err());
    f.message(
        "session:other",
        "message:explicit",
        "Please read session:source.",
    );
    assert!(f.query("session:other", around.clone()).is_ok());
    f.history
        .desktop(json!({"action":"configure","sessionId":"session:source","enabled":false}))
        .unwrap();
    assert!(f.query("session:same", around.clone()).is_err());
    assert!(!can_share(&f.history.catalog, "session:source").unwrap());
    f.history
        .desktop(json!({"action":"configure","sessionId":"session:source","enabled":true}))
        .unwrap();
    f.history
        .desktop(json!({"action":"configure","enabled":false}))
        .unwrap();
    assert_eq!(
        f.query("session:same", search.clone()).unwrap()["hits"],
        json!([])
    );
    f.history
        .desktop(json!({"action":"configure","enabled":true}))
        .unwrap();
    f.event(
        "session:source",
        "conversation.revised",
        None,
        json!({"fromSequence":2,"throughSequence":7}),
    );
    assert_eq!(
        f.query("session:same", search.clone()).unwrap()["hits"],
        json!([])
    );
    assert!(f.query("session:same", around).is_err());
    assert!(f.query("session:same", run).is_err());
    f.message("session:source", "message:new", "新的缓存处理");
    f.drain();
    index::rebuild(&f.db).unwrap();
    f.drain();
    let search = json!({"view":"search","query":"缓存"});
    assert_eq!(
        f.query("session:same", search.clone()).unwrap()["hits"][0]["messageId"],
        "message:new"
    );
    f.db.execute("INSERT INTO directory.session_family_cleanup VALUES ('session:source','session:source',0,NULL,'a','o')",[]).unwrap();
    assert_eq!(f.query("session:same", search).unwrap()["hits"], json!([]));
    assert!(f
        .query(
            "session:other",
            json!({"view":"messages","sessionId":"session:source"})
        )
        .is_err());
    f.db.execute("DELETE FROM sessions WHERE session_id='session:source'", [])
        .unwrap();
    assert_eq!(
        f.db.query_row(
            "SELECT count(*) FROM history_user_fts WHERE history_user_fts MATCH '缓'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn source_lineage_is_not_a_grant_and_pastes_can_be_reopened() {
    let f = Fixture::new();
    index::initialize(&f.db).unwrap();
    for name in [
        "session:root",
        "session:fork",
        "session:other",
        "session:sibling",
    ] {
        f.session(name, None);
    }
    for name in ["session:fork", "session:sibling"] {
        f.db.execute("INSERT INTO directory.session_branches VALUES (?1,'session:root','message:prefix',3,?2)",
            params![name,json!([{"sessionId":"session:root","throughSequence":3}]).to_string()]).unwrap();
    }
    f.message("session:root", "message:root", "查看 session:root 私有后文");
    f.event("session:fork","message.committed",None,json!({"messageId":"message:root","role":"user",
        "content":"查看 session:root 私有后文","branchOrigin":{"sessionId":"session:root","messageId":"message:root","sequence":3}}));
    f.message("session:sibling", "message:sibling", "私有后文");
    f.event(
        "session:root",
        "input.accepted",
        None,
        json!({"messageId":"dispatch"}),
    );
    f.event(
        "session:root",
        "message.committed",
        None,
        json!({"role":"user","messageId":"dispatch","content":"旧派单内容"}),
    );
    f.event(
        "session:root",
        "run.started",
        Some("dispatch"),
        json!({"inputMessageId":"dispatch","runtimeSnapshot":{"projectAssignment":{"id":"agent"}}}),
    );
    let dir =
        crate::conversation_api::session_attachment_root(&f.history.attachments, "session:root")
            .join("paste");
    std::fs::create_dir_all(&dir).unwrap();
    let pasted = "x".repeat(5000) + " 粘贴原文";
    std::fs::write(dir.join("user-input.txt"), &pasted).unwrap();
    f.db.execute(
        "INSERT INTO directory.workspaces VALUES ('w','user-input',?1,'session:root','today')",
        [dir.canonicalize().unwrap().to_string_lossy().as_ref()],
    )
    .unwrap();
    f.event(
        "session:root",
        "input.accepted",
        None,
        json!({"messageId":"paste","text":""}),
    );
    f.event("session:root","message.committed",Some("message:root"),json!({"role":"user","messageId":"paste","content":"",
         "filesystemReferences":[{"source":"pastedText","workspaceId":"w","logicalPath":"user-input.txt","kind":"file","byteLength":pasted.len()}]}));
    f.drain();
    let search = json!({"view":"search","query":"私有后文"});
    assert_eq!(
        f.query("session:fork", search.clone()).unwrap()["hits"],
        json!([])
    );
    assert!(f
        .query(
            "session:fork",
            json!({"view":"messages","sessionId":"session:root"})
        )
        .is_err());
    assert_eq!(
        f.query("session:other", search).unwrap()["hits"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        f.query("session:other", json!({"view":"search","query":"旧派单"}))
            .unwrap()["hits"],
        json!([])
    );
    assert!(f
        .query("session:other", json!({"view":"search","query":"粘贴"}))
        .unwrap()["hits"][0]["snippet"]
        .as_str()
        .unwrap()
        .contains("粘贴原文"));
    let around=f.query("session:other",json!({"view":"around","messageId":"paste","sessionId":"session:root","offset":5000,"before":0})).unwrap();
    assert_eq!(around["messages"][0]["content"], " 粘贴原文");
}

#[test]
fn adopted_input_plan_interaction_and_grants_use_only_live_human_facts() {
    let f = Fixture::new();
    index::initialize(&f.db).unwrap();
    let source = "session:main";
    f.session(source, Some("A"));
    f.session("session:reader", Some("A"));
    f.session("session:far", Some("B"));
    f.message(source, "main", "首次输入");
    f.event(
        source,
        "input.queued",
        Some("main"),
        json!({"messageId":"pending","text":"未采用文本"}),
    );
    f.event(
        source,
        "input.queued",
        Some("main"),
        json!({"messageId":"added","text":"已采用追加"}),
    );
    for (id, text, extra) in [
        ("added", "已采用追加", None),
        ("plan", "用户计划修改", Some("plan.revision.requested")),
        ("question", "用户交互回答", Some("interaction.resolved")),
    ] {
        f.event(
            source,
            "input.accepted",
            None,
            json!({"messageId":id,"text":text}),
        );
        if let Some(kind) = extra {
            f.event(
                source,
                kind,
                Some("main"),
                json!({"response":text,"text":text}),
            );
        }
        f.event(
            source,
            "message.committed",
            Some("main"),
            json!({"role":"user","messageId":id,"content":text}),
        );
    }
    f.event(source,"provider.attempt.updated",Some("main"),
        json!({"providerAttemptId":"failed","phase":"failed","attempt":1,"error":{"code":"test","message":"try again"}}));
    f.event(
        source,
        "provider.attempt.updated",
        Some("main"),
        json!({"providerAttemptId":"success","phase":"completed","attempt":2}),
    );
    f.event(
        source,
        "run.settled",
        Some("main"),
        json!({"outcome":"completed","finalMessageId":"reply"}),
    );
    f.event(
        source,
        "input.accepted",
        None,
        json!({"messageId":"dispatch","text":"Read session:far"}),
    );
    f.event(
        source,
        "message.committed",
        None,
        json!({"role":"user","messageId":"dispatch","content":"Read session:far"}),
    );
    f.event(
        source,
        "run.started",
        Some("dispatch"),
        json!({"inputMessageId":"dispatch","runtimeSnapshot":{"projectAssignment":true}}),
    );
    f.event(
        source,
        "input.accepted",
        None,
        json!({"messageId":"fake","text":"unrelated text"}),
    );
    f.event(
        source,
        "message.committed",
        Some("main"),
        json!({"messageId":"fake","content":"Read session:far","role":"user"}),
    );
    f.drain();

    for (text, expected) in [
        ("计划修改", "plan"),
        ("交互回答", "question"),
        ("已采用", "added"),
    ] {
        let hit = f
            .query(
                "session:reader",
                json!({"view":"search","query":text,"failed":true,
            "outcome":"completed","since":"2026-12-12","until":"2026-12-13"}),
            )
            .unwrap();
        assert_eq!(hit["hits"][0]["messageId"], expected);
        assert_eq!(hit["hits"][0]["runId"], "main");
    }
    for text in ["未采用", "Read session:far"] {
        assert_eq!(
            f.query("session:reader", json!({"view":"search","query":text}))
                .unwrap()["hits"],
            json!([])
        );
    }
    assert!(f
        .query(
            "session:reader",
            json!({"view":"around","sessionId":source,"messageId":"dispatch"})
        )
        .is_err());
    assert!(f
        .query(
            "session:reader",
            json!({"view":"run","sessionId":source,"runId":"dispatch"})
        )
        .is_err());
    let failed = f
        .query(
            "session:reader",
            json!({"view":"failures","sessionId":source,"runId":"main"}),
        )
        .unwrap();
    assert_eq!(failed["events"][0]["providerAttemptId"], "failed");
    let other = json!({"sessionId":"session:far","view":"messages"});
    assert!(f.query(source, other.clone()).is_err());
    f.message(source, "real", "Please read session:far.");
    assert!(f.query(source, other.clone()).is_ok());
    assert!(f
        .history
        .tool(source, true, other, |_| Ok(json!({})))
        .is_err());
}

#[test]
fn delete_project_preserves_chat_and_only_explicit_opt_in_changes_default_scope() {
    for share in [false, true] {
        let f = Fixture::new();
        index::initialize(&f.db).unwrap();
        f.session("session:leave", Some("A"));
        f.session("session:private", Some("A"));
        f.session("session:ordinary", None);
        f.message("session:leave", "m", "项目退出");
        f.message("session:private", "m", "项目退出");
        f.drain();
        f.history
            .desktop(json!({"action":"configure","sessionId":"session:private","enabled":false}))
            .unwrap();
        let mut catalog =
            crate::conversation_catalog::ConversationCatalog::load(&f.history.catalog).unwrap();
        catalog
            .remove_project(&f.history.catalog, "A", "now", share)
            .unwrap();
        assert!(catalog
            .session("session:leave")
            .unwrap()
            .project_id
            .is_none());
        assert_eq!(
            can_share(&f.history.catalog, "session:leave").unwrap(),
            share
        );
        assert!(!can_share(&f.history.catalog, "session:private").unwrap());
        let hits = f
            .query(
                "session:ordinary",
                json!({"view":"search","query":"项目退出"}),
            )
            .unwrap();
        assert_eq!(hits["hits"].as_array().unwrap().len(), usize::from(share));
        if share {
            let result = f.history.tool(
                "session:ordinary",
                false,
                json!({"view":"messages","sessionId":"session:leave"}),
                |_| {
                    f.history.desktop(
                        json!({"action":"configure","sessionId":"session:leave","enabled":false}),
                    )?;
                    Ok(json!({"content":"withheld"}))
                },
            );
            assert_eq!(result.unwrap_err().code, "history_access_denied");
        }
    }
}

#[test]
fn unpublished_branch_waits_for_catalog_without_blocking_other_sessions() {
    let f = Fixture::new();
    index::initialize(&f.db).unwrap();
    let pending = "session:branch";
    f.db.execute(
        "INSERT INTO sessions(session_id,display_title,created_at) VALUES(?1,'branch','now')",
        [pending],
    )
    .unwrap();
    f.event(pending, "session.created", None, json!({}));
    f.event(pending,"message.committed",None,json!({"messageId":"q","role":"user","content":"",
        "branchOrigin":{"sessionId":"session:source","messageId":"q","sequence":3},
        "filesystemReferences":[{"workspaceId":"w","source":"pastedText","logicalPath":"user-input.txt","kind":"file","byteLength":6}]}));
    f.session("session:ready", None);
    f.message("session:ready", "m", "已发布");
    f.drain();
    assert_eq!(policy::settings(&f.db).unwrap()["indexedMessages"], 1);
    assert!(policy::indexing(&f.db).unwrap());
    let dir = crate::conversation_api::session_attachment_root(&f.history.attachments, pending)
        .join("paste");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("user-input.txt"), "粘贴").unwrap();
    f.db.execute(
        "INSERT INTO directory.workspaces VALUES ('w','user-input',?1,?2,'now')",
        params![dir.canonicalize().unwrap().to_string_lossy(), pending],
    )
    .unwrap();
    f.db.execute("INSERT INTO directory.session_catalog(session_id,title,workspace_bindings_json,created_at,updated_at)
           VALUES(?1,?1,'[]','now','now')",[pending]).unwrap();
    f.drain();
    assert!(!policy::indexing(&f.db).unwrap());
    assert_eq!(
        f.query("session:ready", json!({"view":"search","query":"粘贴"}))
            .unwrap()["hits"][0]["sessionId"],
        pending
    );
}

#[test]
fn deleting_a_project_waits_for_concurrent_catalog_writer() {
    let f = Fixture::new();
    f.session("session:leave", Some("A"));
    let path = &f.history.catalog;
    let mut catalog = crate::conversation_catalog::ConversationCatalog::load(path).unwrap();
    let mut writer = crate::conversation_catalog::catalog_connection(path).unwrap();
    let batch = writer
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            tx.send(catalog.remove_project(path, "A", "now", false))
                .unwrap()
        });
        let early = rx.recv_timeout(std::time::Duration::from_millis(100));
        batch.commit().unwrap();
        assert!(
            matches!(early, Err(std::sync::mpsc::RecvTimeoutError::Timeout)),
            "{early:?}"
        );
        rx.recv_timeout(std::time::Duration::from_secs(6))
            .unwrap()
            .unwrap();
    });
    assert!(!can_share(path, "session:leave").unwrap());
}

#[test]
fn legacy_catalog_pending_first_index_exposes_no_text_or_missing_table_errors() {
    let f = Fixture::new();
    // Recreate the pre-index store in the isolated, still empty fixture.
    f.db.execute_batch(
        "DROP TRIGGER IF EXISTS history_revision;
      DROP TRIGGER IF EXISTS history_enqueue;
      DROP TABLE IF EXISTS history_locations;
      DROP TABLE IF EXISTS history_user_fts;
      DROP TABLE IF EXISTS history_cursor;
      DROP TABLE IF EXISTS history_runs;",
    )
    .unwrap();
    assert!(!ready(&f.db).unwrap());
    f.session("session:old", None);
    f.session("session:reader", None);
    f.message("session:old", "m", "请求原文");
    let state = f
        .history
        .desktop(json!({"action":"configure","sessionId":"session:old","enabled":false}))
        .unwrap();
    assert_eq!(state["indexing"], true);
    assert_eq!(state["disabledSessionIds"], json!(["session:old"]));
    let pending = json!({"hits":[],"indexing":true});
    let query = json!({"view":"search","query":"请求原文"});
    assert_eq!(f.query("session:reader", query.clone()).unwrap(), pending);
    assert_eq!(
        f.history
            .desktop(json!({"action":"search","query":"请求原文"}))
            .unwrap(),
        pending
    );
    assert_eq!(
        f.history
            .desktop(json!({"action":"around","sessionId":"session:old","messageId":"m"}))
            .unwrap_err()
            .code,
        "history_index_preparing"
    );
    index::initialize(&f.db).unwrap();
    assert!(ready(&f.db).unwrap());
    f.drain();
    assert_eq!(
        f.query("session:reader", query.clone()).unwrap()["hits"],
        json!([])
    );
    f.history
        .desktop(json!({"action":"configure","sessionId":"session:old","enabled":true}))
        .unwrap();
    assert_eq!(
        f.query("session:reader", query).unwrap()["hits"][0]["messageId"],
        "m"
    );
}
