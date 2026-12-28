-- A load of no row where no row is normal (decision 0115, amended
-- 2026-12-25: by default a files set loaded only by new files, when no new
-- file came) is kept with the verdict `empty`: neither judged nor learned.
ALTER TABLE quality.load_observations
    DROP CONSTRAINT load_observations_verdict_check;
ALTER TABLE quality.load_observations
    ADD CONSTRAINT load_observations_verdict_check
    CHECK (verdict IN ('off', 'learning', 'normal', 'empty', 'anomaly', 'level_shift'));
