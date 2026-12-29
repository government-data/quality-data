-- Which engine a SQL source reaches is asked best effort (2026-12-28):
-- when its listing's `engine` statement fails (a login without the right,
-- an engine version without the function) the listing is kept, the
-- identity is left unknown and the next listings no longer ask it, until
-- the source's connection is saved again. Such a source's row has no
-- `engine_id` nor `label` and says why in `unread` (the run's error class).
ALTER TABLE quality.source_engines
    ALTER COLUMN engine_id DROP NOT NULL,
    ALTER COLUMN label DROP NOT NULL,
    ADD COLUMN unread text;

ALTER TABLE quality.source_engines
    ADD CONSTRAINT source_engines_read_or_unread CHECK (
        (engine_id IS NOT NULL AND label IS NOT NULL AND unread IS NULL)
        OR (engine_id IS NULL AND label IS NULL AND unread IS NOT NULL));

-- A PostgreSQL source's identity no longer carries the port (a physical
-- replica shares its primary's system identifier and database: the same
-- data, told as such): asked again by its next listing.
DELETE FROM quality.source_engines e
 USING quality.sources s
 WHERE s.name = e.source AND s.driver = 'postgres';
