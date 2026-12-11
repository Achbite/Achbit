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
CREATE INDEX IF NOT EXISTS collab_tasks_member ON collab_tasks(project,member,id);
CREATE TABLE IF NOT EXISTS collab_attempts (
    project TEXT NOT NULL, task TEXT NOT NULL, id TEXT NOT NULL, session TEXT, run TEXT,
    status TEXT NOT NULL, data TEXT NOT NULL CHECK(json_valid(data)),
    PRIMARY KEY(project,id),
    FOREIGN KEY(project,task) REFERENCES collab_tasks(project,id) ON DELETE CASCADE
) STRICT;
CREATE INDEX IF NOT EXISTS collab_attempts_task ON collab_attempts(project,task);
CREATE INDEX IF NOT EXISTS collab_attempt_run ON collab_attempts(project,session,run);
-- A blocking request belongs to a single live vendor turn in its owning attempt.
CREATE TABLE IF NOT EXISTS collab_vendor_inputs (
    project TEXT NOT NULL, attempt TEXT NOT NULL, id TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('pending','answered','returned','closed')),
    data TEXT NOT NULL CHECK(json_valid(data)), PRIMARY KEY(project,id),
    FOREIGN KEY(project,attempt) REFERENCES collab_attempts(project,id) ON DELETE CASCADE
) STRICT;
CREATE INDEX IF NOT EXISTS collab_vendor_inputs_attempt ON collab_vendor_inputs(project,attempt,state);
CREATE TABLE IF NOT EXISTS collab_events (
    project TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
    seq INTEGER NOT NULL, type TEXT NOT NULL, member TEXT, task TEXT, attempt TEXT,
    payload TEXT NOT NULL CHECK(json_valid(payload)), at TEXT NOT NULL,
    PRIMARY KEY(project,seq)
) STRICT;
CREATE INDEX IF NOT EXISTS collab_events_task ON collab_events(project,task,seq);
CREATE INDEX IF NOT EXISTS collab_task_birth ON collab_events(project,task,seq) WHERE type='task.created';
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
CREATE INDEX IF NOT EXISTS collab_attempt_sent ON collab_events(project,attempt,member,seq) WHERE type='message.sent';
CREATE INDEX IF NOT EXISTS collab_attempt_received ON collab_events(project,attempt,member,seq)
    WHERE type IN ('message.external.accepted','message.acknowledged');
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
-- Independently bound chats can give up a project appointment. A team's
-- owning conversation retains its domain, outstanding mail, and active runs.
DROP TRIGGER IF EXISTS collab_session_moved;
CREATE TRIGGER IF NOT EXISTS collab_session_placement_changed
AFTER UPDATE OF project_id ON session_catalog
WHEN OLD.project_id IS NOT NEW.project_id
 AND NOT EXISTS(SELECT 1 FROM collab_scope_domains WHERE session=OLD.session_id)
 AND NOT(NEW.project_id IS NULL AND EXISTS(SELECT 1 FROM collab_hidden_domains WHERE domain=OLD.project_id)
    AND EXISTS(SELECT 1 FROM collab_members m JOIN collab_routes r ON m.project=r.project AND m.id=r.member
       JOIN collab_scope_domains d ON r.project=d.domain AND r.scope=d.session
       WHERE m.project=OLD.project_id AND m.session=OLD.session_id))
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
CREATE TABLE IF NOT EXISTS collab_template_removals (
    id TEXT PRIMARY KEY NOT NULL, request TEXT NOT NULL, revision INTEGER NOT NULL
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

-- Authored text is retained once. Both a gated submission and its eventual
-- publication refer to the same immutable message. Older events have inline text.
CREATE TABLE IF NOT EXISTS collab_message_contents (
    project TEXT NOT NULL, message TEXT NOT NULL, owner_seq INTEGER NOT NULL, text TEXT NOT NULL,
    PRIMARY KEY(project,message),
    FOREIGN KEY(project,owner_seq) REFERENCES collab_events(project,seq) ON DELETE CASCADE
) STRICT;
CREATE TRIGGER IF NOT EXISTS collab_purge_message_content AFTER UPDATE OF type ON collab_events
WHEN NEW.type='session.cleanup' BEGIN
    DELETE FROM collab_message_contents WHERE project=OLD.project AND owner_seq=OLD.seq;
END;
CREATE INDEX IF NOT EXISTS collab_message_owner ON collab_message_contents(project,owner_seq);

-- Search the original conversation sequence without loading bodies or scanning
-- other conversations. The bus row owns all of its secondary lookup entries.
CREATE TABLE IF NOT EXISTS collab_bus_keys (
    project TEXT NOT NULL, session TEXT NOT NULL, kind TEXT NOT NULL, value TEXT NOT NULL, seq INTEGER NOT NULL,
    PRIMARY KEY(project,session,kind,value,seq),
    FOREIGN KEY(project,session,seq) REFERENCES collab_session_bus(project,session,seq) ON DELETE CASCADE
) WITHOUT ROWID, STRICT;
CREATE INDEX IF NOT EXISTS collab_bus_key_owner ON collab_bus_keys(project,session,seq);
CREATE INDEX IF NOT EXISTS collab_event_receipt ON collab_events(project,json_extract(payload,'$.deliveryId'),seq)
    WHERE type IN ('message.external.offered','message.external.accepted','message.external.deferred','message.external.uncertain');

-- The source roster and the routing projection have distinct purposes. Rebuild
-- the affected registration on edit; legacy manager-chain changes also refresh
-- descendants which have no explicit teamRootId of their own.
CREATE TABLE IF NOT EXISTS collab_routes (
    project TEXT NOT NULL, scope TEXT NOT NULL, member TEXT NOT NULL, name TEXT NOT NULL,
    manager TEXT, registration TEXT NOT NULL, lifecycle TEXT NOT NULL, enabled INTEGER NOT NULL,
    PRIMARY KEY(project,scope,member), UNIQUE(project,member)
) STRICT;
CREATE INDEX IF NOT EXISTS collab_route_names ON collab_routes(project,scope,name);
CREATE INDEX IF NOT EXISTS collab_route_manager ON collab_routes(project,scope,manager);
CREATE INDEX IF NOT EXISTS collab_route_registration ON collab_routes(registration,project,member);
CREATE VIEW IF NOT EXISTS collab_expected_routes AS
SELECT m.project,coalesce((WITH RECURSIVE ancestors(id,data) AS (
    SELECT m.id,m.data UNION SELECT a.id,a.data FROM collab_members a JOIN ancestors b
    ON a.project=m.project AND a.id=b.data->>'$.managerId'
    WHERE b.data->>'$.teamRootId' IS NULL AND coalesce(b.data->>'$.plannerMandate',0)=0
) SELECT coalesce(root.data->>'$.ownerSessionId',root.session) FROM ancestors b JOIN collab_members root
  ON root.project=m.project AND root.id=coalesce(b.data->>'$.teamRootId',b.id)
  WHERE b.data->>'$.teamRootId' IS NOT NULL OR b.data->>'$.plannerMandate'=1 LIMIT 1),'') AS scope,
m.id AS member,coalesce(m.data->>'$.name',m.id) AS name,m.data->>'$.managerId' AS manager,
coalesce(m.data->>'$.registrationId','') AS registration,coalesce(m.data->>'$.lifecycle','active') AS lifecycle,
(coalesce(m.data->>'$.enabled',0)=1 AND coalesce(r.data->>'$.enabled',0)=1 AND
 coalesce(r.data->>'$.pendingRemoval',0)=0 AND coalesce(m.data->>'$.lifecycle','active')!='retired') AS enabled
FROM collab_members m LEFT JOIN collab_registry r ON r.id=m.data->>'$.registrationId';
CREATE TRIGGER IF NOT EXISTS collab_route_add AFTER INSERT ON collab_members BEGIN
    INSERT INTO collab_routes SELECT * FROM collab_expected_routes WHERE project=NEW.project AND member=NEW.id ON CONFLICT(project,member) DO UPDATE SET scope=excluded.scope,name=excluded.name,manager=excluded.manager,registration=excluded.registration,lifecycle=excluded.lifecycle,enabled=excluded.enabled;
END;
CREATE TRIGGER IF NOT EXISTS collab_route_change AFTER UPDATE OF data,session ON collab_members BEGIN
    INSERT INTO collab_routes SELECT * FROM collab_expected_routes WHERE project=NEW.project AND member=NEW.id ON CONFLICT(project,member) DO UPDATE SET scope=excluded.scope,name=excluded.name,manager=excluded.manager,registration=excluded.registration,lifecycle=excluded.lifecycle,enabled=excluded.enabled;
    INSERT INTO collab_routes SELECT * FROM collab_expected_routes WHERE project=NEW.project AND
      (OLD.data->>'$.managerId' IS NOT NEW.data->>'$.managerId' OR OLD.data->>'$.teamRootId' IS NOT NEW.data->>'$.teamRootId'
       OR OLD.data->>'$.ownerSessionId' IS NOT NEW.data->>'$.ownerSessionId' OR OLD.session IS NOT NEW.session) AND
      member IN (WITH RECURSIVE descendants(id) AS (
        SELECT NEW.id UNION SELECT m.id FROM collab_members m JOIN descendants d ON m.project=NEW.project AND
        m.data->>'$.managerId'=d.id AND m.data->>'$.teamRootId' IS NULL
      ) SELECT id FROM descendants WHERE id!=NEW.id) ON CONFLICT(project,member) DO UPDATE SET scope=excluded.scope,name=excluded.name,manager=excluded.manager,registration=excluded.registration,lifecycle=excluded.lifecycle,enabled=excluded.enabled;
END;
CREATE TRIGGER IF NOT EXISTS collab_route_drop AFTER DELETE ON collab_members BEGIN
    DELETE FROM collab_routes WHERE project=OLD.project AND member=OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS collab_route_registration_add AFTER INSERT ON collab_registry BEGIN
    INSERT INTO collab_routes SELECT * FROM collab_expected_routes WHERE registration=NEW.id ON CONFLICT(project,member) DO UPDATE SET scope=excluded.scope,name=excluded.name,manager=excluded.manager,registration=excluded.registration,lifecycle=excluded.lifecycle,enabled=excluded.enabled;
END;
CREATE INDEX IF NOT EXISTS collab_claim_evidence ON collab_events(project,attempt) WHERE type='attempt.running';
CREATE TRIGGER IF NOT EXISTS collab_route_registration_change AFTER UPDATE OF data ON collab_registry
WHEN OLD.data->>'$.enabled' IS NOT NEW.data->>'$.enabled' OR OLD.data->>'$.pendingRemoval' IS NOT NEW.data->>'$.pendingRemoval' BEGIN
    INSERT INTO collab_routes SELECT * FROM collab_expected_routes WHERE registration=NEW.id ON CONFLICT(project,member) DO UPDATE SET scope=excluded.scope,name=excluded.name,manager=excluded.manager,registration=excluded.registration,lifecycle=excluded.lifecycle,enabled=excluded.enabled;
END;
CREATE TRIGGER IF NOT EXISTS collab_route_registration_drop AFTER DELETE ON collab_registry BEGIN
    UPDATE collab_routes SET enabled=0 WHERE registration=OLD.id;
END;

-- Task admission is addressed to one worker. Its acknowledgement is at the
-- scheduler/claim boundary and does not enqueue a second input in that mailbox.
CREATE TABLE IF NOT EXISTS collab_assignments (
    project TEXT NOT NULL, delivery TEXT NOT NULL, attempt TEXT NOT NULL, sender TEXT NOT NULL, recipient TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('pending','accepted','withdrawn')), PRIMARY KEY(project,delivery), UNIQUE(project,attempt),
    FOREIGN KEY(project,attempt) REFERENCES collab_attempts(project,id) ON DELETE CASCADE
) STRICT;
CREATE TRIGGER IF NOT EXISTS collab_assignment_claim AFTER UPDATE OF status ON collab_attempts
WHEN NEW.status IN ('running','failed','cancelled') BEGIN
    UPDATE collab_assignments SET state=CASE WHEN NEW.status='running' THEN 'accepted' ELSE 'withdrawn' END
      WHERE project=NEW.project AND attempt=NEW.id AND state='pending';
