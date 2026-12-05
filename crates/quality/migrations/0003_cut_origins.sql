-- Where each cut was read from (decision 0108, point 5): its source, the
-- server the source pointed at when the extraction was compiled, and the
-- table by its full name. Kept by the module, never a column of the lake;
-- a dataset's properties show its last run's.
CREATE TABLE quality.cut_origins (
    dataset text NOT NULL,
    cut date NOT NULL,
    source text NOT NULL,
    server text,
    table_name text NOT NULL,
    read_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (dataset, cut)
);
