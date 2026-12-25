-- The platform's bell (core decision 0113, slice 3: quality's own
-- notifications). Quality keeps what it last told the core of each of its
-- notifications (`quality:<rest>`): the body's digest, so the same state is
-- never sent twice, and whether the notification is to be removed once its
-- subject is gone (a release approved, a changed file accepted), so the
-- removal reaches the core even across a restart. `version` lets a finished
-- operation be skipped without reading it again. Names and counts only:
-- never a value of the data.
CREATE TABLE quality.notifications_sent (
    key text PRIMARY KEY,
    digest text NOT NULL,
    version text,
    removable boolean DEFAULT false NOT NULL,
    sent_at timestamp with time zone DEFAULT now() NOT NULL
);

-- What a cut waits for before its chain starts (a cut a person opened) or
-- before its schedule's fire is answered (425): gold's install, its
-- source's listing, its data bucket, a file, the lake's pause or another
-- dataset's cut (`subject`). Written each time it is asked again; gone
-- once the cut starts, or after ten minutes without being asked.
CREATE TABLE quality.cut_waits (
    dataset text NOT NULL,
    cut date NOT NULL,
    reason text NOT NULL,
    subject text,
    since timestamp with time zone DEFAULT now() NOT NULL,
    noted_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (dataset, cut)
);

-- The steps of a chain started for a job (a cut a person opened: its
-- prepare, convert, extract, derive, evaluate…), in the shape a schedule's
-- fire keeps them (`{"steps": [...]}`), so its notification counts them;
-- none for chains started before.
ALTER TABLE quality.chain_starts ADD COLUMN steps jsonb;
