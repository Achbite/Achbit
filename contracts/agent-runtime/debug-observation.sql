-- Installed lazily by the receiving Debug Host. The Session journal owns
-- accepted content. This cursor contains neither payloads nor controller secrets.
CREATE TABLE IF NOT EXISTS collab_observation_routes (
    binding TEXT PRIMARY KEY NOT NULL,
    receiver TEXT NOT NULL,
    target TEXT NOT NULL REFERENCES session_catalog(session_id) ON DELETE CASCADE,
    source_instance TEXT NOT NULL,
    source_session TEXT NOT NULL,
    source_run TEXT,
    subscription TEXT NOT NULL,
    budget INTEGER NOT NULL CHECK(budget BETWEEN 512 AND 32768),
    acknowledged INTEGER NOT NULL DEFAULT 0 CHECK(acknowledged >= 0),
    deliveries INTEGER NOT NULL DEFAULT 0 CHECK(deliveries BETWEEN 0 AND acknowledged),
    last_run TEXT,
    status TEXT NOT NULL DEFAULT 'active' CHECK(status IN ('active','settled','revoked','interrupted')),
    reason TEXT,
    missing_through INTEGER CHECK(missing_through > acknowledged)
) STRICT;
CREATE UNIQUE INDEX IF NOT EXISTS collab_observation_active
    ON collab_observation_routes(target,source_instance,source_session) WHERE status='active';
