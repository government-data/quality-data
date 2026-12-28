-- Until when a cut may still wait for what it waits for (its reason in
-- `cut_waits`): a cut a person opened, from its extraction's queuing; a
-- schedule's fire, from its fire time; past it the cut goes on anyway.
-- The cuts' dialog shows it beside the wait. None for waits noted before.
ALTER TABLE quality.cut_waits ADD COLUMN until timestamp with time zone;
