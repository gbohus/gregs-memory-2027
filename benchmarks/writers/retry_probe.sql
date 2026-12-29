-- Experimental only. The timed comparison always uses write.sql.
-- READ COMMITTED. One statement per request. All changes roll back on conflict.
CREATE FUNCTION gm27_retry_probe(w integer, n integer, s integer, r integer, k integer, body jsonb)
RETURNS integer LANGUAGE plpgsql VOLATILE AS $$
BEGIN
    INSERT INTO gm27_attempt (writer_id, seq, source_id, revision, key_id)
    VALUES (w, n, s, r, k)
    ON CONFLICT (writer_id, seq) DO NOTHING;

    IF NOT FOUND THEN
        IF EXISTS (
            SELECT 1 FROM gm27_attempt a
            JOIN gm27_evidence e USING (source_id, revision, key_id)
            WHERE (a.writer_id, a.seq, a.source_id, a.revision, a.key_id) = (w, n, s, r, k)
              AND e.payload = body
        ) THEN
            RETURN 1;
        END IF;
        RAISE EXCEPTION 'request ID reused with different evidence' USING ERRCODE = 'P2701';
    END IF;

    INSERT INTO gm27_evidence (source_id, revision, key_id, payload)
    VALUES (s, r, k, body)
    ON CONFLICT (source_id, revision) DO NOTHING;

    IF NOT FOUND THEN
        IF EXISTS (
            SELECT 1 FROM gm27_evidence e
            WHERE (e.source_id, e.revision, e.key_id) = (s, r, k) AND e.payload = body
        ) THEN
            RETURN 1;
        END IF;
        RAISE EXCEPTION 'different evidence for one source revision' USING ERRCODE = 'P2702';
    END IF;

    INSERT INTO gm27_current AS c (key_id, source_id, revision)
    VALUES (k, s, r)
    ON CONFLICT (key_id) DO UPDATE
        SET source_id=excluded.source_id, revision=excluded.revision
        WHERE c.revision < excluded.revision;
    RETURN 1;
END;
$$;
