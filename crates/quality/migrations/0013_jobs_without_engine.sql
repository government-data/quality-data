-- contract: v1.4.3 no longer uses it
-- A job's engine: every job runs on Trino and no version wrote or read the
-- column (each job took its default, `duckdb`; v1.4.3 checked). Dropped,
-- its check with it.
ALTER TABLE quality.jobs DROP COLUMN engine;
