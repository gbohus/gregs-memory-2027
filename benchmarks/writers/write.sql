-- Each input is acknowledged in one durable transaction. Replayed evidence has one origin.
WITH receipt AS (
    INSERT INTO gm27_attempt (writer_id, seq, source_id, revision, key_id)
    VALUES ($1::int4, $2::int4, $3::int4, $4::int4, $5::int4)
    RETURNING source_id, revision, key_id
), fact AS (
    INSERT INTO gm27_evidence (source_id, revision, key_id, payload)
    SELECT source_id, revision, key_id, $6::text::jsonb FROM receipt
    ON CONFLICT (source_id, revision) DO NOTHING
    RETURNING source_id, revision, key_id
), advance AS (
    INSERT INTO gm27_current AS c (key_id, source_id, revision)
    SELECT key_id, source_id, revision FROM fact
    ON CONFLICT (key_id) DO UPDATE
        SET source_id = excluded.source_id, revision = excluded.revision
        WHERE c.revision < excluded.revision
)
SELECT 1::int4 FROM receipt
