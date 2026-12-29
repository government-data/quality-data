-- Core decision 0114 (local), the user's rulings of 2026-12-28: an
-- entity's configuration release loaded from Settings, chosen and in
-- stages. A release received to be staged keeps its whole body here
-- (`contents`); `config/upstream` takes only what each stage loads, so
-- `main` differs from the release only by the items still pending or set
-- aside, which the page lists.
ALTER TABLE quality.configuration_releases
    DROP CONSTRAINT configuration_releases_state_check;
ALTER TABLE quality.configuration_releases
    ADD CONSTRAINT configuration_releases_state_check CHECK (state = ANY (ARRAY[
        'pending_approval'::text, 'applied'::text, 'refused'::text, 'superseded'::text,
        'discarded'::text, 'restored'::text, 'staged'::text]));
ALTER TABLE quality.configuration_releases
    ADD COLUMN contents jsonb,
    ADD COLUMN dashboards_requested_at timestamp with time zone;

-- Each item of a staged release a person loaded or set aside; an item
-- without a row is pending.
CREATE TABLE quality.config_release_items (
    version text NOT NULL REFERENCES quality.configuration_releases (version) ON DELETE CASCADE,
    item text NOT NULL,
    state text NOT NULL CHECK (state IN ('loaded', 'set_aside')),
    stage integer,
    by_account text NOT NULL,
    at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (version, item)
);

-- A stage: the items a person chose, and where loading them ended.
CREATE TABLE quality.config_stages (
    version text NOT NULL REFERENCES quality.configuration_releases (version) ON DELETE CASCADE,
    n integer NOT NULL,
    items text[] NOT NULL,
    state text NOT NULL CHECK (state IN ('conflicts', 'loaded', 'abandoned', 'undone')),
    conflicts jsonb DEFAULT '[]'::jsonb NOT NULL,
    upstream_before text,
    main_commit text,
    by_account text NOT NULL,
    request_id text,
    at timestamp with time zone DEFAULT now() NOT NULL,
    closed_by text,
    closed_at timestamp with time zone,
    PRIMARY KEY (version, n)
);
