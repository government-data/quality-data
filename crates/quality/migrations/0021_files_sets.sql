-- Sets of files and their format versions (decision 0114, amendment of
-- 2026-12-24). A set is a saved layout's rule (folder and name pattern);
-- each file it takes is checked against its format as soon as it is
-- listed or landed, and one whose structure differs is held out of every
-- cut until a person accepts the change (a new version of the format:
-- older files keep reading with theirs) or discards the file. Names,
-- codes and columns' names only: never a value.

-- What a cut does with a file whose structure changed: `skip` it (the cut
-- goes on with the others) or `stop` the cut.
ALTER TABLE quality.source_file_layouts
    ADD COLUMN on_change text DEFAULT 'skip' NOT NULL CHECK (on_change IN ('skip', 'stop'));

-- Each version of a set's format: how its files are read. The set's own
-- row (`source_file_layouts.layout`) is its table: every version's
-- columns. A file is converted under its version (`fingerprint`, as
-- `file_conversions` keys it).
CREATE TABLE quality.source_file_layout_versions (
    source text NOT NULL,
    series text NOT NULL,
    part text NOT NULL,
    version integer NOT NULL CHECK (version > 0),
    layout jsonb NOT NULL,
    fingerprint text NOT NULL,
    from_file text,
    saved_by text NOT NULL,
    saved_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (source, series, part, version)
);

-- Every saved layout is its set's first version (its fingerprint the
-- same: the conversions made stay valid).
INSERT INTO quality.source_file_layout_versions
    (source, series, part, version, layout, fingerprint, from_file, saved_by, saved_at)
SELECT source, series, part, 1, layout, fingerprint, detected_from, saved_by, saved_at
  FROM quality.source_file_layouts;

-- A file's verdict in a set: it `matches` a version, its structure
-- `changed` (what, `change`), a person `accepted` it (read under
-- `version`) or `discarded` it (never read).
CREATE TABLE quality.file_checks (
    source text NOT NULL,
    series text NOT NULL,
    part text NOT NULL,
    name text NOT NULL,
    sha256 text NOT NULL,
    state text NOT NULL CHECK (state IN ('matches', 'changed', 'accepted', 'discarded')),
    version integer,
    change jsonb,
    checked_at timestamp with time zone DEFAULT now() NOT NULL,
    resolved_by text,
    resolved_at timestamp with time zone,
    PRIMARY KEY (source, series, part, name, sha256)
);
CREATE INDEX file_checks_by_state ON quality.file_checks (source, state);

-- A file a cut held out (its structure changed): listed with the cut's
-- files, never loaded (`key` stays empty).
ALTER TABLE quality.file_picks ADD COLUMN held jsonb;
