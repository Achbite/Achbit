-- A branch owns its copied history. Its source is provenance, never a cascading owner.
CREATE TABLE IF NOT EXISTS session_branches (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES session_catalog(session_id) ON DELETE CASCADE,
    source_session_id TEXT NOT NULL CHECK(source_session_id <> session_id),
    source_message_id TEXT NOT NULL,
    source_sequence INTEGER NOT NULL CHECK(source_sequence > 1),
    lineage_json TEXT NOT NULL CHECK(json_valid(lineage_json) AND json_type(lineage_json) = 'array')
) STRICT;
CREATE INDEX IF NOT EXISTS session_branches_source_idx ON session_branches(source_session_id);
