-- A load's other measures, watched with the same learner as its rows
-- (decision 0115, amendment of 2026-12-25): the share of a files load's
-- rows sent to rejects and how long the load took. Only a rise is out of
-- range. One baseline per series, measure and slot; each load's verdicts
-- on them beside its rows' (`measures`: by measure, its value, band,
-- verdict and direction). `bell`: whether the source told its loads out
-- of range in the bell when the load was judged (its `notify.bell`): the
-- bell's notices are made from these rows. Counts and times only.
CREATE TABLE quality.load_measure_baselines (
    source text NOT NULL,
    source_table text NOT NULL,
    measure text NOT NULL CHECK (measure IN ('rejected_share', 'duration')),
    slot text NOT NULL,
    center double precision NOT NULL,
    dispersion double precision NOT NULL,
    n integer NOT NULL,
    state jsonb NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (source, source_table, measure, slot)
);

ALTER TABLE quality.load_observations ADD COLUMN measures jsonb;
ALTER TABLE quality.load_observations ADD COLUMN bell boolean DEFAULT true NOT NULL;
