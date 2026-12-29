-- A setup the orchestrator is asked to forget (decision 0090, point 2;
-- ruling 66): what its step made is gone (a dataset's lake tables
-- deleted, a source's Trino catalog dropped), so the next chain naming
-- its key (`dataset:<d>`, `source:<key>`) runs it again even with the
-- fingerprint last done. Asked at the deletion, sent until the
-- orchestrator takes it; a setup done after `asked_at` is kept there.
CREATE TABLE quality.setup_forgets (
    key text PRIMARY KEY CHECK (length(key) BETWEEN 1 AND 300),
    asked_at timestamptz NOT NULL DEFAULT now(),
    done_at timestamptz
);

-- The datasets deleted for good before: their prepare's fingerprint may
-- still be there, so one made again with the same columns would skip it.
INSERT INTO quality.setup_forgets (key, asked_at)
SELECT 'dataset:' || dataset, max(deleted_at)
  FROM quality.dataset_deletions WHERE mode = 'all'
 GROUP BY dataset
ON CONFLICT DO NOTHING;
