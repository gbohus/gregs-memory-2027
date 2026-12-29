-- A native message can identify one original or one known reference within
-- a local reading scope. A reference points to a specific source revision.
CREATE TABLE IF NOT EXISTS gm.locations (
    project text NOT NULL,
    source_id text NOT NULL,
    revision integer,
    location jsonb NOT NULL CHECK (jsonb_typeof(location)='object'),
    observed_on date,
    FOREIGN KEY (project,source_id) REFERENCES gm.origins,
    FOREIGN KEY (project,source_id,revision) REFERENCES gm.sources,
    CHECK ((revision IS NULL) = (observed_on IS NULL))
);
CREATE UNIQUE INDEX IF NOT EXISTS one_origin ON gm.locations(project,source_id)
    WHERE revision IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS native_identity ON gm.locations (
    project, lower(location->>'app'), (location->>'workspace_id'),
    (location->>'conversation_id'), (location->>'message_id')
);
CREATE INDEX IF NOT EXISTS source_references ON gm.locations(project,source_id,revision);
-- Messages created before origin tracing are explicitly labelled as local.
INSERT INTO gm.locations(project,source_id,location)
SELECT o.project,o.source_id,jsonb_build_object(
    'app','Memory lab','workspace_id','local','workspace','Fictional workspace',
    'project_id',o.project,'project',o.project,'conversation_id',o.project,
    'conversation','Scenario dialogue','message_id',o.source_id)
FROM gm.origins o WHERE o.revoked_at IS NULL AND NOT EXISTS (
    SELECT 1 FROM gm.locations l WHERE l.project=o.project AND l.source_id=o.source_id
        AND l.revision IS NULL
);
