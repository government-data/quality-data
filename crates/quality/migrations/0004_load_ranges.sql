-- The days each extraction of an incremental load read (decision 0109):
-- from `first`, included, to `until`, left out, by the window's field. A
-- cut's window is read across its accepted loads, each up to where a
-- later one read again; a load with no row here (a snapshot) read its
-- whole window.
CREATE TABLE quality.load_ranges (
    run uuid PRIMARY KEY,
    dataset text NOT NULL,
    cut date NOT NULL,
    first date NOT NULL,
    until date NOT NULL CHECK (until > first),
    recorded_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE INDEX load_ranges_dataset_cut ON quality.load_ranges (dataset, cut);
