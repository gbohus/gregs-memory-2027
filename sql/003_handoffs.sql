-- Task records carry only operator-defined identifiers and source revision
-- references plus a count of excluded prompts. Fresh readers get values
-- and citations from recall.
CREATE TABLE IF NOT EXISTS gm.tasks (
    project text NOT NULL,
    task_id text NOT NULL,
    steps text[] NOT NULL CHECK (cardinality(steps) BETWEEN 1 AND 64),
    dependencies jsonb NOT NULL CHECK (jsonb_typeof(dependencies)='object'),
    planned_at timestamptz NOT NULL DEFAULT transaction_timestamp(),
    PRIMARY KEY (project,task_id)
);
-- For older tasks, any existing prompt exclusion requires review. Keep
-- neither excluded text nor identifiers in the task.
ALTER TABLE gm.tasks ADD COLUMN IF NOT EXISTS excluded_prompts bigint
    NOT NULL DEFAULT 0 CHECK (excluded_prompts >= 0);

-- A replacement is a new plan in the same project. Existing plans stay
-- independent until an explicit successor names them.
ALTER TABLE gm.tasks ADD COLUMN IF NOT EXISTS supersedes text
    CHECK (supersedes <> task_id);
DO $upgrade$
BEGIN
    IF NOT EXISTS (SELECT FROM pg_constraint WHERE conrelid='gm.tasks'::regclass
                   AND conname='task_predecessor') THEN
        ALTER TABLE gm.tasks ADD CONSTRAINT task_predecessor
            FOREIGN KEY (project,supersedes) REFERENCES gm.tasks(project,task_id);
    END IF;
END $upgrade$;
CREATE UNIQUE INDEX IF NOT EXISTS one_task_successor ON gm.tasks (project,supersedes)
    WHERE supersedes IS NOT NULL;

CREATE OR REPLACE FUNCTION gm.reject_task_relink() RETURNS trigger
LANGUAGE plpgsql AS $guard$
BEGIN
    RAISE EXCEPTION 'A saved task identity and its predecessor cannot change'
        USING ERRCODE = '23514';
END $guard$;
CREATE OR REPLACE TRIGGER retain_task_identity BEFORE UPDATE ON gm.tasks FOR EACH ROW
    WHEN ((OLD.project, OLD.task_id, OLD.supersedes)
          IS DISTINCT FROM (NEW.project, NEW.task_id, NEW.supersedes))
    EXECUTE FUNCTION gm.reject_task_relink();

CREATE TABLE IF NOT EXISTS gm.completed_steps (
    project text NOT NULL,
    task_id text NOT NULL,
    step text NOT NULL,
    completed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (project,task_id,step),
    FOREIGN KEY (project,task_id) REFERENCES gm.tasks
);
