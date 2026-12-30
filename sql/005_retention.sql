-- Visibility can be restored. A separate withdrawal of access is permanent.
ALTER TABLE gm.origins ADD COLUMN IF NOT EXISTS forgotten_at timestamptz;

CREATE TABLE IF NOT EXISTS gm.memory_events (
    event_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project text NOT NULL,
    source_id text NOT NULL,
    action text NOT NULL CHECK (action IN ('forgotten', 'restored', 'revoked')),
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    FOREIGN KEY (project, source_id) REFERENCES gm.origins
);

-- A later exclusion can hide a previously accepted source. Never sever that
-- link. An exclusion made before acceptance still has no source to point to.
-- Match 004's actual expression, independent of its generated constraint name.
DO $migration$
DECLARE
    old_check name;
BEGIN
    IF NOT EXISTS (SELECT FROM pg_constraint WHERE conrelid='gm.intake_slots'::regclass
                   AND conname='intake_slot_source_state') THEN
        SELECT conname INTO STRICT old_check FROM pg_constraint
         WHERE conrelid='gm.intake_slots'::regclass AND contype='c'
           AND pg_get_expr(conbin,conrelid) =
               $old$((source_id IS NOT NULL) = (state = ANY (ARRAY['stored'::text, 'forgotten'::text])))$old$;
        ALTER TABLE gm.intake_slots ADD CONSTRAINT intake_slot_source_state
            CHECK (state='filtered' OR (source_id IS NOT NULL) = (state IN ('stored','forgotten')));
        EXECUTE format('ALTER TABLE gm.intake_slots DROP CONSTRAINT %I', old_check);
    END IF;
END $migration$;

-- Refuse destructive statements even when the caller owns the tables. Keep
-- normal derived-field updates and late source-location enrichment available.
CREATE OR REPLACE FUNCTION gm.reject_memory_change() RETURNS trigger
LANGUAGE plpgsql AS $guard$
BEGIN
    RAISE EXCEPTION 'Saved memory on %.% is protected against %', TG_TABLE_SCHEMA, TG_TABLE_NAME, TG_OP
        USING ERRCODE = '23514';
END $guard$;

DO $protect$
DECLARE
    relation name;
