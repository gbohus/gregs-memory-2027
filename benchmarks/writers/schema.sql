CREATE TABLE gm27_attempt (
    writer_id integer NOT NULL, seq integer NOT NULL, source_id integer NOT NULL,
    revision integer NOT NULL, key_id integer NOT NULL,
    backend integer NOT NULL DEFAULT pg_backend_pid(),
    PRIMARY KEY (writer_id, seq)
);
CREATE TABLE gm27_evidence (
    source_id integer NOT NULL, revision integer NOT NULL, key_id integer NOT NULL,
    payload jsonb NOT NULL, PRIMARY KEY (source_id, revision)
);
CREATE TABLE gm27_current (
    key_id integer PRIMARY KEY, source_id integer NOT NULL, revision integer NOT NULL
);
