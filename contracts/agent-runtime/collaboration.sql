-- Companion tables in the Host-owned conversation catalog.
CREATE TABLE IF NOT EXISTS collab_migrations (
    id TEXT PRIMARY KEY NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS collab_registry (
    id TEXT PRIMARY KEY NOT NULL,
    data TEXT NOT NULL CHECK(json_valid(data))
) STRICT;
CREATE TABLE IF NOT EXISTS collab_members (
    project TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
    id TEXT NOT NULL, session TEXT, data TEXT NOT NULL CHECK(json_valid(data)),
    PRIMARY KEY(project,id), UNIQUE(project,session)
) STRICT;
CREATE TABLE IF NOT EXISTS collab_tasks (
    project TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
    id TEXT NOT NULL, member TEXT NOT NULL, status TEXT NOT NULL,
    data TEXT NOT NULL CHECK(json_valid(data)),
    PRIMARY KEY(project,id)
) STRICT;
CREATE TABLE IF NOT EXISTS collab_attempts (
    project TEXT NOT NULL, task TEXT NOT NULL, id TEXT NOT NULL, session TEXT, run TEXT,
    status TEXT NOT NULL, data TEXT NOT NULL CHECK(json_valid(data)),
    PRIMARY KEY(project,id),
    FOREIGN KEY(project,task) REFERENCES collab_tasks(project,id) ON DELETE CASCADE
) STRICT;
CREATE INDEX IF NOT EXISTS collab_attempt_run ON collab_attempts(project,session,run);
CREATE TABLE IF NOT EXISTS collab_events (
    project TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
    seq INTEGER NOT NULL, type TEXT NOT NULL, member TEXT, task TEXT, attempt TEXT,
    payload TEXT NOT NULL CHECK(json_valid(payload)), at TEXT NOT NULL,
    PRIMARY KEY(project,seq)
) STRICT;
-- Older Host versions stored CLI activity under a sequence in the project audit.
CREATE TABLE IF NOT EXISTS collab_attempt_activity (
    project TEXT NOT NULL, attempt TEXT NOT NULL, seq INTEGER NOT NULL,
    data TEXT NOT NULL CHECK(json_valid(data)),
    PRIMARY KEY(project,attempt,seq),
    FOREIGN KEY(project,attempt) REFERENCES collab_attempts(project,id) ON DELETE CASCADE,
    FOREIGN KEY(project,seq) REFERENCES collab_events(project,seq) ON DELETE CASCADE
) STRICT;
CREATE INDEX IF NOT EXISTS collab_evidence_activity_events
    ON collab_events(project,attempt,seq) WHERE type GLOB 'evidence.*';
-- The CLI attempt is its execution identity. Project membership and the original
-- chat follow its task. Its activity sequence is independent of the message bus.
CREATE TABLE IF NOT EXISTS collab_execution_activity (
    project TEXT NOT NULL, attempt TEXT NOT NULL, seq INTEGER NOT NULL,
    data TEXT NOT NULL CHECK(json_valid(data)), at TEXT NOT NULL,
    PRIMARY KEY(project,attempt,seq),
    FOREIGN KEY(project,attempt) REFERENCES collab_attempts(project,id) ON DELETE CASCADE
) STRICT;
CREATE INDEX IF NOT EXISTS collab_execution_tool_identity
    ON collab_execution_activity(project,attempt,json_extract(data,'$.itemId')) WHERE json_extract(data,'$.kind')='tool';
-- Normalized displayable tool content. A starting character offset is local to
-- one call/part; streamed output never advances the conversation bus.
CREATE TABLE IF NOT EXISTS collab_execution_tool_parts (
    project TEXT NOT NULL, attempt TEXT NOT NULL, item TEXT NOT NULL,
    part TEXT NOT NULL CHECK(part IN ('input','output')), start INTEGER NOT NULL,
    chars INTEGER NOT NULL, body TEXT NOT NULL,
    PRIMARY KEY(project,attempt,item,part,start),
    FOREIGN KEY(project,attempt) REFERENCES collab_attempts(project,id) ON DELETE CASCADE
) STRICT;
CREATE TABLE IF NOT EXISTS collab_receipts (
    project TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
    actor TEXT NOT NULL, request TEXT NOT NULL, body TEXT NOT NULL, response TEXT NOT NULL,
    PRIMARY KEY(project,actor,request)
) STRICT;
CREATE TABLE IF NOT EXISTS collab_deliveries (
    project TEXT NOT NULL, id TEXT NOT NULL, seq INTEGER NOT NULL,
    sender TEXT NOT NULL, recipient TEXT NOT NULL, ack INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(project,id), UNIQUE(project,seq,recipient),
    FOREIGN KEY(project,seq) REFERENCES collab_events(project,seq) ON DELETE CASCADE
) STRICT;
CREATE INDEX IF NOT EXISTS collab_inbox ON collab_deliveries(project,recipient,ack,seq);
CREATE TABLE IF NOT EXISTS collab_external_inputs (
    project TEXT NOT NULL, delivery TEXT NOT NULL, wake_task TEXT, attempt TEXT,
    state TEXT NOT NULL CHECK(state IN ('scheduled','offered','accepted','uncertain')),
    PRIMARY KEY(project,delivery),
    FOREIGN KEY(project,delivery) REFERENCES collab_deliveries(project,id) ON DELETE CASCADE
) STRICT;
CREATE TABLE IF NOT EXISTS collab_rules (
    project TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
    id TEXT NOT NULL, data TEXT NOT NULL CHECK(json_valid(data)), due INTEGER,
    PRIMARY KEY(project,id)
) STRICT;
CREATE TABLE IF NOT EXISTS collab_firings (
    project TEXT NOT NULL, rule TEXT NOT NULL, occurrence TEXT NOT NULL,
    PRIMARY KEY(project,rule,occurrence),
    FOREIGN KEY(project,rule) REFERENCES collab_rules(project,id) ON DELETE CASCADE
) STRICT;
CREATE TABLE IF NOT EXISTS collab_sources (
    project TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
    session TEXT NOT NULL, through INTEGER NOT NULL, PRIMARY KEY(project,session)
) STRICT;
CREATE TABLE IF NOT EXISTS collab_withdrawals (
    project TEXT NOT NULL, delivery TEXT NOT NULL, reason TEXT NOT NULL,
    PRIMARY KEY(project,delivery),
    FOREIGN KEY(project,delivery) REFERENCES collab_deliveries(project,id) ON DELETE CASCADE
) STRICT;
-- Reclassifying or deleting a chat releases its mandate at the same commit.
-- Moving it back later requires an explicit new project appointment.
CREATE TRIGGER IF NOT EXISTS collab_session_moved
AFTER UPDATE OF project_id ON session_catalog WHEN OLD.project_id IS NOT NEW.project_id
BEGIN
    INSERT OR IGNORE INTO collab_withdrawals
    SELECT d.project,d.id,'session_moved' FROM collab_deliveries d JOIN collab_members m
      ON m.project=d.project AND (m.id=d.sender OR m.id=d.recipient)
    WHERE m.project=OLD.project_id AND m.session=OLD.session_id AND d.ack=0;
    INSERT INTO collab_events(project,seq,type,member,payload,at)
    SELECT m.project,coalesce((SELECT max(e.seq) FROM collab_events e WHERE e.project=m.project),0)+1,
           'member.revoked',m.id,json_object('reason','session_moved'),strftime('%Y-%m-%dT%H:%M:%fZ','now')
    FROM collab_members m WHERE m.project=OLD.project_id AND m.session=OLD.session_id;
    UPDATE collab_members SET session=NULL,
        data=json_set(json_remove(data,'$.sessionId'),'$.enabled',json('false'),'$.revision',json_extract(data,'$.revision')+1)
    WHERE project=OLD.project_id AND session=OLD.session_id;
END;
CREATE TRIGGER IF NOT EXISTS collab_session_deleted AFTER DELETE ON session_catalog
BEGIN
    INSERT OR IGNORE INTO collab_withdrawals
    SELECT d.project,d.id,'session_deleted' FROM collab_deliveries d JOIN collab_members m
      ON m.project=d.project AND (m.id=d.sender OR m.id=d.recipient)
    WHERE m.project=OLD.project_id AND m.session=OLD.session_id AND d.ack=0;
    INSERT INTO collab_events(project,seq,type,member,payload,at)
    SELECT m.project,coalesce((SELECT max(e.seq) FROM collab_events e WHERE e.project=m.project),0)+1,
           'member.revoked',m.id,json_object('reason','session_deleted'),strftime('%Y-%m-%dT%H:%M:%fZ','now')
    FROM collab_members m WHERE m.project=OLD.project_id AND m.session=OLD.session_id;
    UPDATE collab_members SET session=NULL,
        data=json_set(json_remove(data,'$.sessionId'),'$.enabled',json('false'),'$.revision',json_extract(data,'$.revision')+1)
    WHERE project=OLD.project_id AND session=OLD.session_id;
END;
CREATE TABLE IF NOT EXISTS collab_waits (
    project TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
    member TEXT NOT NULL, session TEXT NOT NULL, run TEXT NOT NULL,
    request TEXT NOT NULL, reply_to TEXT NOT NULL,
    PRIMARY KEY(project,member,run,request)
) STRICT;
-- Release per-Session wait registrations and replay cursors in the same commit as the
-- Catalog deletion. The project retains the reason and the withdrawn delivery receipts.
CREATE TRIGGER IF NOT EXISTS collab_session_delete_dependencies AFTER DELETE ON session_catalog
BEGIN
    INSERT INTO collab_events(project,seq,type,member,payload,at)
    SELECT w.project,coalesce((SELECT max(seq) FROM collab_events WHERE project=w.project),0)
           + row_number() OVER (PARTITION BY w.project ORDER BY w.member,w.run,w.reply_to),
           'member.resumed',w.member,json_object('runId',w.run,'replyTo',w.reply_to,'reason','mandate_revoked'),
           strftime('%Y-%m-%dT%H:%M:%fZ','now')
    FROM (SELECT DISTINCT project,member,run,reply_to FROM collab_waits WHERE session=OLD.session_id) w;
    DELETE FROM collab_waits WHERE session=OLD.session_id;
    DELETE FROM collab_sources WHERE session=OLD.session_id;
END;
DROP INDEX IF EXISTS collab_unique_source_fact;
CREATE UNIQUE INDEX IF NOT EXISTS collab_unique_scoped_source_fact
    ON collab_events(project,coalesce(json_extract(payload,'$.scopeSessionId'),''),json_extract(payload,'$.source'),json_extract(payload,'$.sourceId'))
    WHERE type='source.received';
CREATE TABLE IF NOT EXISTS collab_templates (
    id TEXT PRIMARY KEY NOT NULL, data TEXT NOT NULL CHECK(json_valid(data))
) STRICT;
CREATE TABLE IF NOT EXISTS collab_installations (
    project TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
    template TEXT NOT NULL REFERENCES collab_templates(id),
    local_key TEXT NOT NULL, member TEXT NOT NULL,
    PRIMARY KEY(project,template,local_key),
    UNIQUE(project,member)
) STRICT;
CREATE TABLE IF NOT EXISTS collab_pairings (
    id TEXT PRIMARY KEY NOT NULL,
    project TEXT NOT NULL, member TEXT NOT NULL, task TEXT NOT NULL, attempt TEXT NOT NULL,
    code_hash TEXT NOT NULL UNIQUE, code_expires INTEGER NOT NULL,
    token_hash TEXT UNIQUE, token_expires INTEGER, revoked INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY(project,attempt) REFERENCES collab_attempts(project,id) ON DELETE CASCADE
) STRICT;

-- Each grant is consumed once by the matching external attempt and exact read.
CREATE TABLE IF NOT EXISTS collab_evidence_reads (
    id TEXT PRIMARY KEY, project TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
    member TEXT NOT NULL, task TEXT NOT NULL, attempt TEXT NOT NULL, request TEXT NOT NULL,
    url TEXT NOT NULL, method TEXT NOT NULL, reason TEXT NOT NULL, origin TEXT,
    status TEXT NOT NULL, expires INTEGER NOT NULL, review_token TEXT, outcome TEXT, note TEXT,
    UNIQUE(project,attempt,request),
    FOREIGN KEY(project,task) REFERENCES collab_tasks(project,id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS collab_evidence_status ON collab_evidence_reads(status,expires);

-- Project-chosen review routes and submissions held before publication.
CREATE TABLE IF NOT EXISTS collab_review_routes (
    project TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
    kind TEXT NOT NULL, data TEXT NOT NULL CHECK(json_valid(data)),
    PRIMARY KEY(project,kind)
) STRICT;
CREATE TABLE IF NOT EXISTS collab_message_reviews (
    project TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
    id TEXT NOT NULL, kind TEXT NOT NULL, task TEXT, status TEXT NOT NULL,
    data TEXT NOT NULL CHECK(json_valid(data)), envelope TEXT NOT NULL CHECK(json_valid(envelope)), deadline INTEGER NOT NULL,
    PRIMARY KEY(project,id), UNIQUE(project,task)
) STRICT;
CREATE INDEX IF NOT EXISTS collab_message_review_deadline ON collab_message_reviews(status,deadline);

-- The context and lease used for a decision survive Host/Session restarts.
CREATE TABLE IF NOT EXISTS collab_evidence_review_context (
    approval TEXT PRIMARY KEY REFERENCES collab_evidence_reads(id) ON DELETE CASCADE,
    input_sequence INTEGER NOT NULL, lease_until INTEGER, authority TEXT
) STRICT;


-- Static project configuration. No Session, delivery, or attempt bindings are stored here.
CREATE TABLE IF NOT EXISTS collab_team_defaults (
    project TEXT PRIMARY KEY REFERENCES projects(project_id) ON DELETE CASCADE,
    data TEXT NOT NULL CHECK(json_valid(data))
) STRICT;

CREATE TABLE IF NOT EXISTS collab_session_bus (
    project TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
    session TEXT NOT NULL REFERENCES session_catalog(session_id) ON DELETE CASCADE,
    seq INTEGER NOT NULL, audit_seq INTEGER NOT NULL, type TEXT NOT NULL,
    member TEXT, task TEXT, attempt TEXT,
    payload TEXT NOT NULL CHECK(json_valid(payload)), at TEXT NOT NULL,
    PRIMARY KEY(project,session,seq), UNIQUE(project,audit_seq)
) STRICT;
CREATE TRIGGER IF NOT EXISTS collab_drop_bus_audit AFTER DELETE ON collab_session_bus
BEGIN
    DELETE FROM collab_deliveries WHERE project=OLD.project AND seq=OLD.audit_seq;
    UPDATE collab_events SET type='session.cleanup',member=NULL,task=NULL,attempt=NULL,payload='{}'
      WHERE project=OLD.project AND seq=OLD.audit_seq;
END;
