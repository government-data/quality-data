-- The map form (decision 0111).
--
-- A map job's sample, kept until the person publishes the form: the job
-- ends `done` as before, its table's profile (counts, never a value) here;
-- `published_at` once the dataset was written from it.
CREATE TABLE quality.map_samples (
    job uuid PRIMARY KEY REFERENCES quality.jobs (id) ON DELETE CASCADE,
    dataset text NOT NULL,
    profile jsonb NOT NULL,
    published_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE INDEX map_samples_dataset ON quality.map_samples (dataset);

-- The map form's documents a configuration release carries
-- (`catalog/dimensions.yaml`, `catalog/governed.yaml`), by release; the
-- form reads the newest applied release's.
CREATE TABLE quality.configuration_documents (
    version text NOT NULL,
    path text NOT NULL,
    body text NOT NULL,
    received_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (version, path),
    CONSTRAINT configuration_documents_path CHECK
        (path = ANY (ARRAY['catalog/dimensions.yaml'::text, 'catalog/governed.yaml'::text]))
);

-- What left the installation as an export to the entity's configuration
-- (decision 0111, point 6): the datasets and files with their sha256, the
-- `main` commit, who and when. No file's text.
CREATE TABLE quality.config_exports (
    id uuid PRIMARY KEY,
    main_commit text NOT NULL,
    datasets text[] NOT NULL,
    files jsonb NOT NULL,
    by_account text,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

-- A dataset's own dashboard written to gold at once on a change (decision
-- 0111, point 5): job kind `dataset_dashboard`, beside `campaign_progress`.
ALTER TABLE quality.jobs DROP CONSTRAINT jobs_kind_check;
ALTER TABLE quality.jobs ADD CONSTRAINT jobs_kind_check
    CHECK (kind = ANY (ARRAY['map'::text, 'extract'::text, 'evaluate'::text, 'test_rule'::text,
        'maintain'::text, 'tables'::text, 'lake_tables'::text, 'records'::text, 'query'::text,
        'entity_key'::text, 'catalog'::text, 'install'::text, 'slas'::text,
        'campaign_progress'::text, 'dataset_dashboard'::text]));
