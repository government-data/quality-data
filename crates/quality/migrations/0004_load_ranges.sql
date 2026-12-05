-- The days each extraction of an incremental load read (decision 0109):
-- from `first`, included, to `until`, left out, by the window's field;
-- several ranges when it read again days a fingerprint found changed. A
-- cut's window is read across its accepted loads, each day from the
-- latest load that read it; a load with no row here (a snapshot) read its
-- whole window.
CREATE TABLE quality.load_ranges (
    run uuid NOT NULL,
    dataset text NOT NULL,
    cut date NOT NULL,
    first date NOT NULL,
    until date NOT NULL CHECK (until > first),
    recorded_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (run, first)
);

CREATE INDEX load_ranges_dataset_cut ON quality.load_ranges (dataset, cut);

-- A source's fingerprint per day of a cut's window (`corrections:
-- fingerprint`): its rows and the sum of their hashes, as the source's
-- own engine computed them in the cut's `fingerprint` job.
CREATE TABLE quality.load_fingerprints (
    run uuid NOT NULL,
    dataset text NOT NULL,
    cut date NOT NULL,
    day date NOT NULL,
    row_count bigint NOT NULL,
    fingerprint bigint NOT NULL,
    PRIMARY KEY (run, day)
);

CREATE INDEX load_fingerprints_dataset_cut ON quality.load_fingerprints (dataset, cut);

-- Each day an extraction read again because the source changed it since
-- the last accepted load (an audit's correction, a deletion): its rows
-- before and after, kept as the dataset's history.
CREATE TABLE quality.load_corrections (
    run uuid NOT NULL,
    dataset text NOT NULL,
    cut date NOT NULL,
    day date NOT NULL,
    rows_before bigint,
    rows_after bigint,
    found_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (run, day)
);
