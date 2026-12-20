-- Deleting a mapped table (decision 0113): each deletion, by mode.
-- `keep` (to map it again): its mapping and rules leave `main`, its
-- schedules are switched off (`schedules`, so a restore switches the same
-- back on), its cuts, results and lake data stay; `catalog_commit` is the
-- `main` commit a restore reads the kept files from. `all` (for good):
-- everything goes; its gold rows by a `retract` job of the dataset, tried
-- again until done (`gold_done_at`).
CREATE TABLE quality.dataset_deletions (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    dataset text NOT NULL,
    mode text NOT NULL,
    catalog_commit text,
    schedules uuid[] DEFAULT '{}'::uuid[] NOT NULL,
    deleted_by text,
    deleted_at timestamp with time zone DEFAULT now() NOT NULL,
    restored_at timestamp with time zone,
    gold_done_at timestamp with time zone,
    CONSTRAINT dataset_deletions_mode_check CHECK (mode = ANY (ARRAY['keep'::text, 'all'::text]))
);

CREATE INDEX dataset_deletions_dataset ON quality.dataset_deletions (dataset, deleted_at DESC);

-- A dataset's gold rows removed when it is deleted for good: job kind
-- `retract` (of the dataset, no cut), handed to the orchestrator.
ALTER TABLE quality.jobs DROP CONSTRAINT jobs_kind_check;
ALTER TABLE quality.jobs ADD CONSTRAINT jobs_kind_check
    CHECK (kind = ANY (ARRAY['map'::text, 'extract'::text, 'evaluate'::text, 'test_rule'::text,
        'maintain'::text, 'tables'::text, 'lake_tables'::text, 'records'::text, 'query'::text,
        'entity_key'::text, 'catalog'::text, 'install'::text, 'slas'::text,
        'campaign_progress'::text, 'dataset_dashboard'::text, 'retract'::text]));
