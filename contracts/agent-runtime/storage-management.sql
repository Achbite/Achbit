-- Local presentation and derived statistics. The journal and existing cleanup
-- receipts remain authoritative. An archive never transfers directory ownership.
CREATE TABLE IF NOT EXISTS session_archives (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES session_catalog(session_id) ON DELETE CASCADE,
    archived_at TEXT NOT NULL
) STRICT;

-- Reserve a private directory before materializing it. A NULL identity is an
-- unfinished creation, never permission to remove whatever appears in its place.
CREATE TABLE IF NOT EXISTS storage_private_roots (
    session_id TEXT NOT NULL REFERENCES session_catalog(session_id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    path TEXT NOT NULL UNIQUE,
    file_key TEXT,
    PRIMARY KEY(session_id,kind,path)
) STRICT;

CREATE TABLE IF NOT EXISTS storage_session_stats (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES session_catalog(session_id) ON DELETE CASCADE,
    through_sequence INTEGER NOT NULL,
    last_event TEXT NOT NULL,
    owner_id TEXT,
    messages INTEGER NOT NULL,
    runs INTEGER NOT NULL,
    private_bytes INTEGER NOT NULL,
    shared_bytes INTEGER NOT NULL
) STRICT;

-- Only a catalogued cache generation that has first been moved aside can be
-- released. Future runs always see a fresh generation of the cache.
CREATE TABLE IF NOT EXISTS storage_cache_cleanup (
    name TEXT PRIMARY KEY NOT NULL,
    original TEXT NOT NULL,
    file_key TEXT NOT NULL,
    path TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS storage_owner_idx ON storage_session_stats(owner_id);

-- The cache is writable by Shell processes. Keep ownership evidence outside it.
CREATE TABLE IF NOT EXISTS storage_cache_roots (
    package TEXT PRIMARY KEY NOT NULL,
    file_key TEXT
) STRICT;
