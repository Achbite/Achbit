use super::*;
use crate::conversation_catalog::ConversationCatalog;
use crate::session_deletion::private_root::{access, Action};

fn fixture() -> (tempfile::TempDir, PathBuf, Connection) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("catalog.sqlite3");
    ConversationCatalog::load(&path).unwrap();
    let db = catalog_connection(&path).unwrap();
    db.execute("INSERT INTO session_catalog(session_id,title,workspace_bindings_json,created_at,updated_at)
        VALUES('session:one','Keep title','[]','10','10')",[]).unwrap();
    (root, path, db)
}

#[test]
fn archive_roundtrip_is_local_and_deleted_with_session() {
    let (_root, path, db) = fixture();
    set_archived(&db, "session:one", true).unwrap();
    set_archived(&db, "session:one", true).unwrap();
    assert!(archived_ids(&path).unwrap().contains("session:one"));
    let catalog = ConversationCatalog::load(&path).unwrap();
    assert_eq!(catalog.session("session:one").unwrap().title, "Keep title");
    set_archived(&db, "session:one", false).unwrap();
    assert!(archived_ids(&path).unwrap().is_empty());
    assert!(set_archived(&db, "session:unknown", true).is_err());
    set_archived(&db, "session:one", true).unwrap();
    db.execute("DELETE FROM session_catalog", []).unwrap();
    assert!(archived_ids(&path).unwrap().is_empty());
}

#[cfg(windows)]
#[test]
fn private_root_receipts_cover_both_win32_and_verbatim_paths() {
    let (root, catalog, db) = fixture();
    let win32 = crate::external_agent::session_home_path(root.path(), "session:one");
    let verbatim = crate::external_agent::session_home_path(
        &root.path().canonicalize().unwrap(),
        "session:one",
    );
    assert_ne!(win32, verbatim);
    prepare_root(&catalog, "session:one", "external", &win32, true).unwrap();
    prepare_root(&catalog, "session:one", "external", &verbatim, true).unwrap();
    let key = access(root.path(), &verbatim, Action::Identify)
        .unwrap()
        .unwrap();
    verify_private_root(&db, "session:one", &verbatim, Some(&key)).unwrap();
    assert!(verify_private_root(&db, "session:one", &verbatim, Some("changed")).is_err());
    db.execute(
        "INSERT INTO storage_private_roots VALUES ('session:one','external',?,?)",
        params![verbatim.to_string_lossy(), key],
    )
    .unwrap();
    assert!(verify_private_root(&db, "session:one", &win32, Some(&key)).is_err());
}

#[test]
fn creation_records_protect_replaced_and_missing_roots_before_delete() {
    let (root, path, db) = fixture();
    let owned = fs::canonicalize(root.path())
        .unwrap()
        .join("session-workdirs")
        .join("workspace-one");
    prepare_root(&path, "session:one", "workdir", &owned, true).unwrap();
    let key = access(root.path(), &owned, Action::Identify)
        .unwrap()
        .unwrap();
    verify_private_root(&db, "session:one", &owned, Some(&key)).unwrap();
    let store = root.path().join("session-workdirs");
    assert_eq!(
        pending_workdir(&path, &store, "session:one").unwrap(),
        Some(owned.clone())
    );
    fs::rename(&owned, root.path().join("moved")).unwrap();
    assert!(prepare_root(&path, "session:one", "workdir", &owned, true).is_err());
    fs::create_dir(&owned).unwrap();
    let changed = access(root.path(), &owned, Action::Identify)
        .unwrap()
        .unwrap();
    assert_ne!(changed, key);
    assert!(verify_private_root(&db, "session:one", &owned, Some(&changed)).is_err());
    db.execute("UPDATE storage_private_roots SET file_key=NULL", [])
        .unwrap();
    assert!(verify_private_root(&db, "session:one", &owned, Some(&changed)).is_err());
    db.execute("DELETE FROM session_catalog", []).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM storage_private_roots", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(owned.exists());
}

