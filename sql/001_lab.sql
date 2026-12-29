-- Applied inside a transaction. All timestamps here describe the local service.
-- The fictional conversation's own dates are separate from receipt timestamps.
SELECT pg_advisory_xact_lock(270029);
CREATE SCHEMA IF NOT EXISTS gm;
CREATE TABLE IF NOT EXISTS gm.schema_version (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    version integer NOT NULL
);
INSERT INTO gm.schema_version (version) VALUES (1) ON CONFLICT DO NOTHING;
DO $$
BEGIN
    IF (SELECT version FROM gm.schema_version) IS DISTINCT FROM 1 THEN
        RAISE EXCEPTION 'Unrecognized lab schema version';
    END IF;
END $$;
CREATE TABLE IF NOT EXISTS gm.origins (
    project text NOT NULL CHECK (project ~ '^[A-Za-z0-9_.-]{1,96}$'),
    source_id text NOT NULL CHECK (source_id ~ '^[A-Za-z0-9_.-]{1,96}$'),
    speaker text NOT NULL CHECK (octet_length(speaker) BETWEEN 1 AND 80),
    role text NOT NULL CHECK (role IN ('lead', 'participant', 'agent')),
    revoked_at timestamptz,
    PRIMARY KEY (project, source_id)
);
CREATE TABLE IF NOT EXISTS gm.sources (
    project text NOT NULL,
    source_id text NOT NULL,
    revision integer NOT NULL CHECK (revision > 0),
    said_on date NOT NULL,
    learned_on date NOT NULL CHECK (learned_on >= said_on),
    body text NOT NULL CHECK (octet_length(body) BETWEEN 1 AND 8000),
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'ready', 'failed')),
    claims jsonb,
    processed_at timestamptz,
    extractor_version integer,
    PRIMARY KEY (project, source_id, revision),
    FOREIGN KEY (project, source_id) REFERENCES gm.origins,
    CHECK ((state = 'ready') = (claims IS NOT NULL)),
    CHECK (claims IS NULL OR jsonb_typeof(claims) = 'array'),
    CHECK ((state = 'pending') = (processed_at IS NULL))
);
CREATE INDEX IF NOT EXISTS work_queue ON gm.sources (recorded_at) WHERE state = 'pending';
CREATE INDEX IF NOT EXISTS current_sources ON gm.sources (project, source_id, revision DESC);
CREATE TABLE IF NOT EXISTS gm.requests (
    project text NOT NULL,
    request_id text NOT NULL CHECK (request_id ~ '^[A-Za-z0-9_.-]{1,96}$'),
    source_id text NOT NULL,
    revision integer NOT NULL,
    received_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (project, request_id),
    FOREIGN KEY (project, source_id, revision) REFERENCES gm.sources
);