END;

CREATE INDEX IF NOT EXISTS collab_sent_message_identity ON collab_events(project,payload->>'$.messageId') WHERE type='message.sent';
CREATE TABLE IF NOT EXISTS collab_consult_deliveries (
    project TEXT NOT NULL, delivery TEXT NOT NULL, attempt TEXT NOT NULL, PRIMARY KEY(project,delivery),
    FOREIGN KEY(project,delivery) REFERENCES collab_deliveries(project,id) ON DELETE CASCADE,
    FOREIGN KEY(project,attempt) REFERENCES collab_attempts(project,id) ON DELETE CASCADE
) STRICT;
CREATE INDEX IF NOT EXISTS collab_consult_attempt ON collab_consult_deliveries(project,attempt);
CREATE VIEW IF NOT EXISTS collab_expired_consults AS
SELECT d.project,d.id AS delivery,a.task,a.id AS attempt,d.sender,d.recipient FROM collab_consult_deliveries c
JOIN collab_deliveries d ON d.project=c.project AND d.id=c.delivery
JOIN collab_attempts a ON a.project=c.project AND a.id=c.attempt
JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
LEFT JOIN collab_external_inputs i ON i.project=d.project AND i.delivery=d.id
WHERE d.ack=0 AND (i.state IS NULL OR i.state='scheduled')
AND (a.status NOT IN ('running','waiting') OR t.status NOT IN ('running','waiting','queued') OR t.data->>'$.cancelRequested'=1
  OR NOT EXISTS(SELECT 1 FROM collab_routes s JOIN collab_routes r ON s.project=r.project AND s.scope=r.scope
     WHERE s.project=d.project AND s.member=d.sender AND r.member=d.recipient AND s.enabled=1 AND r.enabled=1));
