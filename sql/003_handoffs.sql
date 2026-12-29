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
CREATE TABLE IF NOT EXISTS gm.completed_steps (
    project text NOT NULL,
    task_id text NOT NULL,
    step text NOT NULL,
    completed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (project,task_id,step),
    FOREIGN KEY (project,task_id) REFERENCES gm.tasks
);
