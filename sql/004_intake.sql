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

-- One prompt or final reply per turn. A transcript can fill in the native
-- ID missing from a hook. Tombstones have no text and survive late retries.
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
    PRIMARY KEY(session_id,turn_id,part),
    UNIQUE(session_id,native_id),
    CHECK ((source_id IS NOT NULL) = (state IN ('stored','forgotten')))
);