CREATE TRIGGER IF NOT EXISTS collab_consult_task_closed AFTER UPDATE OF status,data ON collab_tasks
WHEN NEW.status IN ('failed','succeeded','cancelled') OR NEW.data->>'$.cancelRequested'=1 BEGIN
    INSERT INTO collab_withdrawals SELECT project,delivery,'consult_task_closed' FROM collab_expired_consults
     WHERE project=NEW.project AND task=NEW.id ON CONFLICT(project,delivery) DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS collab_consult_member_closed AFTER UPDATE OF enabled,scope ON collab_routes
WHEN NEW.enabled=0 OR OLD.scope!=NEW.scope BEGIN
    INSERT INTO collab_withdrawals SELECT project,delivery,'consult_route_closed' FROM collab_expired_consults
     WHERE project=NEW.project AND NEW.member IN (sender,recipient) ON CONFLICT(project,delivery) DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS collab_consult_deferred AFTER UPDATE OF state ON collab_external_inputs
WHEN NEW.state='scheduled' AND OLD.state='offered' BEGIN
    INSERT INTO collab_withdrawals SELECT project,delivery,'consult_route_closed' FROM collab_expired_consults
     WHERE project=NEW.project AND delivery=NEW.delivery ON CONFLICT(project,delivery) DO NOTHING;