#[test]
fn preview_counts_owned_agents_separately_from_independent_branches() {
    let (_root, _path, db) = fixture();
    let journal = Connection::open_in_memory().unwrap();
    journal
        .execute_batch(include_str!(
            "../../../../contracts/agent-runtime/session.sql"
        ))
        .unwrap();
    db.execute_batch("INSERT INTO session_catalog(session_id,title,workspace_bindings_json,created_at,updated_at)
        VALUES('session:branch','Branch','[]','11','11'),('session:agent','Agent','[]','12','12');
        INSERT INTO session_branches VALUES('session:branch','session:one','msg:1',2,json_array(json_object('sessionId','session:one','throughSequence',2)));
        INSERT INTO storage_session_stats VALUES('session:one',1,'10',NULL,1,1,100,2),
            ('session:branch',3,'11',NULL,1,0,200,0),
            ('session:agent',3,'12','session:one',0,1,40,4);").unwrap();
    let list = |filter| {
        statistics::page(
            &db,
            &journal,
            List {
                filter,
                query: String::new(),
                after: None,
                ..List::default()
            },
        )
        .unwrap()
    };
    assert_eq!(list(Filter::All)["items"].as_array().unwrap().len(), 2);
    let all = list(Filter::All);
    for item in all["items"].as_array().unwrap() {
        let expected = if item["id"] == "session:branch" { 1 } else { 0 };
        assert_eq!(item["branchDepth"], expected);
    }
    set_archived(&db, "session:one", true).unwrap();
    let archived = |id: &str| {
        statistics::page(
            &db,
            &journal,
            List {
                filter: Filter::Archived,
                session_id: Some(id.into()),
                ..List::default()
            },
        )
        .unwrap()
    };
    assert_eq!(archived("session:one")["items"][0]["id"], "session:one");
    assert_eq!(archived("session:branch")["items"], json!([]));
    let result = list(Filter::Archived);
    let row = &result["items"][0];
    assert_eq!(row["privateBytes"], 140);
    assert_eq!(row["sharedBytes"], 6);
    assert_eq!(row["branches"], 1);
    assert_eq!(row["agents"], 1);
    assert_eq!(list(Filter::Old)["items"].as_array().unwrap().len(), 2);
    db.execute("INSERT INTO session_family_cleanup(session_id,root_session_id,ordinal,attachment_root,output_root)
        VALUES('session:one','session:one',0,'unused','unused')",[]).unwrap();
    assert!(set_archived(&db, "session:one", false).is_err());
    assert_eq!(list(Filter::Pending)["items"][0]["id"], "session:one");
}

#[test]
fn creation_intent_reuses_a_reserved_name_only_before_identity_is_confirmed() {
    let (root, catalog, db) = fixture();
    let bucket = root.path().canonicalize().unwrap().join("session-workdirs");
    let reserved = bucket.join("workspace-reserved");
    db.execute(
        "INSERT INTO storage_private_roots VALUES('session:one','workdir',?,NULL)",
        [reserved.to_string_lossy()],
    )
    .unwrap();
    let picked = pending_workdir(&catalog, &bucket, "session:one")
        .unwrap()
        .unwrap();
    assert_eq!(picked, reserved);
    prepare_root(&catalog, "session:one", "workdir", &picked, true).unwrap();
    assert!(picked.is_dir());
    fs::rename(&picked, root.path().join("keep")).unwrap();
    assert!(prepare_root(&catalog, "session:one", "workdir", &picked, true).is_err());
    assert!(!picked.exists());
}

#[test]
fn existing_journal_can_be_managed_before_the_history_schema_is_ready() {
    let (_root, path, mut db) = fixture();
    let journal = Connection::open_in_memory().unwrap();
    journal
        .execute_batch(include_str!(
            "../../../../contracts/agent-runtime/session.sql"
        ))
        .unwrap();
    journal
        .execute_batch(
            "INSERT INTO sessions VALUES('session:one','Example',NULL,'10');
         INSERT INTO session_events VALUES
         ('session:one',1,'event:one','session.created',NULL,NULL,'{}','10'),
         ('session:one',2,'event:two','run.started','run:one',NULL,'{}','11');",
        )
        .unwrap();
    let refresh = |db: &mut Connection| {
        statistics::update(&path, db, &journal, &inventory::Inventory::default()).unwrap();
        assert_eq!(
            db.query_row("SELECT runs FROM storage_session_stats", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
    };
    refresh(&mut db);
    assert_eq!(statistics::message_totals(&journal).unwrap(), (0, 1));
    let list = statistics::page(
        &db,
        &journal,
        List {
            filter: Filter::All,
            query: String::new(),
            after: None,
            ..List::default()
        },
    )
    .unwrap();
    assert_eq!(list["items"][0]["id"], "session:one");
    assert_eq!(list["items"][0]["active"], true);
    journal
        .execute_batch(include_str!(
            "../../../../contracts/agent-runtime/history.sql"
        ))
        .unwrap();
    journal.execute_batch("INSERT INTO history_locations(session_id,sequence,message_id,occurred_at,origin) VALUES('session:one',2,'msg:1','11','original')").unwrap();
    refresh(&mut db);
    assert_eq!(statistics::message_totals(&journal).unwrap().0, 1);
    assert_eq!(
        db.query_row("SELECT messages FROM storage_session_stats", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

fn session_journal() -> Connection {
    let journal = Connection::open_in_memory().unwrap();
    journal
        .execute_batch(include_str!(
            "../../../../contracts/agent-runtime/session.sql"
        ))
        .unwrap();
    journal
}

#[test]
fn sorting_is_global_with_stable_ties_and_family_totals_before_paging() {
    let (_dir, _, db) = fixture();
    let journal = session_journal();
    db.execute(
        "INSERT INTO projects VALUES('p','Deployment Reports','1','1')",
        [],
    )
    .unwrap();
    let mut expected = Vec::new();
    for n in 0..49i64 {
        let id = format!("session:{n:02}");
        let time = 100 + n / 3;
        let size = (n * 7) % 11;
        db.execute("INSERT INTO session_catalog(session_id,title,project_id,workspace_bindings_json,created_at,updated_at)
            VALUES(?1,?2,'p','[]','1',?3)",params![id,format!("row-{n:02}"),time.to_string()]).unwrap();
        db.execute(
            "INSERT INTO storage_session_stats VALUES(?1,1,'1',NULL,0,0,?2,?3)",
            params![id, size, 99 - n],
        )
        .unwrap();
        expected.push((id, time, size));
    }
    db.execute_batch(
        "INSERT INTO storage_session_stats VALUES('session:one',2,'400','session:00',0,0,500,6);
        INSERT INTO session_archives VALUES('session:00','1');",
    )
    .unwrap();
    expected[0].1 = 400;
    expected[0].2 += 500;
    let bytes = expected.iter().map(|(_, _, size)| size).sum::<i64>();
    for sort in [Sort::Recent, Sort::Oldest, Sort::Largest, Sort::Smallest] {
        expected.sort_by(|a, b| match sort {
            Sort::Recent => (b.1, &b.0).cmp(&(a.1, &a.0)),
            Sort::Oldest => (a.1, &a.0).cmp(&(b.1, &b.0)),
            Sort::Largest => (b.2, &b.0).cmp(&(a.2, &a.0)),
            Sort::Smallest => (a.2, &a.0).cmp(&(b.2, &b.0)),
        });
        let mut cursor = None;
        let mut got = Vec::new();
        for count in [20, 20, 9] {
            let page = statistics::page(
                &db,
                &journal,
                List {
                    query: " deployMENT ".into(),
                    sort,
                    after: cursor,
                    ..List::default()
                },
            )
            .unwrap();
            assert_eq!(page["total"], 49);
            assert_eq!(page["privateBytes"], bytes);
            let items = page["items"].as_array().unwrap();
            assert_eq!(items.len(), count);
            got.extend(items.iter().map(|r| r["id"].as_str().unwrap().to_owned()));
            cursor = serde_json::from_value(page["next"].clone()).unwrap();
            assert_eq!(cursor.is_some(), count == 20);
        }
        assert_eq!(
            got,
            expected.iter().map(|x| x.0.clone()).collect::<Vec<_>>()
        );
    }
    let filter: List =
        serde_json::from_value(json!({"filter":"archived","sort":"smallest","query":"ROW-00"}))
            .unwrap();
    let page = statistics::page(&db, &journal, filter).unwrap();
    assert_eq!(page["total"], 1);
    assert_eq!(page["items"][0]["privateBytes"], 500);
    assert_eq!(page["items"][0]["agents"], 1);
    assert!(serde_json::from_value::<List>(json!({"filter":"all","sort":"unrecognized"})).is_err());
}

#[test]
fn inactive_checks_all_members_and_refuses_a_stale_or_wider_deletion_plan() {
    let (_dir, _, db) = fixture();
    let journal = session_journal();
    db.execute_batch("INSERT INTO session_catalog(session_id,title,workspace_bindings_json,created_at,updated_at)
      VALUES('session:member','Member','[]','10','10'),('session:other','Other','[]','10','10');
      INSERT INTO storage_session_stats VALUES('session:one',1,'10',NULL,0,0,12,0),
         ('session:member',1,'10','session:one',0,0,15,5),('session:other',1,'10',NULL,0,0,99,0);").unwrap();
    journal.execute_batch("INSERT INTO sessions VALUES('session:one','Main',NULL,'10'),('session:member','Member',NULL,'10');
        INSERT INTO session_events VALUES('session:one',1,'e1','session.created',NULL,NULL,'{}','10'),
          ('session:member',1,'e2','session.created',NULL,NULL,'{}','10');").unwrap();
    let list = || {
        statistics::page(
            &db,
            &journal,
            List {
                filter: Filter::Inactive,
                inactive_days: Some(7),
                ..List::default()
            },
        )
        .unwrap()
    };
    let page = list();
    assert_eq!(page["total"], 1, "missing journal must not be eligible");
    assert_eq!(page["privateBytes"], 27);
    let preview = page["items"][0]["inactivePreview"].as_str().unwrap();
    let family = HashSet::from(["session:one".into(), "session:member".into()]);
    let check = |ids: &HashSet<String>, token: &str| {
        listing::verify(&db, &journal, "session:one", ids, token)
    };
    check(&family, preview).unwrap();
    assert!(check(&HashSet::from(["session:one".into()]), preview).is_err());
    assert!(check(&family, &preview.replace("7.", "30.")).is_err());
    assert!(check(&family, "").is_err());
    assert!(statistics::page(
        &db,
        &journal,
        List {
            filter: Filter::Inactive,
            inactive_days: Some(0),
            ..List::default()
        }
    )
    .is_err());
    set_archived(&db, "session:one", true).unwrap();
    assert!(check(&family, preview).is_err());
    assert_eq!(list()["items"][0]["archived"], true);
    set_archived(&db, "session:one", false).unwrap();
    db.execute(
        "UPDATE session_catalog SET updated_at='unknown' WHERE session_id='session:member'",
        [],
    )
    .unwrap();
    assert_eq!(list()["total"], 0);
    db.execute(
        "UPDATE session_catalog SET updated_at=? WHERE session_id='session:member'",
        [crate::now_text()],
    )
    .unwrap();
    assert_eq!(list()["total"], 0);
    db.execute(
        "UPDATE session_catalog SET updated_at='10' WHERE session_id='session:member'",
        [],
    )
    .unwrap();
    journal.execute("INSERT INTO session_events VALUES('session:member',2,'e3','run.started','run:one',NULL,'{}','12')",[]).unwrap();
    assert!(check(&family, preview).is_err());
    db.execute("UPDATE storage_session_stats SET through_sequence=2,last_event='12' WHERE session_id='session:member'",[]).unwrap();
    assert_eq!(list()["total"], 0);
    assert!(listing::family_active(&db, &journal, "session:one").unwrap());
    journal.execute("INSERT INTO session_events VALUES('session:member',3,'e4','run.settled','run:one',NULL,'{}','13')",[]).unwrap();
    assert_eq!(
        list()["total"],
        0,
        "the latest journal sequence supersedes stale statistics"
    );
    db.execute("UPDATE storage_session_stats SET through_sequence=3,last_event='13' WHERE session_id='session:member'",[]).unwrap();
    assert!(
        check(&family, preview).is_err(),
        "even a now-settled run changed this review"
    );
    let changed = list();
    assert_eq!(changed["total"], 1);
    let next = changed["items"][0]["inactivePreview"].as_str().unwrap();
    check(&family, next).unwrap();
    db.execute("INSERT INTO session_family_cleanup(session_id,root_session_id,ordinal,attachment_root,output_root)
        VALUES('session:member','session:one',1,'unused','unused')",[]).unwrap();
    assert_eq!(list()["total"], 0);
    assert!(check(&family, next).is_err());
}

#[test]
fn inactive_review_pins_legacy_roots_and_absences_for_every_member_without_adopting_them() {
    let (root, path, db) = fixture();
    let runtime = root.path().canonicalize().unwrap();
    let journal = session_journal();
    let work = runtime.join("session-workdirs/workspace-sample");
    fs::create_dir_all(&work).unwrap();
    db.execute_batch("INSERT INTO session_catalog(session_id,title,workspace_bindings_json,created_at,updated_at)
        VALUES('session:member','Agent','[]','10','10');
        INSERT INTO storage_session_stats VALUES('session:one',1,'10',NULL,0,0,0,0),
          ('session:member',1,'10','session:one',0,0,0,0);").unwrap();
    db.execute(
        "INSERT INTO workspaces VALUES('workspace:sample','Sample',?,'session:member','10')",
        params![work.to_string_lossy()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO session_workdirs VALUES('workspace:sample')",
        [],
    )
    .unwrap();
    journal.execute_batch("INSERT INTO sessions VALUES('session:one','Main',NULL,'10'),('session:member','Agent',NULL,'10');
        INSERT INTO session_events VALUES('session:one',1,'e1','session.created',NULL,NULL,'{}','10'),
          ('session:member',1,'e2','session.created',NULL,NULL,'{}','10');").unwrap();
    let family = HashSet::from(["session:one".to_owned(), "session:member".to_owned()]);
    let read = readonly(&path).unwrap();
    let preview = || {
        let page = listing::page(
            &read,
            &journal,
            List {
                filter: Filter::Inactive,
                ..List::default()
            },
        )
        .unwrap();
        assert_eq!(page["total"], 1);
        page["items"][0]["inactivePreview"]
            .as_str()
            .map(str::to_owned)
    };
    let verify = |token: &str| listing::verify(&db, &journal, "session:one", &family, token);
    let original = preview().unwrap();
    let checked = verify(&original).unwrap();
    assert_eq!(checked.len(), 7);
    assert!(checked[&work].1.is_some());
    assert_eq!(checked.values().filter(|(_, k)| k.is_none()).count(), 6);
    let old = runtime.join("old");
    fs::rename(&work, &old).unwrap();
    assert!(verify(&original).is_err(), "legacy workdir disappeared");
    fs::create_dir(&work).unwrap();
    assert!(verify(&original).is_err(), "legacy workdir was replaced");
    let replacement = preview().unwrap();
    verify(&replacement).unwrap();
    let new_root = crate::external_agent::session_home_path(&runtime, "session:member");
    fs::create_dir_all(&new_root).unwrap();
    assert!(
        verify(&replacement).is_err(),
        "previously absent private root appeared"
    );
    let now = preview().unwrap();
    verify(&now).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM storage_private_roots", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    #[cfg(unix)]
    {
        let linked = crate::conversation_api::session_attachment_root(
            &runtime.join("attachments"),
            "session:one",
        );
        fs::create_dir_all(linked.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&old, &linked).unwrap();
        assert!(preview().is_none());
        assert!(verify(&now).is_err());
        fs::remove_file(&linked).unwrap();
    }
    db.execute(
        "INSERT INTO storage_private_roots VALUES('session:member','external',?,NULL)",
        params![new_root.to_string_lossy()],
    )
    .unwrap();
    assert!(
        preview().is_none(),
        "interrupted creation cannot be authorized"
    );
    assert!(verify(&now).is_err());
}

#[test]
fn lightweight_management_needs_no_scan_and_never_overwrites_measured_bytes() {
    let (_dir, path, db) = fixture();
    let journal = session_journal();
    db.execute_batch("INSERT INTO session_catalog(session_id,title,workspace_bindings_json,created_at,updated_at)
      VALUES('session:member','Member','[]','10','10'),('session:archived','Archived','[]','10','10'),
        ('session:deleted','Pending','[]','10','10');
      INSERT INTO session_archives VALUES('session:archived','11');
      INSERT INTO storage_session_stats VALUES('session:one',1,'10',NULL,0,0,123,4);
      INSERT INTO session_family_cleanup(session_id,root_session_id,ordinal,attachment_root,output_root)
        VALUES('session:deleted','session:deleted',0,'unused','unused');").unwrap();
    journal.execute_batch("INSERT INTO sessions VALUES('session:one','Main',NULL,'10'),('session:member','Member',NULL,'10'),
      ('session:archived','Archived',NULL,'10');
      INSERT INTO session_events VALUES('session:one',1,'e1','session.created',NULL,NULL,'{}','10'),
        ('session:member',1,'e2','session.created',NULL,NULL,'{\"agentContext\":{\"ownerSessionId\":\"session:one\"}}','11'),
        ('session:member',2,'e3','run.started','run:test',NULL,'{}','15'),
        ('session:archived',1,'e4','session.created',NULL,NULL,'{}','13');").unwrap();
    let catalog = || readonly(&path).unwrap();
    let overview = statistics::light_overview(&catalog(), &journal).unwrap();
    assert_eq!(
        overview,
        json!({"sessions":2,"archived":1,"branches":0,"pending":1})
    );
    let light = |filter| {
        statistics::page(
            &catalog(),
            &journal,
            List {
                light: true,
                filter,
                ..List::default()
            },
        )
    };
    let page = light(Filter::All).unwrap();
    assert_eq!(page["total"], 3);
    assert_eq!(page["items"][0]["id"], "session:one");
    assert_eq!(page["items"][0]["touched"], 15);
    assert_eq!(page["items"][0]["agents"], 1);
    assert_eq!(page["items"][0]["active"], true);
    assert_eq!(light(Filter::Archived).unwrap()["total"], 1);
    assert_eq!(
        light(Filter::Pending).unwrap()["items"][0]["id"],
        "session:deleted"
    );
    assert!(light(Filter::Inactive).is_err());
    assert_eq!(
        db.query_row(
            "SELECT sum(private_bytes) FROM storage_session_stats",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        123
    );
}
