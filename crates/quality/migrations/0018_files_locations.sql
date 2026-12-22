-- A files source's raw files may be in a bucket (decision 0114, amendment
-- of 2026-12-22): a data bucket of the lake or an S3-compatible store,
-- read in place. Each cut lists the bucket's prefix: a file is known by
-- its object's ETag, size and time (its SHA-256 computed when read); a
-- file no longer in the bucket is recorded as gone, never silently, and
-- its loaded rows stay. Names, sizes and counts only: never a value.

-- How a file came (`landed` through the platform, `listed` from its
-- source's bucket), the object as listed then, and when it was found
-- gone from the bucket.
ALTER TABLE quality.source_files
    ADD COLUMN origin text DEFAULT 'landed' NOT NULL CHECK (origin IN ('landed', 'listed')),
    ADD COLUMN etag text,
    ADD COLUMN modified_at timestamp with time zone,
    ADD COLUMN gone_at timestamp with time zone;
ALTER TABLE quality.source_files DROP CONSTRAINT source_files_state_check;
ALTER TABLE quality.source_files
    ADD CONSTRAINT source_files_state_check CHECK (state IN ('current', 'replaced', 'gone'));

-- Each listing of a source's bucket: when, for which run (or the person
-- who asked from the files dialog), what it found (new, changed, gone,
-- back, unchanged, skipped and the sub-folders under the prefix), or why
-- the bucket could not be listed.
CREATE TABLE quality.source_listings (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    source text NOT NULL,
    listed_at timestamp with time zone DEFAULT now() NOT NULL,
    run text,
    listed_by text,
    counts jsonb DEFAULT '{}'::jsonb NOT NULL,
    skipped jsonb DEFAULT '[]'::jsonb NOT NULL,
    error text
);
CREATE INDEX source_listings_by_source ON quality.source_listings (source, listed_at DESC);
