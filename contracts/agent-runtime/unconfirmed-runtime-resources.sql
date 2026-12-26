-- Minimal ownership evidence at launch and after explicit archive deletion.
-- It cannot authorize execution, cancellation, signalling or a release receipt.
CREATE TABLE IF NOT EXISTS unconfirmed_runtime_resources (
    session_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    call_id TEXT NOT NULL,
    attempt_id TEXT NOT NULL,
    job_id TEXT NOT NULL,
    reason TEXT NOT NULL CHECK(reason IN (
        'workspace_shell_unconfirmed', 'process_unconfirmed',
        'attempt_unconfirmed', 'container_unconfirmed'
    )),
    PRIMARY KEY (session_id, run_id, call_id, attempt_id, job_id, reason)
) STRICT, WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS unconfirmed_resources_reason_idx
    ON unconfirmed_runtime_resources(reason);

-- Replace the launch intent atomically with the Kernel receipt. An active
-- receipt identifies its own job and still requires a matching terminal feed.
CREATE TRIGGER IF NOT EXISTS shell_execution_recorded
AFTER INSERT ON tool_records
WHEN NEW.operation IN ('bash','powershell') AND NEW.outcome <> 'denied'
BEGIN
    DELETE FROM unconfirmed_runtime_resources
    WHERE session_id = NEW.session_id AND run_id = NEW.run_id
      AND call_id = NEW.call_id AND attempt_id = NEW.attempt_id
      AND job_id = '' AND reason IN ('workspace_shell_unconfirmed','process_unconfirmed');
END;

-- A GitHub CLI may be running before the plugin can distinguish an actual
-- result from a login challenge. The latter has no record and is cleared by
-- its execution owner only after the plugin has exited.
CREATE TRIGGER IF NOT EXISTS github_execution_recorded
AFTER INSERT ON tool_records
WHEN NEW.operation GLOB 'github.?*' AND NEW.outcome <> 'denied'
BEGIN
    DELETE FROM unconfirmed_runtime_resources
    WHERE session_id = NEW.session_id AND run_id = NEW.run_id
      AND call_id = NEW.call_id AND attempt_id = NEW.attempt_id
      AND job_id = '' AND reason = 'process_unconfirmed';
END;