END;
CREATE INDEX IF NOT EXISTS collab_plan_wait_ref ON collab_session_bus(project,payload->>'$.payload.sourceSessionId',payload->>'$.payload.runId',payload->>'$.payload.planId',payload->>'$.payload.revision') WHERE type='run.waiting';

-- A terminal return belongs to the requester admitted at settlement; formal
-- retirement of the producer leaves this single attempt-bound return address.
CREATE TABLE IF NOT EXISTS collab_terminal_recipients (
    project TEXT NOT NULL, attempt TEXT NOT NULL, scope TEXT NOT NULL, sender TEXT NOT NULL, recipient TEXT NOT NULL,
    sender_registration TEXT NOT NULL, recipient_registration TEXT NOT NULL, recipient_session TEXT, revoked INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(project,attempt,recipient),
    FOREIGN KEY(project,attempt) REFERENCES collab_attempts(project,id) ON DELETE CASCADE
) STRICT;
CREATE INDEX IF NOT EXISTS collab_terminal_sender ON collab_terminal_recipients(project,sender) WHERE revoked=0;
CREATE INDEX IF NOT EXISTS collab_terminal_recipient ON collab_terminal_recipients(project,recipient) WHERE revoked=0;
CREATE TRIGGER IF NOT EXISTS collab_terminal_route_changed AFTER UPDATE ON collab_routes
WHEN NEW.scope!=OLD.scope OR NEW.registration!=OLD.registration OR (NEW.enabled=0 AND OLD.enabled=1) BEGIN
    UPDATE collab_terminal_recipients SET revoked=1 WHERE project=NEW.project AND revoked=0
     AND (recipient=NEW.member OR (sender=NEW.member AND (NEW.lifecycle!='retired' OR NEW.registration!=OLD.registration OR NEW.scope!=OLD.scope)));
