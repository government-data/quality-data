-- The volume of each load, watched (decision 0115). A series is a
-- source's table (or a files source's set) and a seasonal slot (`all`, or
-- a weekday). Counts, names and times only: never a value of the data.

-- One row per extract done: what it read, loaded and rejected, how long
-- it took, the band it was judged against (none while learning) and the
-- verdict.
CREATE TABLE quality.load_observations (
    id bigserial PRIMARY KEY,
    run text NOT NULL UNIQUE,
    source text NOT NULL,
    source_table text NOT NULL,
    dataset text NOT NULL,
    cut date NOT NULL,
    rows_read bigint,
    rows_loaded bigint NOT NULL CHECK (rows_loaded >= 0),
    rows_rejected bigint,
    duration_ms bigint,
    slot text NOT NULL,
    expected_low double precision,
    expected_high double precision,
    verdict text NOT NULL
        CHECK (verdict IN ('off', 'learning', 'normal', 'anomaly', 'level_shift')),
    at timestamp with time zone DEFAULT now() NOT NULL
);
CREATE INDEX load_observations_by_series
    ON quality.load_observations (source, source_table, at DESC);

-- What each series learned: its moving center and dispersion, the loads
-- absorbed, the last kept to learn from, and the loads out of range in a
-- row on one side (a level shift at the third).
CREATE TABLE quality.load_baselines (
    source text NOT NULL,
    source_table text NOT NULL,
    slot text NOT NULL,
    center double precision NOT NULL,
    dispersion double precision NOT NULL,
    n integer NOT NULL,
    state jsonb NOT NULL,
    shift_direction text CHECK (shift_direction IN ('up', 'down')),
    shift_runs integer DEFAULT 0 NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (source, source_table, slot)
);

-- A load out of range: the band it missed and which side; `open` until a
-- person accepts it as normal (absorbed into the baseline) or dismisses
-- it (kept out), or `level_shift` when it was the third in a row.
CREATE TABLE quality.load_anomalies (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    observation bigint NOT NULL UNIQUE
        REFERENCES quality.load_observations (id) ON DELETE CASCADE,
    source text NOT NULL,
    source_table text NOT NULL,
    expected_low double precision,
    expected_high double precision,
    direction text NOT NULL CHECK (direction IN ('up', 'down', 'zero')),
    state text DEFAULT 'open' NOT NULL
        CHECK (state IN ('open', 'accepted', 'dismissed', 'level_shift')),
    decided_by text,
    decided_at timestamp with time zone,
    reason text,
    at timestamp with time zone DEFAULT now() NOT NULL
);
CREATE INDEX load_anomalies_open ON quality.load_anomalies (source, state);