BEGIN
    FOREACH relation IN ARRAY ARRAY['origins', 'sources', 'locations', 'requests',
            'intake_sessions', 'intake_slots', 'memory_events', 'tasks', 'completed_steps']
    LOOP
        EXECUTE format('CREATE OR REPLACE TRIGGER retain_memory BEFORE DELETE OR TRUNCATE
                        ON gm.%I FOR EACH STATEMENT EXECUTE FUNCTION gm.reject_memory_change()', relation);
    END LOOP;
END $protect$;

CREATE OR REPLACE TRIGGER retain_source BEFORE UPDATE ON gm.sources FOR EACH ROW
    WHEN ((OLD.project, OLD.source_id, OLD.revision, OLD.said_on, OLD.learned_on, OLD.body, OLD.recorded_at)
       IS DISTINCT FROM
          (NEW.project, NEW.source_id, NEW.revision, NEW.said_on, NEW.learned_on, NEW.body, NEW.recorded_at))
    EXECUTE FUNCTION gm.reject_memory_change();

CREATE OR REPLACE TRIGGER retain_origin BEFORE UPDATE ON gm.origins FOR EACH ROW
    WHEN ((OLD.project, OLD.source_id, OLD.speaker, OLD.role)
          IS DISTINCT FROM (NEW.project, NEW.source_id, NEW.speaker, NEW.role)
          OR (OLD.revoked_at IS NOT NULL AND NEW.revoked_at IS DISTINCT FROM OLD.revoked_at))
    EXECUTE FUNCTION gm.reject_memory_change();

CREATE OR REPLACE TRIGGER retain_event BEFORE UPDATE ON gm.memory_events
    FOR EACH STATEMENT EXECUTE FUNCTION gm.reject_memory_change();

-- Record only changes in visibility or access, in the same transaction as the
-- change. Replayed requests and refreshing a timestamp do not invent events.
CREATE OR REPLACE FUNCTION gm.record_memory_transition() RETURNS trigger
LANGUAGE plpgsql AS $record$
BEGIN
    IF (OLD.forgotten_at IS NULL) <> (NEW.forgotten_at IS NULL) THEN
        INSERT INTO gm.memory_events(project,source_id,action)
        VALUES (NEW.project, NEW.source_id,
                CASE WHEN NEW.forgotten_at IS NULL THEN 'restored' ELSE 'forgotten' END);
    END IF;
    IF OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL THEN
        INSERT INTO gm.memory_events(project,source_id,action)
        VALUES (NEW.project, NEW.source_id, 'revoked');
    END IF;
    RETURN NULL;
END $record$;
CREATE OR REPLACE TRIGGER record_memory_transition AFTER UPDATE OF forgotten_at, revoked_at
    ON gm.origins FOR EACH ROW EXECUTE FUNCTION gm.record_memory_transition();

-- The optional viewer is installed after gm init. Use the same definitions
-- on first installation and on upgrades. Replacing a view preserves its grants.
CREATE OR REPLACE FUNCTION gm.refresh_reader_views() RETURNS void
LANGUAGE plpgsql SET search_path = pg_catalog AS $views$
BEGIN
    CREATE OR REPLACE VIEW browse.sources WITH (security_barrier=true) AS
        SELECT s.project, o.speaker, s.body, s.said_on, s.learned_on, s.state, s.source_id,
               s.revision, s.claims, s.recorded_at, s.processed_at, s.extractor_version
          FROM gm.sources s JOIN gm.origins o USING (project,source_id)
         WHERE o.revoked_at IS NULL AND o.forgotten_at IS NULL
         ORDER BY s.project,s.said_on,s.recorded_at,s.revision;

    CREATE OR REPLACE VIEW browse.origins WITH (security_barrier=true) AS
        SELECT project,source_id,speaker,role FROM gm.origins
         WHERE revoked_at IS NULL AND forgotten_at IS NULL;

    CREATE OR REPLACE VIEW browse.locations WITH (security_barrier=true) AS
        SELECT l.project,l.source_id,l.location,l.revision,l.observed_on
          FROM gm.locations l JOIN gm.origins o USING(project,source_id)
         WHERE o.revoked_at IS NULL AND o.forgotten_at IS NULL;

    CREATE OR REPLACE VIEW browse.requests WITH (security_barrier=true) AS
        SELECT r.project,r.request_id,r.source_id,r.revision,r.received_at
          FROM gm.requests r JOIN gm.origins o USING(project,source_id)
         WHERE o.revoked_at IS NULL AND o.forgotten_at IS NULL;

    -- A session can be waiting for its first message. Once it has admitted
    -- any, hide its cursor and even text-free slots until one is visible.
    CREATE OR REPLACE VIEW browse.intake_sessions WITH (security_barrier=true) AS
        SELECT i.session_id,i.project,i.projectless,i.paused,i.cursor_bytes,
               i.partial,i.partial_since,i.resume_after
          FROM gm.intake_sessions i
         WHERE NOT EXISTS (SELECT FROM gm.intake_slots k
                           WHERE k.session_id=i.session_id AND k.source_id IS NOT NULL)
            OR EXISTS (SELECT FROM gm.intake_slots k JOIN browse.origins o
                       ON o.project=i.project AND o.source_id=k.source_id
                       WHERE k.session_id=i.session_id AND k.state='stored');

    CREATE OR REPLACE VIEW browse.intake_slots WITH (security_barrier=true) AS
        SELECT i.project,k.session_id,k.turn_id,k.part,k.state,k.source_id,k.observed_at,k.conflict_since
          FROM gm.intake_slots k JOIN browse.intake_sessions i USING(session_id)
          LEFT JOIN gm.origins o ON o.project=i.project AND o.source_id=k.source_id
         WHERE k.state <> 'forgotten' AND (k.source_id IS NULL OR
               (k.state='stored' AND o.source_id IS NOT NULL
                AND o.revoked_at IS NULL AND o.forgotten_at IS NULL));
END $views$;
REVOKE ALL ON FUNCTION gm.refresh_reader_views() FROM PUBLIC;

DO $upgrade$
BEGIN
    IF to_regrole('gm_reader') IS NOT NULL AND to_regclass('browse.sources') IS NOT NULL THEN
        PERFORM gm.refresh_reader_views();
    END IF;
END $upgrade$;
