-- External conversations share the Host catalog, but do not own an Agent Loop.
CREATE TABLE IF NOT EXISTS direct_chat_sessions (
    session_id TEXT PRIMARY KEY REFERENCES session_catalog(session_id) ON DELETE CASCADE,
    project TEXT NOT NULL,
    create_request TEXT NOT NULL,
    requested_title TEXT,
    registration TEXT NOT NULL,
    instance TEXT NOT NULL,
    revision INTEGER NOT NULL,
    member TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    workspace TEXT NOT NULL,
    UNIQUE(project, create_request)
) STRICT;

CREATE TABLE IF NOT EXISTS direct_chat_turns (
    sequence INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES direct_chat_sessions(session_id) ON DELETE CASCADE,
    turn_id TEXT NOT NULL UNIQUE,
    request TEXT NOT NULL,
    input TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('running','stopping','completed','cancelled','failed','unknown')),
    answer TEXT,
    error TEXT,
    released INTEGER,
    stop_request TEXT,
    UNIQUE(session_id, request),
    UNIQUE(session_id, stop_request)
) STRICT;
CREATE UNIQUE INDEX IF NOT EXISTS direct_chat_active ON direct_chat_turns(session_id)
    WHERE status IN ('running','stopping');
CREATE INDEX IF NOT EXISTS direct_chat_history ON direct_chat_turns(session_id, sequence);
