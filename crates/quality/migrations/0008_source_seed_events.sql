-- A configuration repository's seed sown into a source, step by step
-- (decision 0110): each step applied or undone by the repository's
-- command, with the step's hash, the repository's release, the rows it
-- wrote or removed per table, and who recorded it. Append-only: a step's
-- state is its newest event. No foreign key to quality.sources: a source
-- deleted and saved again keeps the history of the server it reads.
CREATE TABLE quality.source_seed_events (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    source text NOT NULL,
    step text NOT NULL,
    hash text NOT NULL,
    release text NOT NULL,
    event text NOT NULL,
    rows jsonb DEFAULT '{}'::jsonb NOT NULL,
    recorded_by text NOT NULL,
    recorded_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT source_seed_events_event_check CHECK (event IN ('applied', 'undone'))
);

CREATE INDEX source_seed_events_source
    ON quality.source_seed_events (source, recorded_at DESC);
