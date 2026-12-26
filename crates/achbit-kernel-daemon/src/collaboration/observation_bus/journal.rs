use super::Route;
use crate::collaboration::{catalog_writer, Failure, R};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::PathBuf;

const SCHEMA: &str = include_str!("../../../../../contracts/agent-runtime/debug-observation.sql");

#[derive(Clone)]
pub(crate) struct Journal {
    pub path: PathBuf,
    pub receiver: String,
}

impl Journal {
    async fn access<T: Send + 'static>(
        &self,
        write: impl FnOnce(&Connection, &str) -> R<T> + Send + 'static,
    ) -> Result<T, String> {
        let Self { path, receiver } = self.clone();
        tokio::task::spawn_blocking(move || -> R<T> {
            let lane = catalog_writer::lane(&path)?;
            let _turn = lane.lock();
            let db = crate::conversation_catalog::catalog_connection(&path).map_err(Failure)?;
            write(&db, &receiver)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.0)
    }

    pub async fn bind(&self, route: Route) -> Result<(), String> {
        self.access(move |db,receiver| {
            db.execute_batch(SCHEMA)?;
            let tx = db.unchecked_transaction()?;
            // A new Host has no authority to resume an old live subscription.
            tx.execute("UPDATE collab_observation_routes SET status='interrupted',reason='receiver_restarted'
                WHERE status='active' AND receiver<>?",[receiver])?;
            tx.execute("INSERT INTO collab_observation_routes
                (binding,receiver,target,source_instance,source_session,source_run,subscription,budget) VALUES(?,?,?,?,?,?,?,?)",
                params![route.binding,receiver,route.target,route.instance,route.session,route.run,route.subscription,route.budget as i64])?;
            tx.commit()?;
            Ok(())
        }).await
    }

    pub(super) async fn ack(
        &self,
        binding: &str,
        seq: i64,
        run: Option<String>,
    ) -> Result<(), String> {
        let id = binding.to_owned();
        self.access(move |db, receiver| {
            let changed = db.execute(
                "UPDATE collab_observation_routes SET acknowledged=?1,
                deliveries=deliveries+(?2 IS NOT NULL),last_run=COALESCE(?2,last_run)
                WHERE binding=?3 AND receiver=?4 AND status='active' AND acknowledged=?1-1",
                params![seq, run, id, receiver],
            )?;
            if changed != 1 {
                return Err(Failure("observation_cursor_changed".into()));
            }
            Ok(())
        })
        .await
    }

    pub(super) async fn finish(
        &self,
        binding: &str,
        outcome: Result<&'static str, String>,
        through: Option<i64>,
    ) -> Result<(), String> {
        let id = binding.to_owned();
        let (state, reason) = match outcome {
            Ok(state) => (state, None),
            Err(reason) => ("interrupted", Some(reason)),
        };
        self.access(move |db, receiver| {
            db.execute(
                "UPDATE collab_observation_routes SET status=?,reason=?,missing_through=?
                WHERE binding=? AND receiver=? AND status='active'",
                params![state, reason, through, id, receiver],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn status(&self, target: String, binding: String) -> Result<Value, String> {
        self.access(move|db,receiver|{
            if !db.table_exists(None,"collab_observation_routes")? {
                return Err(Failure("observation_binding_not_found".into()));
            }
            db.execute("UPDATE collab_observation_routes SET status='interrupted',reason='receiver_restarted'
                WHERE binding=? AND target=? AND status='active' AND receiver<>?",params![binding,target,receiver])?;
            db.query_row("SELECT receiver, source_instance,source_session,source_run,subscription,budget,acknowledged,
                deliveries,last_run,status,reason,missing_through FROM collab_observation_routes WHERE binding=? AND target=?",
                params![binding,target], |row| {
                    let status:String=row.get(9)?;
                    let cursor:i64=row.get(6)?;
                    let mut result=json!({
                        "bindingId":binding,"sessionId":target,"instanceId":row.get::<_,String>(0)?,
                        "sourceInstanceId":row.get::<_,String>(1)?,"sourceSessionId":row.get::<_,String>(2)?,
                        "sourceRunId":row.get::<_,Option<String>>(3)?,"subscriptionId":row.get::<_,String>(4)?,
                        "inputBudgetTokens":row.get::<_,i64>(5)?,"lastAcknowledgedSequence":cursor,
                        "deliveries":row.get::<_,i64>(7)?,"lastRunId":row.get::<_,Option<String>>(8)?,
                        "status":status,"reason":row.get::<_,Option<String>>(10)?
                    });
                    if status=="interrupted" {
                        result["missingRange"]=json!({"afterObservationSequence":cursor,
                            "through":row.get::<_,Option<i64>>(11)?.map_or(json!("unknown"),|n|json!(n))});
                    }
                    Ok(result)
                }).optional()?.ok_or_else(||Failure("observation_binding_not_found".into()))
        }).await
    }
}
