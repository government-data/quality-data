-- Two open points of the declarative file layouts (decision 0114,
-- amendment of 2026-12-27):
--
-- `file_checks.checker`: the build of the checker that took a file's
-- verdict (`quality_files::CHECKER`, its sources' fingerprint). A
-- `matches` or `changed` verdict taken by another build is taken again
-- (on start and with every listing); `accepted` and `discarded` are a
-- person's and stay. Verdicts taken before it say '' (taken again once).
ALTER TABLE quality.file_checks ADD COLUMN checker text NOT NULL DEFAULT '';

-- `cuts.request_id`: the request that opened (or replaced) the cut when a
-- person asked for it (Run now, a map published, a schedule run by hand):
-- the platform's `X-Request-Id`, shown as the cut's reference. None for a
-- schedule's fire or a file's arrival.
ALTER TABLE quality.cuts ADD COLUMN request_id text;
