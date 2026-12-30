-- One simulated session cannot be rebound to another project or document.
CREATE TABLE IF NOT EXISTS gm.intake_sessions (
    session_id text PRIMARY KEY CHECK (session_id LIKE 'fiction-%'),
    project text NOT NULL CHECK (project LIKE 'sim-%'),
    projectless boolean NOT NULL,
    paused boolean NOT NULL DEFAULT false,
    cursor_bytes bigint NOT NULL DEFAULT 0 CHECK (cursor_bytes >= 0),
    prefix_digest bytea,
    active_turn text,
    resume_after timestamptz,
    partial boolean NOT NULL DEFAULT false,
    partial_since date,
    CHECK ((cursor_bytes = 0) = (prefix_digest IS NULL))
);
CREATE INDEX IF NOT EXISTS intake_project ON gm.intake_sessions(project);
-- A signal-only rehearsal must never fall back to a text-bearing hook.
-- Existing labs may already have sessions from the first intake exercise.
ALTER TABLE gm.intake_sessions ADD COLUMN IF NOT EXISTS hook_mode text
    CHECK (hook_mode IN ('hook','signal'));

-- A native edit redirects the same conversation to a new physical file.
-- Keep its private checkpoint separate from message and conversation IDs.
ALTER TABLE gm.intake_sessions
    ADD COLUMN IF NOT EXISTS native_generation text,
    ADD COLUMN IF NOT EXISTS inherited_digest bytea,
    ADD COLUMN IF NOT EXISTS pending_edit text,
    ADD COLUMN IF NOT EXISTS routing_hold boolean NOT NULL DEFAULT false,
    -- Private metadata receipt for files enrolled by the lab watcher only.
    ADD COLUMN IF NOT EXISTS watched_version bytea CHECK (octet_length(watched_version) IN (32,64));

-- A turn starts with one prompt and has at most one final reply. A verified
-- follow-up may share the turn. Exclusions have no text and survive retries.
CREATE TABLE IF NOT EXISTS gm.intake_slots (
    session_id text NOT NULL REFERENCES gm.intake_sessions,
    turn_id text NOT NULL,
    part text NOT NULL CHECK (part IN ('prompt','answer')),
    state text NOT NULL CHECK (state IN
       ('stored','missing','filtered','paused','interrupted','forgotten')),
    source_id text UNIQUE,
    native_id text,
    identity_known_on date,
    time_known_on date,
    conflict_since date,
    observed_at timestamptz NOT NULL,
    prompt_key text NOT NULL DEFAULT '' CHECK (prompt_key='' OR
        (part='prompt' AND native_id IS NOT NULL AND prompt_key=native_id)),
    PRIMARY KEY(session_id,turn_id,part,prompt_key),
    UNIQUE(session_id,native_id),
    CHECK ((source_id IS NOT NULL) = (state IN ('stored','forgotten')))
);

-- Only the native follower records positions. Keep branch ancestry separate
-- from the origin displayed to a reader. Older messages have no known cut.
ALTER TABLE gm.intake_slots ADD COLUMN IF NOT EXISTS native_position jsonb
    CHECK (jsonb_typeof(native_position)='object');

-- A superseded transcript is history. Point to an actual replacement
-- prompt only when the reader can establish the exact edit boundary.
ALTER TABLE gm.intake_slots
    ADD COLUMN IF NOT EXISTS reverted_at timestamptz,
    ADD COLUMN IF NOT EXISTS replaced_by text REFERENCES gm.intake_slots(source_id)
        CHECK (replaced_by IS NULL OR
            (part='prompt' AND reverted_at IS NOT NULL AND source_id <> replaced_by));

-- Keep the original slot (also used by signals without a message ID) and
-- all of its receipts. Only additional, individually identified prompts
-- need a nonempty key.
DO $upgrade$
BEGIN
    IF NOT EXISTS (SELECT FROM pg_attribute WHERE attrelid='gm.intake_slots'::regclass
                   AND attname='prompt_key' AND NOT attisdropped) THEN
        ALTER TABLE gm.intake_slots
            ADD COLUMN prompt_key text NOT NULL DEFAULT '' CHECK (prompt_key='' OR
                (part='prompt' AND native_id IS NOT NULL AND prompt_key=native_id)),
            DROP CONSTRAINT intake_slots_pkey,
            ADD PRIMARY KEY (session_id,turn_id,part,prompt_key);
    END IF;
END
$upgrade$;
