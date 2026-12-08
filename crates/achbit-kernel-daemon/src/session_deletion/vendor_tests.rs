use super::*;
use crate::session_deletion::{Member, private_root, remove_roots};
use std::{fs, future::ready};

struct Fixture {
    _dir: tempfile::TempDir,
    catalog: std::path::PathBuf,
    owner: std::path::PathBuf,
    neighbor: std::path::PathBuf,
    member: Member,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path();
        let catalog = runtime.join("catalog");
        let db = Connection::open(&catalog).unwrap();
        db.execute_batch(include_str!(
            "../../../../contracts/agent-runtime/catalog.sql"
        ))
        .unwrap();
        db.execute_batch(crate::session_deletion::SCHEMA).unwrap();
        db.execute_batch(include_str!(
            "../../../../contracts/agent-runtime/vendor-session-routes.sql"
        ))
        .unwrap();
        let owner = crate::external_agent::session_home_path(runtime, "a");
        let neighbor = crate::external_agent::session_home_path(runtime, "b");
        let member = Member {
            id: "a".into(),
            workdir: None,
            output: runtime.join("outputs/a"),
            attachment: runtime.join("attachments/a"),
        };
        for path in [&owner, &neighbor, &member.output, &member.attachment] {
            fs::create_dir_all(path).unwrap();
            fs::write(path.join("marker"), b"fixture").unwrap();
        }
        db.execute("INSERT INTO session_family_cleanup(session_id,root_session_id,ordinal,attachment_root,output_root) VALUES('a','a',0,?,?)",
            params![member.attachment.to_string_lossy(),member.output.to_string_lossy()]).unwrap();
        for root in [&owner, &member.output, &member.attachment] {
            let key = private_root::access(runtime, root, private_root::Action::Identify)
                .unwrap()
                .unwrap();
            db.execute(
                "INSERT INTO session_cleanup_directory_identity VALUES('a',?,?)",
                params![root.to_string_lossy(), key],
            )
            .unwrap();
        }
        for (scope, id, parent) in [
            ("a", "root", None),
            ("a", "child", Some("root")),
            ("a", "leaf", Some("child")),
            ("b", "root", None),
            ("b", "child", Some("root")),
        ] {
            db.execute("INSERT INTO collab_vendor_routes(scope,member,storage,driver,session,parent,project,task,attempt,executable)
                VALUES(?,'m','reg','codex',?,?,'p','task','attempt','unused')",params![scope,id,parent]).unwrap();
        }
        Self {
            _dir: dir,
            catalog,
            owner,
            neighbor,
            member,
        }
    }
    fn pending(&self, scope: &str) -> Vec<String> {
        let db = catalog_connection(&self.catalog).unwrap();
        let mut q=db.prepare("SELECT session FROM collab_vendor_routes WHERE scope=? AND state='owned' ORDER BY session").unwrap();
        q.query_map([scope], |r| r.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }
}

#[tokio::test]
async fn released_tree_skips_children_and_neighbors_and_physical_cleanup_is_idempotent() {
    let f = Fixture::new();
    let mut calls = Vec::new();
    drain(&f.catalog, "a", |r| {
        calls.push(r.thread.clone());
        ready(Ok(CodexDelete::DeletedTree))
    })
    .await
    .unwrap();
    assert_eq!(calls, ["root"]);
    assert!(f.pending("a").is_empty());
    assert_eq!(f.pending("b"), ["child", "root"]);
    assert!(
        drain(&f.catalog, "b", |_| async {
            panic!("unfenced neighbor must not launch")
        })
        .await
        .is_err()
    );
    drain(&f.catalog, "a", |_| async {
        panic!("retry must skip settled routes")
    })
    .await
    .unwrap();
    for _ in 0..2 {
        remove_roots(&f.catalog, &f.member).unwrap();
    }
    assert!(!f.owner.exists());
    assert_eq!(fs::read(f.neighbor.join("marker")).unwrap(), b"fixture");
}

#[tokio::test]
async fn root_absence_cannot_release_children_and_failed_child_can_retry() {
    let f = Fixture::new();
    let mut calls = Vec::new();
    let failure = drain(&f.catalog, "a", |r| {
        calls.push(r.thread.clone());
        ready(if r.thread == "root" {
            Ok(CodexDelete::AlreadyAbsent)
        } else {
            Err("simulated vendor failure".into())
        })
    })
    .await
    .unwrap_err();
    assert!(failure.contains("simulated vendor failure"));
    assert_eq!(calls, ["root", "child"]);
    assert_eq!(f.pending("a"), ["child", "leaf"]);
    assert!(f.owner.join("marker").is_file());
    calls.clear();
    drain(&f.catalog, "a", |r| {
        calls.push(r.thread.clone());
        ready(Ok(CodexDelete::DeletedTree))
    })
    .await
    .unwrap();
    assert_eq!(calls, ["child"]);
    assert!(f.pending("a").is_empty());
    assert_eq!(f.pending("b"), ["child", "root"]);
}

#[cfg(all(windows, feature = "debug-control"))]
#[test]
fn replacing_the_recorded_profile_owner_never_authorizes_release() {
    let f = Fixture::new();
    let create_profile = || {
        let base = f.owner.join("member/reg/.codex");
        fs::create_dir_all(&base).unwrap();
        base.canonicalize().unwrap()
    };
    let profile = create_profile();
    drop(crate::session_deletion::pin_cleanup_profile(&f.catalog, "a", &profile).unwrap());
    fs::rename(&f.owner, f.owner.with_file_name("old")).unwrap();
    let changed = create_profile();
    assert_eq!(
        crate::session_deletion::pin_cleanup_profile(&f.catalog, "a", &changed).unwrap_err(),
        "external_cleanup_owner_changed"
    );
    assert!(
        crate::session_deletion::pin_cleanup_profile(
            &f.catalog,
            "a",
            &f.neighbor.canonicalize().unwrap()
        )
        .is_err()
    );
}
