-- Transient Kernel evidence, separate from immutable ToolRecords. Only the
-- single registered worker may claim an attempt and publish its final result.
CREATE TABLE IF NOT EXISTS windows_workspace_owners (
    ticket TEXT PRIMARY KEY,
    host_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    call_id TEXT NOT NULL,
    attempt_id TEXT NOT NULL,
    job_id TEXT NOT NULL,
    backend TEXT NOT NULL CHECK (backend IN ('windows-lpac','windows-mxc')),
    request_digest BLOB NOT NULL,
    phase TEXT NOT NULL CHECK (phase IN ('issued','running','finished')),
    result_json TEXT,
    finished_at TEXT,
    UNIQUE(session_id,run_id,call_id,attempt_id,job_id)
);
CREATE TRIGGER IF NOT EXISTS remove_windows_workspace_owner
AFTER DELETE ON tool_records BEGIN
    DELETE FROM windows_workspace_owners
    WHERE session_id=OLD.session_id AND run_id=OLD.run_id
      AND call_id=OLD.call_id AND attempt_id=OLD.attempt_id;
END;
