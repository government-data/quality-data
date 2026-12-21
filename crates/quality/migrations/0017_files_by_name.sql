-- contract: v1.4.3 no longer uses it
-- A file is its name (decision 0114, ruling 11): content another file
-- holds too is loaded under each name, so a cut's picks, its loads and
-- the conversions (whose rows' `_file` names the file) are keyed by name
-- as well as content. Every row before this has one name per content,
-- so the wider keys hold them all. v1.4.3 has none of these tables, and
-- the ON CONFLICTs written since name no constraint.
ALTER TABLE quality.file_conversions
    DROP CONSTRAINT file_conversions_pkey,
    ADD PRIMARY KEY (source, series, part, sha256, fingerprint, name);
ALTER TABLE quality.file_picks
    DROP CONSTRAINT file_picks_pkey,
    ADD PRIMARY KEY (dataset, cut, name, sha256);
ALTER TABLE quality.file_loads
    DROP CONSTRAINT file_loads_pkey,
    ADD PRIMARY KEY (load, name, sha256);
