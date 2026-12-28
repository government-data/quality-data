-- A map the person no longer wants (decision 0111): its proposal, or its
-- failure, put aside from the explorer. The job stays; its sample (if
-- any) is deleted, so it is never published.
CREATE TABLE quality.map_discards (
    job uuid PRIMARY KEY REFERENCES quality.jobs (id) ON DELETE CASCADE,
    discarded_by text,
    discarded_at timestamp with time zone DEFAULT now() NOT NULL
);
