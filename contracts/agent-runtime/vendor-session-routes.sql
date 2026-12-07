-- An owned vendor conversation is addressable even after the member has retired.
-- The account directory, transcript and credentials remain outside this routing table.
CREATE TABLE IF NOT EXISTS collab_vendor_routes (
    scope TEXT NOT NULL, member TEXT NOT NULL, storage TEXT NOT NULL,
    driver TEXT NOT NULL, session TEXT NOT NULL, parent TEXT,
    project TEXT NOT NULL, task TEXT NOT NULL, attempt TEXT NOT NULL, executable TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'owned' CHECK(state IN ('owned','released')),
    PRIMARY KEY(scope,member,storage,driver,session)
) WITHOUT ROWID, STRICT;
CREATE INDEX IF NOT EXISTS collab_vendor_route_parent ON collab_vendor_routes(scope,member,storage,driver,parent);
