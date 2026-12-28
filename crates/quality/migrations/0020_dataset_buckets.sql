-- Layers per bucket (decision 0114, amendment of 2026-12-22, later): the
-- bucket a dataset's layers (bronze, silver, the files' rejects and its
-- gold rows) live in, when it is not the platform's `qd-lake`. Written
-- when the dataset is first mapped or prepared; never changed while the
-- dataset exists (a mapping naming another bucket is refused); removed
-- when the dataset is deleted for good, which frees the name. No row:
-- `qd-lake`.
CREATE TABLE quality.dataset_buckets (
    dataset text PRIMARY KEY,
    bucket text NOT NULL
        CHECK (bucket ~ '^[a-z0-9][a-z0-9-]{1,61}[a-z0-9]$' AND bucket NOT LIKE 'qd-%'),
    chosen_at timestamp with time zone DEFAULT now() NOT NULL,
    chosen_by text
);
CREATE INDEX dataset_buckets_by_bucket ON quality.dataset_buckets (bucket);
