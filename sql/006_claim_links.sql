-- Extract only the type and time of a possible ending. This miniature
-- projection contains no replacement value, reason, quotation or identity.
-- Reopening a choice or two simultaneous changes can end an earlier decision
-- even when there is no single new decision to link it to.
CREATE OR REPLACE FUNCTION gm.change_points(items jsonb) RETURNS jsonb
    LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE SET search_path = pg_catalog AS $fn$
    SELECT COALESCE(jsonb_agg(jsonb_build_object(
        'key', item->'key', 'kind', item->'kind', 'effective_on', item->'effective_on'
    )), '[]'::jsonb)
    FROM jsonb_array_elements(items) item
    WHERE item->>'kind' IN ('open','change','resolution')
$fn$;

-- The derived cache may be rebuilt. Keep admitted claim versions.
CREATE TABLE IF NOT EXISTS gm.claim_history (
    project text NOT NULL,
    source_id text NOT NULL,
    revision integer NOT NULL,
    extractor_version integer NOT NULL,
    claims jsonb NOT NULL CHECK (jsonb_typeof(claims)='array'),
    endings jsonb GENERATED ALWAYS AS (gm.change_points(claims)) STORED,
    PRIMARY KEY (project,source_id,revision,extractor_version),
    FOREIGN KEY (project,source_id,revision) REFERENCES gm.sources
);
CREATE OR REPLACE TRIGGER retain_memory BEFORE UPDATE OR DELETE OR TRUNCATE
    ON gm.claim_history FOR EACH STATEMENT EXECUTE FUNCTION gm.reject_memory_change();
INSERT INTO gm.claim_history(project,source_id,revision,extractor_version,claims)
    SELECT project,source_id,revision,extractor_version,claims FROM gm.sources
    WHERE state='ready' AND extractor_version IS NOT NULL
    ON CONFLICT DO NOTHING;

CREATE OR REPLACE FUNCTION gm.preserve_claims() RETURNS trigger LANGUAGE plpgsql AS $function$
BEGIN
    INSERT INTO gm.claim_history(project,source_id,revision,extractor_version,claims) VALUES
        (NEW.project,NEW.source_id,NEW.revision,NEW.extractor_version,NEW.claims)
        ON CONFLICT DO NOTHING;
    RETURN NULL;
END $function$;
CREATE OR REPLACE TRIGGER keep_claims AFTER INSERT OR UPDATE OF claims ON gm.sources
    FOR EACH ROW WHEN (NEW.state='ready' AND NEW.extractor_version IS NOT NULL)
    EXECUTE FUNCTION gm.preserve_claims();

-- A late source can change the immediate successor. Keep earlier interpretations.
CREATE TABLE IF NOT EXISTS gm.claim_links (
    link_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project text NOT NULL,
    claim_key text NOT NULL,
    from_source text NOT NULL,
    from_revision integer NOT NULL,
    to_source text NOT NULL,
    to_revision integer NOT NULL,
    extractor_version integer NOT NULL,
    reason text NOT NULL CHECK (reason IN ('revision','change','correction','resolution')),
    effective_on date NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    retired_at timestamptz,
    FOREIGN KEY (project,from_source,from_revision,extractor_version) REFERENCES gm.claim_history,
    FOREIGN KEY (project,to_source,to_revision,extractor_version) REFERENCES gm.claim_history,
    CHECK ((from_source,from_revision) <> (to_source,to_revision))
);
CREATE UNIQUE INDEX IF NOT EXISTS active_successor ON gm.claim_links
    (project,claim_key,from_source,from_revision,to_source,to_revision) WHERE retired_at IS NULL;
CREATE INDEX IF NOT EXISTS follow_claim ON gm.claim_links(project,from_source,from_revision)
    WHERE retired_at IS NULL;
CREATE INDEX IF NOT EXISTS preceding_claim ON gm.claim_links(project,to_source,to_revision)
    WHERE retired_at IS NULL;
CREATE OR REPLACE TRIGGER retain_memory BEFORE DELETE OR TRUNCATE ON gm.claim_links
    FOR EACH STATEMENT EXECUTE FUNCTION gm.reject_memory_change();
CREATE OR REPLACE TRIGGER immutable_link BEFORE UPDATE ON gm.claim_links
    FOR EACH ROW WHEN (OLD.retired_at IS NOT NULL OR NEW.retired_at IS NULL OR
    (OLD.link_id, OLD.project, OLD.claim_key, OLD.from_source, OLD.from_revision,
     OLD.to_source, OLD.to_revision, OLD.extractor_version, OLD.reason, OLD.effective_on, OLD.recorded_at)
    IS DISTINCT FROM
    (NEW.link_id, NEW.project, NEW.claim_key, NEW.from_source, NEW.from_revision,
     NEW.to_source, NEW.to_revision, NEW.extractor_version, NEW.reason, NEW.effective_on, NEW.recorded_at))
    EXECUTE FUNCTION gm.reject_memory_change();
