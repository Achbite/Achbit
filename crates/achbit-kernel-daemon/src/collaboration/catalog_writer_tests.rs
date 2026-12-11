use super::*;
use crate::collaboration::{entities, tests::Store, transaction};
use rusqlite::Connection;

#[test]
fn catalog_writers_are_shared_per_database_and_released() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog");
    let missing = lane(&path).unwrap();
    #[cfg(unix)]
    {
        let alias = dir.path().join("directory-alias");
        std::os::unix::fs::symlink(dir.path(), &alias).unwrap();
        assert!(Arc::ptr_eq(
            &missing,
            &lane(&alias.join("catalog")).unwrap()
        ));
    }
    std::fs::write(&path, b"").unwrap();
    assert!(Arc::ptr_eq(
        &missing,
        &lane(&dir.path().join("./catalog")).unwrap()
    ));
    assert!(!Arc::ptr_eq(
        &missing,
        &lane(&dir.path().join("another")).unwrap()
    ));
    #[cfg(unix)]
    {
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        assert!(Arc::ptr_eq(&missing, &lane(&alias).unwrap()));
    }
    let weak = Arc::downgrade(&missing);
    drop(missing);
    assert!(weak.upgrade().is_none());
    let _ = lane(&dir.path().join("another")).unwrap();
    assert!(!LANES.lock().contains_key(&path.canonicalize().unwrap()));
}

fn rows(db: &Connection) -> (bool, bool, bool) {
    db.query_row("SELECT EXISTS(SELECT 1 FROM collab_registry WHERE id='native'), EXISTS(SELECT 1 FROM collab_templates WHERE id='native-executor'), EXISTS(SELECT 1 FROM collab_template_removals WHERE id='native-executor')", [], |r| Ok((r.get(0)?, r.get(1)?,r.get(2)?))).unwrap()
}

#[test]
fn empty_and_partial_catalogs_bootstrap_once_and_respect_tombstones() {
    let s = Store::new();
    let count: i64 = Connection::open(&s.c)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name='collab_registry'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    let s = &s;
    let gate = std::sync::Barrier::new(6);
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                gate.wait();
                transaction(&s.c, &s.s, |tx| {
                    assert_eq!(rows(tx), (true, true, false));
                    Ok(())
                })
                .unwrap();
            });
        }
    });
    let db = Connection::open(&s.c).unwrap();
    db.execute_batch("DELETE FROM collab_registry WHERE id='native'; UPDATE collab_templates SET data='{}' WHERE id='native-executor';").unwrap();
    entities::seed(&db).unwrap();
    let preserved: String = db
        .query_row(
            "SELECT data FROM collab_templates WHERE id='native-executor'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(preserved, "{}");
    db.execute(
        "DELETE FROM collab_templates WHERE id='native-executor'",
        [],
    )
    .unwrap();
    entities::seed(&db).unwrap();
    assert_eq!(rows(&db), (true, true, false));
    db.execute_batch("DELETE FROM collab_templates WHERE id='native-executor'; INSERT INTO collab_template_removals VALUES('native-executor','req',2);").unwrap();
    let before = db.total_changes();
    let hold = Connection::open(&s.c).unwrap();
    hold.execute_batch("BEGIN IMMEDIATE").unwrap();
    db.busy_timeout(std::time::Duration::from_millis(100))
        .unwrap();
    entities::seed(&db).unwrap();
    entities::seed(&db).unwrap();
    assert_eq!(rows(&db), (true, false, true));
    assert_eq!(db.total_changes(), before);
    hold.execute_batch("ROLLBACK").unwrap();
    transaction(&s.c, &s.s, |tx| {
        assert_eq!(rows(tx), (true, false, true));
        Ok(())
    })
    .unwrap();
}

/// Once spawn_blocking has accepted a writer, dropping the waiting HTTP future
/// drops the JoinHandle, not the synchronous transaction. An unknown receipt
/// must be reconciled by request id; it does not authorize blind resubmission.
#[tokio::test]
async fn dropping_a_started_writer_observer_does_not_cancel_a_queued_commit() {
    use std::{
        sync::mpsc,
        time::{Duration, Instant},
    };
    let store = Arc::new(Store::new());
    let shared = lane(&store.c).unwrap();
    let block = shared.lock();
    let (done, receipt) = mpsc::channel();
    let worker = store.clone();
    let handle = tokio::task::spawn_blocking(move || {
        let result = transaction(&worker.c, &worker.s, |tx| {
            Ok(tx.execute("UPDATE collab_templates SET data=json_set(data, '$.queuedProof', 1) WHERE id='native-executor'", [])?)
        });
        done.send(result).unwrap();
    });
    let until = Instant::now() + Duration::from_secs(5);
    while Arc::strong_count(&shared) == 1 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        Arc::strong_count(&shared) > 1,
        "worker entered the same catalog lane"
    );
    assert!(matches!(receipt.try_recv(), Err(mpsc::TryRecvError::Empty)));
    drop(handle);
    drop(block);
    assert_eq!(
        receipt
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap(),
        1
    );
    let read = Connection::open(&store.c).unwrap();
    assert_eq!(
        read.query_row(
            "SELECT data ->> '$.queuedProof' FROM collab_templates WHERE id='native-executor'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}
