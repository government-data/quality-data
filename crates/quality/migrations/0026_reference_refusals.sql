-- A cut whose evaluate-stage step (`domains`, `directory`, `evaluate`)
-- was refused because the day's cut of a dataset its rules read was
-- missing, running or failed says which dataset (2026-12-25: a clientes
-- cut whose `domains` job was refused `reference_cut_missing` showed
-- "failed at extract: the engine ended…"). One row per cut, the last
-- refusal; gone with the dataset. Names only.
CREATE TABLE quality.reference_refusals (
    dataset text NOT NULL,
    cut date NOT NULL,
    class text NOT NULL,
    reference text NOT NULL,
    refused_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (dataset, cut)
);

-- The step a failed cut failed at also sees the steps a chain runs beside
-- the four it names: the source's fingerprint with extract, the e-mail
-- domains and the owners' directory with evaluate.
CREATE OR REPLACE FUNCTION quality.cut_failed_step() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'pg_temp'
    AS $$
DECLARE
    last record;
BEGIN
    NEW.failed_step := NULL;
    NEW.failed_class := NULL;
    SELECT a.kind, a.class, a.done INTO last
      FROM (SELECT b.kind, r.error_class AS class, r.state = 'done' AS done,
                   b.created_at AS at
              FROM quality.job_bundles b
              LEFT JOIN quality.job_reports r ON r.run = b.run
             WHERE b.dataset = NEW.dataset
               AND (b.cut = NEW.cut AND b.kind IN ('convert', 'fingerprint', 'extract', 'derive',
                                                   'domains', 'directory', 'evaluate')
                    OR b.cut IS NULL AND b.kind = 'prepare')
            UNION ALL
            SELECT x.kind, x.class, false, x.refused_at
              FROM quality.bundle_refusals x
             WHERE x.dataset = NEW.dataset
               AND (x.cut = NEW.cut AND x.kind IN ('fingerprint', 'extract', 'derive',
                                                   'domains', 'directory', 'evaluate')
                    OR x.cut IS NULL AND x.kind = 'prepare')) a
     ORDER BY a.at DESC
     LIMIT 1;
    -- A last step that ended done did not fail: the cut failed before the
    -- next one was asked, and says no step.
    IF FOUND AND last.done IS NOT TRUE THEN
        NEW.failed_step := CASE last.kind
            WHEN 'fingerprint' THEN 'extract'
            WHEN 'domains' THEN 'evaluate'
            WHEN 'directory' THEN 'evaluate'
            ELSE last.kind END;
        NEW.failed_class := last.class;
    END IF;
    RETURN NEW;
END;
$$;
