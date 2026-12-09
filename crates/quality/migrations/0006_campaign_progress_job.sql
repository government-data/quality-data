-- A campaign's numbers written at a cut already evaluated (job
-- `campaign_progress`): a campaign approved or started after the day's
-- cuts gets its numbers before its first e-mail, not at the next cut.
ALTER TABLE quality.jobs DROP CONSTRAINT jobs_kind_check;
ALTER TABLE quality.jobs ADD CONSTRAINT jobs_kind_check
    CHECK (kind = ANY (ARRAY['map'::text, 'extract'::text, 'evaluate'::text, 'test_rule'::text,
        'maintain'::text, 'tables'::text, 'lake_tables'::text, 'records'::text, 'query'::text,
        'entity_key'::text, 'catalog'::text, 'install'::text, 'slas'::text,
        'campaign_progress'::text]));
