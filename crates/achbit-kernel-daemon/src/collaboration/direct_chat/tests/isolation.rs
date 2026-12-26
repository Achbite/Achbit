use super::*;
use crate::conversation_catalog::ConversationCatalog;

#[test]
fn direct_chat_catalog_identity_cannot_be_reused_by_a_native_session() {
    let f = Fixture::new("/bin/cat", &[]);
    // The native catalog predates this direct conversation and never lists it.
    let mut catalog = ConversationCatalog::load(&f.st.c).unwrap();
    let session = f.open();
    let original = f.read(&session);
    assert!(catalog.session_id_taken(&f.st.c, "a").unwrap());
    assert!(catalog
        .session_id_taken(&f.st.c, session.as_str().unwrap())
        .unwrap());
    assert!(!catalog
        .session_id_taken(&f.st.c, "direct-original")
        .unwrap());
    let mut native = catalog.session("a").unwrap().clone();
    native.id = session.as_str().unwrap().into();
    native.title = "Unrelated chat".into();
    native.profile_id = Some("flash".into());
    assert!(catalog
        .write_rows(&f.st.c, vec![], None, Some(native))
        .is_err());
    assert!(catalog.session(session.as_str().unwrap()).is_none());
    assert_eq!(f.read(&session), original);
}

#[test]
fn direct_chat_rejects_native_member_binding_without_reserving_an_id_prefix() {
    let f = Fixture::new("/bin/cat", &[]);
    let direct = f.open();
    let mut catalog = ConversationCatalog::load(&f.st.c).unwrap();
    let mut native = catalog.session("a").unwrap().clone();
    native.id = "direct-original".into();
    catalog
        .write_rows(&f.st.c, vec![], None, Some(native.clone()))
        .unwrap();
    native.title = "Renamed".into();
    catalog
        .write_rows(&f.st.c, vec![], None, Some(native.clone()))
        .unwrap();
    f.st.save("ordinary", "native", None, Some(&native.id));
    assert!(f.st.rejected(json!({
        "action":"member.save", "projectId":"p", "expectedRevision":0,
        "entity":{"id":"incorrect","name":"Incorrect","registrationId":"native","sessionId":direct}
    })));
    let catalog = ConversationCatalog::load(&f.st.c).unwrap();
    assert_eq!(catalog.session(&native.id).unwrap().title, "Renamed");
    assert_eq!(f.read(&direct)["sessionId"], direct);
}

#[test]
fn direct_chat_identity_cannot_supply_a_team_scope() {
    let f = Fixture::new("/bin/cat", &[]);
    let session = f.open();
    let snapshot =
        |id: &str| json!({"action":"project.snapshot","projectId":"p","scopeSessionId":id});
    assert_eq!(f.st.run_command(snapshot("a"), false)["projectId"], "p");
    assert!(f.st.rejected(snapshot(session.as_str().unwrap())));
}

#[test]
fn direct_chat_identity_cannot_supply_a_model_context() {
    let f = Fixture::new("/bin/cat", &[]);
    let session = f.open();
    let context = |id: &str| {
        transaction(&f.st.c, &f.st.s, |db| {
            let request = json!({"action":"project.context","sessionId":id});
            dispatch_with_profiles(db, &request, true, Ok(&[]))
        })
    };
    assert_eq!(context("a").unwrap()["projectId"], "p");
    assert!(context(session.as_str().unwrap()).is_err());
}
