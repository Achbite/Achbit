//! UTF-8 stdout is the result only after EOF and a successful process exit.
use super::{Process, Run, MAX_LINE};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStdin, ChildStdout};

pub(super) async fn execute(
    owner: &mut Process,
    r: &mut Run<'_>,
    output: ChildStdout,
    mut input: ChildStdin,
) -> Result<String, String> {
    let child = &mut owner
        .owned
        .as_mut()
        .ok_or("external_agent_not_running")?
        .child;
    let mut exited = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::child())
        .map_err(|e| e.to_string())?;
    let agy = r.job.transport == "antigravity-headless";
    let inbox = (agy && r.job.owner_session.is_some()).then(|| super::inbox::Inbox::new(r));
    let key = (
        r.job.owner_session.clone().unwrap_or_default(),
        r.job.attempt_id.clone(),
    );
    let operation = async {
        let write = async {
            let payload = if agy {
                format!(
                    "{}\n",
                    serde_json::json!({"event":"user","message":{"content":r.job.prompt}})
                )
            } else {
                r.job.prompt.clone()
            };
            input
                .write_all(payload.as_bytes())
                .await
                .map_err(|e| format!("oneshot_stdin: {e}"))?;
            drop(input);
            Ok::<_, String>(())
        };
        let collect = async {
            if agy {
                return super::antigravity::read(output, key, inbox).await;
            }
            let mut bytes = Vec::new();
            output
                .take((MAX_LINE + 1) as u64)
                .read_to_end(&mut bytes)
                .await
                .map_err(|e| format!("oneshot_stdout: {e}"))?;
            if bytes.len() > MAX_LINE {
                return Err("oneshot_output_too_large".into());
            }
            String::from_utf8(bytes).map_err(|_| "oneshot_invalid_utf8".to_string())
        };
        let wait = async {
            loop {
                if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                    return if status.success() {
                        Ok(())
                    } else {
                        Err(format!("oneshot_nonzero_exit: {status}"))
                    };
                }
                exited.recv().await.ok_or("oneshot_exit_watch_closed")?;
            }
        };
        let (_, result, _) = tokio::try_join!(write, collect, wait)?;
        if result.trim().is_empty() {
            return Err("oneshot_empty_delivery".into());
        }
        Ok(result)
    };
    tokio::select! {
        result=operation=>result,
        _=r.cancel.wait_for(|v|*v)=>Err("external_agent_cancelled".into()),
        _=tokio::time::sleep(Duration::from_millis(r.job.timeout_ms))=>Err("oneshot_timeout".into())
    }
}
