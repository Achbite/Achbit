-- The catalog, never a provider argument, owns discovery policy.
CREATE TABLE IF NOT EXISTS history_disabled_sessions (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES session_catalog(session_id) ON DELETE CASCADE
) STRICT;
CREATE TABLE IF NOT EXISTS history_preferences (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    enabled INTEGER NOT NULL CHECK(enabled IN (0, 1))
) STRICT;
INSERT OR IGNORE INTO history_preferences(singleton, enabled) VALUES (1, 1);
