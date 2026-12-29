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

-- Apply the same forgotten and revoked source filters used by upgraded readers.
SELECT gm.refresh_reader_views();

CREATE VIEW browse.tasks AS SELECT project, task_id, steps, planned_at FROM gm.tasks;

CREATE VIEW browse.completed_steps AS SELECT project,task_id,step,completed_at FROM gm.completed_steps;

CREATE VIEW browse.schema_version AS SELECT version FROM gm.schema_version;

CREATE VIEW browse.intake_sessions AS SELECT session_id,project,projectless,paused,cursor_bytes,partial,partial_since,resume_after FROM gm.intake_sessions;

GRANT USAGE ON SCHEMA browse TO gm_reader;
GRANT SELECT ON ALL TABLES IN SCHEMA browse TO gm_reader;
COMMIT;
