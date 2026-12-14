-- Only an explicit user choice can arm the worker. An epoch invalidates in-flight work.
CREATE TABLE IF NOT EXISTS task_note_policy (
  singleton INTEGER PRIMARY KEY CHECK(singleton=1),
  enabled INTEGER NOT NULL DEFAULT 0 CHECK(enabled IN (0,1)),
  selection TEXT CHECK(selection IS NULL OR json_valid(selection)),
  epoch INTEGER NOT NULL DEFAULT 0,
  paused TEXT
) STRICT;
INSERT OR IGNORE INTO task_note_policy(singleton) VALUES(1);
CREATE TABLE IF NOT EXISTS task_notes (
  session_id TEXT NOT NULL REFERENCES session_catalog(session_id) ON DELETE CASCADE,
  run_id TEXT NOT NULL, message_id TEXT NOT NULL,
  first_seq INTEGER NOT NULL, last_seq INTEGER NOT NULL, created_at INTEGER NOT NULL,
  model TEXT NOT NULL, body TEXT,
  PRIMARY KEY(session_id, run_id)
) STRICT;
CREATE INDEX IF NOT EXISTS task_notes_recent ON task_notes(created_at DESC,session_id DESC,run_id DESC)
    WHERE body IS NOT NULL;
CREATE TRIGGER IF NOT EXISTS task_notes_opt_out AFTER INSERT ON history_disabled_sessions
BEGIN
  UPDATE task_note_policy SET epoch=epoch+1;
  DELETE FROM task_notes WHERE session_id=NEW.session_id;
END;
CREATE TRIGGER IF NOT EXISTS task_notes_moved AFTER UPDATE OF project_id ON session_catalog
WHEN NEW.project_id IS NOT OLD.project_id
BEGIN
  UPDATE task_note_policy SET epoch=epoch+1;
  DELETE FROM task_notes WHERE session_id=NEW.session_id;
END;
CREATE TRIGGER IF NOT EXISTS task_notes_deleting AFTER INSERT ON session_family_cleanup
BEGIN
  UPDATE task_note_policy SET epoch=epoch+1;
  DELETE FROM task_notes WHERE session_id=NEW.session_id;
END;
CREATE TRIGGER IF NOT EXISTS task_notes_off AFTER UPDATE OF enabled ON history_preferences WHEN NEW.enabled=0
BEGIN
  UPDATE task_note_policy SET epoch=epoch+1;
  DELETE FROM task_notes;
END;
