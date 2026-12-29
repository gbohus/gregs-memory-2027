-- Optional on an initialized fictional lab. Fail atomically if this role
-- or schema already exists. Never reuse another connection's permissions.
BEGIN;
DO $lab$
BEGIN
    IF current_database() <> 'gm27_lab' OR current_user <> 'gm_local'
       OR inet_server_addr() IS NOT NULL OR current_setting('listen_addresses') <> '' THEN
        RAISE EXCEPTION 'Expected the private memory lab';
    END IF;
END $lab$;
CREATE ROLE gm_reader LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION NOBYPASSRLS;
ALTER ROLE gm_reader SET default_transaction_read_only = on;
ALTER ROLE gm_reader IN DATABASE gm27_lab SET search_path = browse, pg_catalog;
CREATE SCHEMA browse;
REVOKE ALL ON SCHEMA browse FROM PUBLIC;

CREATE VIEW browse.sources WITH (security_barrier=true) AS
 SELECT s.project, o.speaker, s.body, s.said_on, s.learned_on, s.state, s.source_id, s.revision, s.claims, s.recorded_at, s.processed_at, s.extractor_version
 FROM gm.sources s JOIN gm.origins o USING (project,source_id)
 WHERE o.revoked_at IS NULL ORDER BY s.project,s.said_on,s.recorded_at,s.revision;

CREATE VIEW browse.origins WITH (security_barrier=true) AS
 SELECT project,source_id,speaker,role FROM gm.origins WHERE revoked_at IS NULL;

CREATE VIEW browse.locations WITH (security_barrier=true) AS
 SELECT l.project,l.source_id,l.location,l.revision,l.observed_on
 FROM gm.locations l JOIN gm.origins o USING(project,source_id) WHERE o.revoked_at IS NULL;

CREATE VIEW browse.requests WITH (security_barrier=true) AS
 SELECT r.project,r.request_id,r.source_id,r.revision,r.received_at
 FROM gm.requests r JOIN gm.origins o USING(project,source_id) WHERE o.revoked_at IS NULL;

CREATE VIEW browse.tasks AS SELECT project, task_id, steps, planned_at FROM gm.tasks;

CREATE VIEW browse.completed_steps AS SELECT project,task_id,step,completed_at FROM gm.completed_steps;

CREATE VIEW browse.schema_version AS SELECT version FROM gm.schema_version;

CREATE VIEW browse.intake_sessions AS SELECT session_id,project,projectless,paused,cursor_bytes,partial,partial_since,resume_after FROM gm.intake_sessions;

CREATE VIEW browse.intake_slots WITH (security_barrier=true) AS
 SELECT i.project,k.session_id,k.turn_id,k.part,k.state,k.source_id,k.observed_at,k.conflict_since
 FROM gm.intake_slots k JOIN gm.intake_sessions i USING(session_id)
 LEFT JOIN gm.origins o ON o.project=i.project AND o.source_id=k.source_id
 WHERE o.revoked_at IS NULL AND k.state <> 'forgotten';
GRANT USAGE ON SCHEMA browse TO gm_reader;
GRANT SELECT ON ALL TABLES IN SCHEMA browse TO gm_reader;
COMMIT;
