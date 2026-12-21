-- A file in the lake is a source (decision 0114). Names, contents and
-- counts only: never a value of a file.

-- Each arrival of a file on a files source (point 4): its name in its
-- landing folder, its content's SHA-256 and size, where it is in the lake,
-- who landed it (a service account's owner, and the service account). A
-- later arrival of the same name with other content replaces it (ruling 4).
CREATE TABLE quality.source_files (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    source text NOT NULL,
    folder text NOT NULL,
    name text NOT NULL,
    seq bigint GENERATED ALWAYS AS IDENTITY,
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    size bigint NOT NULL CHECK (size >= 0),
    key text NOT NULL,
    landed_by text NOT NULL,
    service_account text,
    landed_at timestamp with time zone DEFAULT now() NOT NULL,
    state text DEFAULT 'current' NOT NULL CHECK (state IN ('current', 'replaced')),
    UNIQUE (source, folder, name, sha256)
);
CREATE INDEX source_files_by_name ON quality.source_files (source, folder, name);

-- A series' layout (points 5 and 7): the part's columns and how its files
-- are read, each item detected or confirmed by a person; the listing of
-- the source's Hive catalog is made from it.
CREATE TABLE quality.source_file_layouts (
    source text NOT NULL,
    series text NOT NULL,
    part text NOT NULL,
    folder text NOT NULL,
    pattern text NOT NULL,
    layout jsonb NOT NULL,
    fingerprint text NOT NULL,
    detected_from text,
    saved_by text NOT NULL,
    saved_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (source, series, part)
);

-- A file converted under a layout (point 6): written once by content and
-- layout, with its counts (read, loaded, rejected, blank).
CREATE TABLE quality.file_conversions (
    source text NOT NULL,
    series text NOT NULL,
    part text NOT NULL,
    sha256 text NOT NULL,
    fingerprint text NOT NULL,
    name text NOT NULL,
    key text NOT NULL,
    rejects_key text,
    tally jsonb NOT NULL,
    converted_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (source, series, part, sha256, fingerprint)
);

-- The files a cut of a dataset reads (point 10), chosen by its `convert`
-- step: a later run of the same cut chooses again.
CREATE TABLE quality.file_picks (
    dataset text NOT NULL,
    cut date NOT NULL,
    run text NOT NULL,
    name text NOT NULL,
    sha256 text NOT NULL,
    key text NOT NULL,
    rejects_key text,
    correction boolean DEFAULT false NOT NULL,
    picked_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (dataset, cut, sha256)
);

-- A files cut's `convert` step (point 6) fails as its other steps do: the
-- cut names it with its class.
CREATE OR REPLACE FUNCTION quality.cut_failed_step() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'pg_temp'
    AS $$
DECLARE
    last record;
BEGIN
    NEW.failed_step := NULL;
    NEW.failed_class := NULL;
    SELECT a.kind, a.class, a.done INTO last
      FROM (SELECT b.kind, r.error_class AS class, r.state = 'done' AS done,
                   b.created_at AS at
              FROM quality.job_bundles b
              LEFT JOIN quality.job_reports r ON r.run = b.run
             WHERE b.dataset = NEW.dataset
               AND (b.cut = NEW.cut AND b.kind IN ('convert', 'extract', 'derive', 'evaluate')
                    OR b.cut IS NULL AND b.kind = 'prepare')
            UNION ALL
            SELECT x.kind, x.class, false, x.refused_at
              FROM quality.bundle_refusals x
             WHERE x.dataset = NEW.dataset
               AND (x.cut = NEW.cut AND x.kind IN ('extract', 'derive', 'evaluate')
                    OR x.cut IS NULL AND x.kind = 'prepare')) a
     ORDER BY a.at DESC
     LIMIT 1;
    -- A last step that ended done did not fail: the cut failed before the
    -- next one was asked, and says no step.
    IF FOUND AND last.done IS NOT TRUE THEN
        NEW.failed_step := last.kind;
        NEW.failed_class := last.class;
    END IF;
    RETURN NEW;
END;
$$;
