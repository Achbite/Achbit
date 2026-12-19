-- Host-owned deletion intent. Keep the entire family and its private roots
-- until all filesystem cleanup and catalog deletion have completed.
CREATE TABLE IF NOT EXISTS session_family_cleanup (
    session_id TEXT PRIMARY KEY NOT NULL,
    root_session_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    workdir TEXT,
    attachment_root TEXT NOT NULL,
    output_root TEXT NOT NULL,
    UNIQUE (root_session_id, ordinal)
) STRICT;

-- A missing key means the directory did not exist at admission. Pre-identity
-- intents have no rows here and never authorize deletion of an existing tree.
CREATE TABLE IF NOT EXISTS session_cleanup_directory_identity (
    session_id TEXT NOT NULL REFERENCES session_family_cleanup(session_id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    file_key TEXT,
    PRIMARY KEY(session_id, path)
) STRICT;

-- Sidebar acceptance and any later failure share the deletion manifest's lifetime.
CREATE TABLE IF NOT EXISTS session_background_cleanup (
    root_session_id TEXT PRIMARY KEY NOT NULL REFERENCES session_family_cleanup(session_id) ON DELETE CASCADE,
    failure TEXT
) STRICT;
