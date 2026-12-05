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

-- A `cdc` load's change versions (decision 0109): SQL Server Change
-- Tracking's version, or PostgreSQL's WAL position in bytes. Each
-- extraction reads the changes after `from_version` to `to_version`
-- (included); a whole read (`from_version` NULL) starts the chain again.
CREATE TABLE quality.load_versions (
    run uuid PRIMARY KEY,
    dataset text NOT NULL,
    cut date NOT NULL,
    from_version bigint,
    to_version bigint NOT NULL,
    recorded_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE INDEX load_versions_dataset_cut ON quality.load_versions (dataset, cut);

-- What a cut's `fingerprint` job read of a `cdc` source before its
-- extraction: the current version, and the oldest the source still has
-- changes after (NULL: change tracking is off for the table).
CREATE TABLE quality.source_versions (
    run uuid PRIMARY KEY,
    dataset text NOT NULL,
    cut date NOT NULL,
    current_version bigint NOT NULL,
    min_valid bigint
);

CREATE INDEX source_versions_dataset_cut ON quality.source_versions (dataset, cut);