END;
CREATE TRIGGER IF NOT EXISTS collab_terminal_route_gone AFTER DELETE ON collab_routes BEGIN
    UPDATE collab_terminal_recipients SET revoked=1 WHERE project=OLD.project AND revoked=0 AND (recipient=OLD.member OR sender=OLD.member);
END;

-- Physical collaboration identities remain addressable after a catalog move.
CREATE VIEW IF NOT EXISTS collab_session_identity AS
SELECT s.session_id,s.project_id,s.title FROM session_catalog s WHERE s.project_id IS NOT NULL
UNION SELECT s.session_id,d.domain,s.title FROM collab_scope_domains d JOIN session_catalog s ON s.session_id=d.session
UNION SELECT s.session_id,a.project,s.title FROM collab_attempts a
 JOIN session_catalog s ON s.session_id=a.data->>'$.provisionedSessionId'
 JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
 JOIN collab_scope_domains d ON d.domain=a.project AND d.session=t.data->>'$.ownerSessionId' JOIN session_catalog owner ON owner.session_id=d.session
 WHERE s.project_id=a.project OR s.project_id IS owner.project_id OR (s.project_id IS NULL AND EXISTS(SELECT 1 FROM collab_hidden_domains h WHERE h.domain=d.domain))
UNION SELECT s.session_id,d.domain,s.title FROM collab_routes r
 JOIN collab_scope_domains d ON d.session=r.scope AND d.domain=r.project
 JOIN collab_members m ON m.project=r.project AND m.id=r.member
 JOIN session_catalog s ON s.session_id=m.session JOIN session_catalog owner ON owner.session_id=d.session
 WHERE s.project_id IS owner.project_id OR (s.project_id IS NULL AND EXISTS(SELECT 1 FROM collab_hidden_domains h WHERE h.domain=d.domain));

CREATE INDEX IF NOT EXISTS collab_provisioned_session ON collab_attempts(json_extract(data,'$.provisionedSessionId')) WHERE json_type(data,'$.provisionedSessionId')='text';

-- The proposed bytes are retained only while a file decision can still be acted upon.
CREATE TABLE IF NOT EXISTS collab_file_approvals (
    id TEXT PRIMARY KEY, project TEXT NOT NULL, task TEXT NOT NULL, attempt TEXT NOT NULL,
    member TEXT NOT NULL, request TEXT NOT NULL, target TEXT NOT NULL,
    content TEXT, digest TEXT NOT NULL, bytes INTEGER NOT NULL, original TEXT NOT NULL,
    reason TEXT NOT NULL, origin TEXT, state TEXT NOT NULL, authority TEXT, note TEXT,
    token TEXT, reviewed INTEGER NOT NULL DEFAULT 0, input_seq INTEGER, lease INTEGER,
    expires INTEGER NOT NULL, UNIQUE(project,attempt,request),
    FOREIGN KEY(project,attempt) REFERENCES collab_attempts(project,id) ON DELETE CASCADE
) STRICT;
CREATE INDEX IF NOT EXISTS collab_file_pending ON collab_file_approvals(project,state,attempt);
