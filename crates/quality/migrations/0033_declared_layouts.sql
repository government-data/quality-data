-- A files source's layouts declared by a configuration release (decision
-- 0114, amendment of 2026-12-27, ruling 8): `catalog/sources/<s>/layouts/
-- <series>.yaml`, one row per part, kept as the newest release declaring
-- it wrote it. Applied to the source's saved layouts once that release is
-- applied and the source exists (a changed format a new version, as a
-- person's save); `applied` is the fingerprint last applied, so a release
-- applied again changes nothing. Removed with its source.
CREATE TABLE quality.declared_layouts (
    source text NOT NULL,
    series text NOT NULL,
    part text NOT NULL,
    folder text NOT NULL,
    pattern text,
    layout jsonb NOT NULL,
    fingerprint text NOT NULL,
    version text NOT NULL,
    declared_at timestamp with time zone DEFAULT now() NOT NULL,
    applied text,
    PRIMARY KEY (source, series, part)
);
