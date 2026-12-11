-- Preserve the original foreign-key parent of collaborative records after a
-- user removes a project. Live project listings exclude the retained anchors.
CREATE TABLE IF NOT EXISTS collab_hidden_domains (
    domain TEXT PRIMARY KEY REFERENCES projects(project_id) ON DELETE CASCADE
) STRICT;
CREATE TABLE IF NOT EXISTS collab_scope_domains (
    session TEXT PRIMARY KEY REFERENCES session_catalog(session_id) ON DELETE CASCADE,
    domain TEXT NOT NULL REFERENCES projects(project_id) ON DELETE RESTRICT
) STRICT;
CREATE INDEX IF NOT EXISTS collab_scope_domain_roots ON collab_scope_domains(domain);
CREATE TRIGGER IF NOT EXISTS collab_collect_hidden_domain AFTER DELETE ON collab_scope_domains
WHEN EXISTS(SELECT 1 FROM collab_hidden_domains WHERE domain=OLD.domain)
AND NOT EXISTS(SELECT 1 FROM collab_scope_domains WHERE domain=OLD.domain) BEGIN
    DELETE FROM projects WHERE project_id=OLD.domain;
END;

-- Explicit roots chosen for a session survive subsequent project default changes.
CREATE TABLE IF NOT EXISTS session_extra_workspace_bases (
    session TEXT NOT NULL REFERENCES session_catalog(session_id) ON DELETE CASCADE,
    workspace TEXT NOT NULL REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    PRIMARY KEY(session,workspace)
) STRICT;
