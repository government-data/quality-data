-- A files source's events (decision 0114, amendment of 2026-12-24): the
-- lake tells quality as soon as an object lands or is removed under a
-- files source's prefix; each event is kept here until handled (the
-- receiver answers at once, a worker reads the object's head, records the
-- file and checks it against its set). Only the bucket and the key come
-- from the event: what the object is, quality reads itself. Names only,
-- never a value.
CREATE TABLE quality.file_events (
    id bigserial PRIMARY KEY,
    bucket text NOT NULL,
    key text NOT NULL,
    kind text NOT NULL CHECK (kind IN ('created', 'removed')),
    -- The event's ETag or sequencer: a delivery again of the same event
    -- is the same row.
    tag text NOT NULL,
    received_at timestamp with time zone DEFAULT now() NOT NULL,
    done_at timestamp with time zone,
    -- What handling it did: `recorded`, `unchanged`, `gone`, `no_source`,
    -- `skipped` (a name a files source does not read), `vanished`.
    outcome text,
    UNIQUE (bucket, key, kind, tag)
);
CREATE INDEX file_events_pending ON quality.file_events (id) WHERE done_at IS NULL;

-- How quality learnt of a file: an `event` of the lake, a `listing`, or
-- an upload (`landing`). Files recorded before this: none.
ALTER TABLE quality.source_files
    ADD COLUMN seen_by text CHECK (seen_by IN ('event', 'listing', 'landing'));

-- The prefixes quality asked the lake to tell it about, per bucket (what
-- the lake's adapter was last told; `error` when it refused).
CREATE TABLE quality.file_event_buckets (
    bucket text PRIMARY KEY,
    prefixes text[] NOT NULL,
    set_at timestamp with time zone DEFAULT now() NOT NULL,
    error text
);

-- When a set's datasets are cut: `schedule` (their schedules; a fire with
-- no new file waits for one) or `arrival` (a cut opened as soon as a file
-- the set takes arrives and matches its format).
ALTER TABLE quality.source_file_layouts
    ADD COLUMN on_arrival text DEFAULT 'schedule' NOT NULL
        CHECK (on_arrival IN ('schedule', 'arrival'));

-- A cut on arrival waits a moment for the other files of the same drop:
-- opened once no file arrived for it in that moment.
CREATE TABLE quality.file_arrival_cuts (
    dataset text PRIMARY KEY,
    due_at timestamp with time zone NOT NULL,
    files integer DEFAULT 1 NOT NULL
);

-- A changed file is logged (and alerted) once per set and content, even
-- when its verdict is taken again (a new version of the format).
CREATE TABLE quality.file_changes_logged (
    source text NOT NULL,
    series text NOT NULL,
    part text NOT NULL,
    name text NOT NULL,
    sha256 text NOT NULL,
    logged_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (source, series, part, name, sha256)
);
INSERT INTO quality.file_changes_logged (source, series, part, name, sha256)
SELECT source, series, part, name, sha256 FROM quality.file_checks WHERE state <> 'matches';
