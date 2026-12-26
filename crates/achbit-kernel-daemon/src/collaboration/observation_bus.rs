//! Directed delivery from an explicitly bound observer to one Session.
//! Transport owns subscription lifetime. This bus owns routing and acknowledgement.
mod journal;

use serde_json::{json, Value};
use std::{collections::VecDeque, future::Future, pin::Pin};
use tokio::sync::watch;

#[derive(Clone)]
pub(crate) struct Route {
    pub binding: String,
    pub target: String,
    pub instance: String,
    pub session: String,
    pub run: Option<String>,
    pub subscription: String,
    pub budget: u64,
}

pub(crate) enum Observation {
    KeepAlive,
    Batch {
        sequence: i64,
        // Only public results are forwarded. Metadata-only batches advance the
        // subscription cursor without creating a model request.
        results: Vec<Value>,
        terminal: bool,
    },
}

pub(crate) trait Source {
    fn receive(
        &mut self,
        route: &Route,
    ) -> impl Future<Output = Result<Observation, String>> + Send;
}

type Wake = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

pub(crate) enum Admission {
    Accepted(String),
    Busy(Wake),
}

pub(crate) trait Inbox {
    /// A successful result identifies the run whose journal accepted this delivery.
    fn deliver(
        &self,
        route: &Route,
        sequence: i64,
        text: &str,
    ) -> impl Future<Output = Result<Admission, String>> + Send;
}

pub(crate) use journal::Journal;

// Batches are budgeted at the source. Overflow never skips a sequence.
const MAX_QUEUED_BATCHES: usize = 32;

pub(crate) struct Bus {
    pub route: Route,
    pub journal: Journal,
}

impl Bus {
    pub async fn forward(
        self,
        mut source: impl Source,
        inbox: impl Inbox,
        mut revoke: watch::Receiver<bool>,
    ) -> Result<(), String> {
        let route = &self.route;
        let mut acknowledged = 0;
        let mut missing_through = None;
        let mut queue = Backlog::default();
        let outcome = 'route: loop {
            if *revoke.borrow() {
                break Ok("revoked");
            }
            let observation = match queue.frames.pop_front() {
                Some(frame) => Ok(frame),
                None => tokio::select! {
                    biased;
                    _ = revoke.changed() => break Ok("revoked"),
                    result = source.receive(route) => result,
                },
            };
            let (sequence, results, terminal) = match observation {
                Err(reason) => break Err(reason),
                Ok(Observation::KeepAlive) => continue,
                Ok(Observation::Batch {
                    sequence,
                    results,
                    terminal,
                }) => (sequence, results, terminal),
            };
            if sequence <= acknowledged {
                continue;
            }
            if sequence != acknowledged + 1 {
                missing_through = Some(sequence - 1);
                break Err("observation_sequence_gap".to_string());
            }
            let run = if results.is_empty() {
                None
            } else {
                let text = json!({
                    "sourceInstanceId":route.instance, "sourceSessionId":route.session,
                    "sourceRunId":route.run, "subscriptionId":route.subscription,
                    "sequence":sequence, "items":results
                })
                .to_string();
                queue.ended |= terminal;
                loop {
                    if *revoke.borrow() {
                        break 'route Ok("revoked");
                    }
                    // An admission may already be durable. Always wait for its
                    // receipt before applying a concurrent revocation.
                    let wake = match inbox.deliver(route, sequence, &text).await {
                        Ok(Admission::Accepted(run)) => break Some(run),
                        Ok(Admission::Busy(wake)) => wake,
                        Err(reason) => break 'route Err(reason),
                    };
                    tokio::select! {
                        biased;
                        _ = revoke.changed() => break 'route Ok("revoked"),
                        resumed = queue.wait(&mut source, route, wake) => {
                            if let Err(reason) = resumed { break 'route Err(reason); }
                        }
                    }
                }
            };
            // Never advance past an unconfirmed delivery, including a lost IPC reply.
            if let Err(reason) = self.journal.ack(&route.binding, sequence, run).await {
                break Err(reason);
            }
            acknowledged = sequence;
            if terminal {
                break Ok("settled");
            }
        };
        self.journal
            .finish(&route.binding, outcome, missing_through)
            .await
    }
}

// While a Session waits for approval, continue detecting source disconnects.
// A terminal frame ends transport, but queued results still need receipts.
#[derive(Default)]
struct Backlog {
    frames: VecDeque<Observation>,
    ended: bool,
}

impl Backlog {
    async fn wait(
        &mut self,
        source: &mut impl Source,
        route: &Route,
        mut wake: Wake,
    ) -> Result<(), String> {
        loop {
            let frame = tokio::select! {
                ready = &mut wake => return ready,
                frame = source.receive(route), if !self.ended => frame?,
            };
            if let Observation::Batch { terminal, .. } = frame {
                if self.frames.len() == MAX_QUEUED_BATCHES {
                    return Err("observation_queue_full".into());
                }
                self.ended = terminal;
                self.frames.push_back(frame);
            }
        }
    }
}

#[cfg(test)]
mod debug_tests;
