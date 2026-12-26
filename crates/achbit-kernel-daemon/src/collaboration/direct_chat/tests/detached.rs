use super::*;
use crate::conversation_catalog::ConversationCatalog;

#[test]
fn direct_chat_detached_history_survives_project_removal_and_recreation() {
    let f = Fixture::new("/bin/cat", &[]);
    let session = f.open();
    let detached = json!({"action":"direct.read","detached":true});
    let project = json!({"action":"direct.read","projectId":"p"});
    let active = f.run(project.clone()).unwrap().value;
    assert_eq!(active["sessions"][0]["detached"], false);
    assert_eq!(
        f.run(detached.clone()).unwrap().value["sessions"],
        json!([])
    );
    let db = Connection::open(&f.st.c).unwrap();
    let mut first = String::new();
    for i in 0..21 {
        let work = f
            .run(send(&session, &format!("input-{i}")))
            .unwrap()
            .start
            .unwrap();
        if i == 0 {
            first = work.lease.turn.clone();
        }
        settle(&db, &work.lease.turn, Ok(format!("answer-{i}")), true).unwrap();
    }
    let mut catalog = ConversationCatalog::load(&f.st.c).unwrap();
    let original = catalog.project("p").unwrap().clone();
    catalog.remove_project(&f.st.c, "p", "3", false).unwrap();
    assert_eq!(f.run(project.clone()).unwrap().value["sessions"], json!([]));
    let archived = f.run(detached.clone()).unwrap().value["sessions"].clone();
    assert_eq!(archived.as_array().unwrap().len(), 1);
    assert_eq!(archived[0]["sessionId"], session);
    assert_eq!(archived[0]["projectId"], "p");
    assert_eq!(archived[0]["detached"], true);
    assert_eq!(f.run(f.create()).unwrap().value, archived[0]);
    let recent = f.read(&session);
    assert_eq!(recent["detached"], true);
    assert_eq!(recent["projectId"], "p");
    assert_eq!(recent["hasEarlier"], true);
    let earlier = f
        .run(json!({
            "action":"direct.read","sessionId":session,"beforeTurnId":recent["turns"][0]["turnId"]
        }))
        .unwrap()
        .value;
    assert_eq!(earlier["hasEarlier"], false);
    assert_eq!(earlier["turns"][0]["answer"], "answer-0");
    assert_eq!(earlier["turns"][0]["turnId"], first);
    assert!(f.run(send(&session, "new")).is_err());

    // Even restoring the original ID, name and workspace cannot adopt a detached session.
    catalog
        .write_rows(&f.st.c, vec![], Some(original), None)
        .unwrap();
    let mut new = f.create();
    new["requestId"] = json!("new-conversation");
    let current = f.run(new).unwrap().value;
    assert_eq!(current["detached"], false);
    assert_ne!(current["sessionId"], session);
    assert_eq!(f.run(project).unwrap().value["sessions"], json!([current]));
    assert_eq!(f.run(detached).unwrap().value["sessions"], archived);
    assert!(f.run(send(&session, "new")).is_err());
    let retry = f.run(send(&session, "input-0")).unwrap();
    assert!(retry.start.is_none());
    assert_eq!(retry.value["turnId"], first);
    assert_eq!(retry.value["status"], "completed");
    let mut conflict = send(&session, "input-0");
    conflict["text"] = json!("different");
    assert!(f.run(conflict).is_err());
    assert!(!f.chats.active());
    assert!(f
        .run(send(&current["sessionId"], "new"))
        .unwrap()
        .start
        .is_some());
}

#[tokio::test]
async fn direct_chat_detached_stop_targets_only_the_original_running_turn() {
    let f = Fixture::new("/bin/cat", &[]);
    let session = f.open();
    let mut second = f.create();
    second["requestId"] = json!("second");
    let other = f.run(second).unwrap().value["sessionId"].clone();
    let running = f.run(send(&session, "first")).unwrap().start.unwrap();
    let peer = f.run(send(&other, "first")).unwrap().start.unwrap();
    let mut catalog = ConversationCatalog::load(&f.st.c).unwrap();
    catalog.remove_project(&f.st.c, "p", "3", true).unwrap();
    let stop = json!({
        "action":"direct.stop","sessionId":session,"turnId":running.lease.turn,"requestId":"stop"
    });
    let mut wrong = stop.clone();
    wrong["sessionId"] = other;
    assert!(f.run(wrong).is_err());
    assert!(!*running.lease.cancel.borrow());
    let accepted = f.request(stop.clone()).await;
    assert_eq!(accepted["status"], "stopping");
    assert_eq!(accepted["turnId"], running.lease.turn);
    assert!(*running.lease.cancel.borrow());
    assert!(!*peer.lease.cancel.borrow());
    let retry = f.run(stop.clone()).unwrap();
    assert!(retry.stop.is_none());
    assert_eq!(retry.value, accepted);
    let db = Connection::open(&f.st.c).unwrap();
    settle(
        &db,
        &running.lease.turn,
        Err("external_agent_cancelled".into()),
        true,
    )
    .unwrap();
    settle(&db, &peer.lease.turn, Ok("peer".into()), true).unwrap();
    drop((running, peer));
    assert_eq!(f.run(stop).unwrap().value["status"], "cancelled");
    let history = f.read(&session);
    assert_eq!(history["turns"][0]["status"], "cancelled");
    assert_eq!(history["turns"][0]["released"], true);
    assert_eq!(history["detached"], true);
}

#[test]
fn direct_chat_detached_listing_requires_an_explicit_user_request_and_no_other_target() {
    let f = Fixture::new("/bin/cat", &[]);
    let session = f.open();
    for invalid in [
        json!({"action":"direct.read","detached":false}),
        json!({"action":"direct.read","detached":"true"}),
        json!({"action":"direct.read","detached":null}),
        json!({"action":"direct.read","detached":true,"sessionId":session}),
        json!({"action":"direct.read","detached":true,"projectId":"p"}),
        json!({"action":"direct.read","detached":true,"beforeTurnId":"other"}),
        json!({"action":"direct.read","detached":true,"networkAccess":true}),
    ] {
        assert!(f.run(invalid).is_err());
    }
    let list = json!({"action":"direct.read","detached":true});
    assert!(transaction(&f.st.c, &f.st.s, |db| {
        dispatch_with_profiles(db, &list, true, Ok(&[]))
    })
    .is_err());
}
