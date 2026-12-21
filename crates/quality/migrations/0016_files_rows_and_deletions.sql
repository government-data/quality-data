-- Files read by landed order and content, never by a date (decision 0114,
-- amended 2026-12-21: a file's name, its date and when it landed are
-- provenance). A cut reads every accepted load of files, each name's
-- newest content from the newest load holding it.

-- A cut's picks are recorded before its files are converted (`key` empty
-- until then), so a failed run shows its own files; `seq` is where the
-- content was landed in order (the file landed last wins a key).
ALTER TABLE quality.file_picks ALTER COLUMN key DROP NOT NULL;
ALTER TABLE quality.file_picks ADD COLUMN seq bigint;

-- The files each extract of a files dataset read (`load`: the extract's
-- run, the `_load` of its rows), written when it is compiled: what later
-- cuts read across, and what `maintain` keeps.
CREATE TABLE quality.file_loads (
    dataset text NOT NULL,
    cut date NOT NULL,
    load text NOT NULL,
    name text NOT NULL,
    sha256 text NOT NULL,
    seq bigint NOT NULL,
    PRIMARY KEY (load, sha256)
);
CREATE INDEX file_loads_by_dataset ON quality.file_loads (dataset, cut);

-- Picks made before: the cut's last extract done read them.
INSERT INTO quality.file_loads (dataset, cut, load, name, sha256, seq)
SELECT p.dataset, p.cut, x.run, p.name, p.sha256,
       coalesce((SELECT max(f.seq) FROM quality.source_files f
                  WHERE f.name = p.name AND f.sha256 = p.sha256), 0)
  FROM quality.file_picks p
  CROSS JOIN LATERAL (
        SELECT b.run FROM quality.job_bundles b
          JOIN quality.job_reports r ON r.run = b.run
         WHERE b.kind = 'extract' AND r.state = 'done'
           AND b.dataset = p.dataset AND b.cut = p.cut
         ORDER BY r.received_at DESC, b.run DESC LIMIT 1) x
ON CONFLICT DO NOTHING;
UPDATE quality.file_picks p
   SET seq = (SELECT max(f.seq) FROM quality.source_files f
               WHERE f.name = p.name AND f.sha256 = p.sha256);

-- A files source deleted (ruling 2 of 2026-12-21): its rows here go at
-- once; its objects under `quality/landing/<source>/` (raw, converted,
-- rejects, its Hive metastore) are removed by the server, tried again
-- until none is left (`lake_done_at`). A same-named source is refused
-- while one is pending, so it starts empty.
CREATE TABLE quality.source_deletions (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    source text NOT NULL,
    driver text NOT NULL,
    prefix text NOT NULL,
    deleted_by text,
    deleted_at timestamp with time zone DEFAULT now() NOT NULL,
    objects_removed bigint DEFAULT 0 NOT NULL,
    tries integer DEFAULT 0 NOT NULL,
    next_try_at timestamp with time zone DEFAULT now() NOT NULL,
    last_error text,
    lake_done_at timestamp with time zone
);
CREATE UNIQUE INDEX source_deletions_pending ON quality.source_deletions (source)
    WHERE lake_done_at IS NULL;
