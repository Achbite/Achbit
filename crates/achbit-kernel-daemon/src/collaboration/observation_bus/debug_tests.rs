use super::*;
use crate::conversation_catalog::{catalog_connection, ConversationCatalog};
use std::{collections::VecDeque, sync::Mutex};

fn fixture() -> (tempfile::TempDir, Journal, Route) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.sqlite3");
    ConversationCatalog::load(&path).unwrap();
    catalog_connection(&path).unwrap().execute(
        "INSERT INTO session_catalog(session_id,title,workspace_bindings_json,created_at,updated_at)
         VALUES('target','Test','[]','0','0')", []).unwrap();
    (
        dir,
        Journal {
            path,
            receiver: "receiver".into(),
        },
        Route {
            target: "target".into(),
            binding: "binding".into(),
            instance: "source".into(),
            session: "origin".into(),
            subscription: "subscription".into(),
            run: None,
            budget: 2048,
        },
    )
}

impl Source for VecDeque<Observation> {
    async fn receive(&mut self, _: &Route) -> Result<Observation, String> {
        self.pop_front().ok_or_else(|| "disconnected".to_owned())
    }
}

#[derive(Default)]
struct Mailbox {
    deliveries: Mutex<Vec<Value>>,
    fail: bool,
    busy: bool,
}
impl Inbox for &Mailbox {
    async fn deliver(&self, route: &Route, sequence: i64, text: &str) -> Result<Admission, String> {
        if self.busy {
            return Ok(Admission::Busy(Box::pin(std::future::pending())));
        }
        assert_eq!(route.target, "target");
        let body: Value = serde_json::from_str(text).unwrap();
        assert_eq!(body["sequence"], sequence);
        assert_eq!(body["sourceSessionId"], "origin");
        self.deliveries.lock().unwrap().push(body);
        if self.fail {
            Err("receipt_lost".into())
        } else {
            Ok(Admission::Accepted("target-run".into()))
        }
    }
}

fn result(sequence: i64) -> Observation {
    Observation::Batch {
        sequence,
        results: vec![json!({"text":"public"})],
        terminal: false,
    }
}

async fn run(frames: Vec<Observation>, mailbox: &Mailbox, cancel: bool) -> Value {
    let (_dir, journal, route) = fixture();
    journal.bind(route.clone()).await.unwrap();
    let (stop, revoke) = watch::channel(false);
    if cancel {
        stop.send_replace(true);
    }
    Bus {
        route: route.clone(),
        journal: journal.clone(),
    }
    .forward(VecDeque::from(frames), mailbox, revoke)
    .await
    .unwrap();
    journal.status(route.target, route.binding).await.unwrap()
}

#[tokio::test]
async fn only_new_nonempty_batches_reach_the_session() {
    let mailbox = Mailbox::default();
    let status = run(
        vec![
            Observation::KeepAlive,
            result(1),
            result(1),
            Observation::KeepAlive,
            Observation::Batch {
                sequence: 2,
                results: vec![],
                terminal: true,
            },
        ],
        &mailbox,
        false,
    )
    .await;
    assert_eq!(status["status"], "settled");
    assert_eq!(status["deliveries"], 1);
    assert_eq!(status["lastRunId"], "target-run");
    assert_eq!(status["lastAcknowledgedSequence"], 2);
    assert_eq!(mailbox.deliveries.lock().unwrap().len(), 1);
    assert!(!status.to_string().contains("public"));
}

#[tokio::test]
async fn interruption_reports_the_first_unconfirmed_position() {
    let mailbox = Mailbox::default();
    let gap = run(vec![result(1), result(4)], &mailbox, false).await;
    assert_eq!(
        gap["missingRange"],
        json!({"afterObservationSequence":1,"through":3})
    );
    assert_eq!(mailbox.deliveries.lock().unwrap().len(), 1);
    let disconnected = run(vec![result(1)], &mailbox, false).await;
    assert_eq!(
        disconnected["missingRange"],
        json!({"afterObservationSequence":1,"through":"unknown"})
    );
    let failed = run(
        vec![result(1), result(2)],
        &Mailbox {
            fail: true,
            ..Default::default()
        },
        false,
    )
    .await;
    assert_eq!(failed["reason"], "receipt_lost");
    assert_eq!(failed["lastAcknowledgedSequence"], 0);
    assert_eq!(failed["deliveries"], 0);
    let revoked = run(vec![result(1)], &mailbox, true).await;
    assert_eq!(revoked["status"], "revoked");
    assert_eq!(revoked["deliveries"], 0);
}

#[tokio::test]
async fn journal_belongs_to_target_and_cannot_resume_under_another_host() {
    let (_dir, mut journal, route) = fixture();
    let status =
        |journal: Journal| async move { journal.status("target".into(), "binding".into()).await };
    assert!(status(journal.clone()).await.is_err());
    journal.bind(route.clone()).await.unwrap();
    assert!(journal
        .bind(Route {
            binding: "other".into(),
            ..route.clone()
        })
        .await
        .is_err());
    assert!(journal
        .status("another".into(), route.binding.clone())
        .await
        .is_err());
    journal
        .ack(&route.binding, 1, Some("accepted".into()))
        .await
        .unwrap();
    assert!(journal.ack(&route.binding, 1, None).await.is_err());
    ConversationCatalog::load(&journal.path).unwrap();
    journal.receiver = "replacement".into();
    let stale = status(journal.clone()).await.unwrap();
    assert_eq!(stale["reason"], "receiver_restarted");
    assert_eq!(stale["lastAcknowledgedSequence"], 1);
    assert!(journal.ack(&route.binding, 2, None).await.is_err());
    catalog_connection(&journal.path)
        .unwrap()
        .execute("DELETE FROM session_catalog WHERE session_id='target'", [])
        .unwrap();
    assert!(status(journal.clone()).await.is_err());
}

#[tokio::test]
async fn stalled_target_does_not_hide_a_disconnect_or_overflow() {
    let mailbox = Mailbox {
        busy: true,
        ..Default::default()
    };
    let stopped = run(
        vec![result(1), Observation::KeepAlive, result(2)],
        &mailbox,
        false,
    )
    .await;
    assert_eq!(stopped["reason"], "disconnected");
    assert_eq!(stopped["lastAcknowledgedSequence"], 0);
    let frames = (1..=MAX_QUEUED_BATCHES as i64 + 2).map(result).collect();
    let full = run(frames, &mailbox, false).await;
    assert_eq!(full["reason"], "observation_queue_full");
    assert_eq!(full["lastAcknowledgedSequence"], 0);
    assert!(mailbox.deliveries.lock().unwrap().is_empty());
}
