-- A deleted source's process the orchestrator is asked to forget, with its
-- tasks' history (decision 0118, amended 2026-12-26): asked when a person
-- deletes the source, done once the orchestrator says it is gone (or the
-- source was made again, so its process is declared).
CREATE TABLE quality.process_forgets (
    folder_key text PRIMARY KEY CHECK (length(folder_key) BETWEEN 1 AND 200),
    asked_at timestamptz NOT NULL DEFAULT now(),
    done_at timestamptz
);

-- The files sources deleted before: their processes stay as retired ones
-- until forgotten.
INSERT INTO quality.process_forgets (folder_key)
SELECT DISTINCT 'source:' || source FROM quality.source_deletions
ON CONFLICT DO NOTHING;
