-- A key check's counts (decision 0111, the map form's key): how unique a
-- chosen key is, one row per check job, kept for its asker an hour.
-- Counts only: never a key or a value.
CREATE TABLE quality.key_checks (
    job uuid PRIMARY KEY REFERENCES quality.jobs (id) ON DELETE CASCADE,
    records bigint NOT NULL,
    keyless bigint NOT NULL,
    repeated_keys bigint NOT NULL,
    repeated_records bigint NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);
