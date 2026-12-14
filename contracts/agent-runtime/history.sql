-- Disposable projection. The original text stays in the journal and owned paste snapshots.
-- Partial index keeps edit checks proportional to the number of edits, including
-- the common case of a large chat with no edits. No payload text is duplicated.
CREATE INDEX IF NOT EXISTS history_edits ON session_events(session_id,sequence)
    WHERE event_type='conversation.revised';
CREATE INDEX IF NOT EXISTS history_dispatch ON session_events(session_id,sequence)
    WHERE event_type='run.started' AND json_extract(payload_json,'$.runtimeSnapshot.projectAssignment') IS NOT NULL;
CREATE VIRTUAL TABLE IF NOT EXISTS history_user_fts USING fts5(
    tokens, content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 0'
);
CREATE TABLE IF NOT EXISTS history_locations (
    id INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL,
    message_id TEXT NOT NULL,
    run_id TEXT,
    occurred_at TEXT NOT NULL,
    origin TEXT NOT NULL,
    UNIQUE(session_id,sequence)
) STRICT;
CREATE INDEX IF NOT EXISTS history_message ON history_locations(session_id,message_id);
CREATE INDEX IF NOT EXISTS history_origin ON history_locations(origin);
CREATE INDEX IF NOT EXISTS history_run ON history_locations(session_id,run_id);
CREATE TRIGGER IF NOT EXISTS history_remove_tokens AFTER DELETE ON history_locations
BEGIN
    DELETE FROM history_user_fts WHERE rowid=OLD.id;
END;
-- A cursor is dirtied in the same transaction as the authoritative event. A crash
-- before the background index commit leaves the old position available for replay.
CREATE TABLE IF NOT EXISTS history_runs (
    session_id TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
    run_id TEXT NOT NULL,
    first_sequence INTEGER NOT NULL,
    profile_id TEXT,
    failed INTEGER NOT NULL DEFAULT 0,
    outcome TEXT,
    PRIMARY KEY(session_id,run_id)
) STRICT;
CREATE TABLE IF NOT EXISTS history_cursor (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
    through_sequence INTEGER NOT NULL DEFAULT 0,
    latest INTEGER NOT NULL,
    generation INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX IF NOT EXISTS history_pending ON history_cursor(session_id)
    WHERE through_sequence < latest;
CREATE TRIGGER IF NOT EXISTS history_enqueue AFTER INSERT ON session_events
WHEN NEW.event_type IN ('message.committed','run.started','conversation.revised',
    'run.failure.recorded','run.runtime.release_failed','run.settled','tool.completed',
    'tool.input-rejected','tool.not-executed','tool.interrupted','session.plugins.failed',
    'session.control.rejected','approval.resolved','provider.attempt.updated')
BEGIN
    INSERT INTO history_cursor(session_id, latest) VALUES(NEW.session_id,NEW.sequence)
    ON CONFLICT(session_id) DO UPDATE SET latest=excluded.latest;
END;
CREATE TRIGGER IF NOT EXISTS history_revision AFTER INSERT ON session_events
WHEN NEW.event_type='conversation.revised'
BEGIN
    DELETE FROM history_runs WHERE session_id=NEW.session_id
        AND first_sequence BETWEEN json_extract(NEW.payload_json,'$.fromSequence')
                               AND json_extract(NEW.payload_json,'$.throughSequence');
    DELETE FROM history_locations WHERE session_id=NEW.session_id
        AND sequence BETWEEN json_extract(NEW.payload_json,'$.fromSequence')
                         AND json_extract(NEW.payload_json,'$.throughSequence');
END;
INSERT OR IGNORE INTO history_cursor(session_id,latest)
    SELECT session_id,COALESCE((SELECT max(e.sequence) FROM session_events e WHERE e.session_id=s.session_id),0)
    FROM sessions s;
