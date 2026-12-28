-- Records have owners (decision 0112, expand): the advisors become a
-- generic owners directory. New tables under the new names, every row of
-- the old ones copied; the campaign tables gain the new columns beside
-- the old ones, which the code still writes (the old columns are in their
-- primary keys) until a later version's contract migration drops them.
-- From this version on the code reads only the new tables and columns.

CREATE TABLE quality.owners (
    code text PRIMARY KEY,
    email text,
    group_code text,
    name text,
    active boolean,
    run text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE INDEX owners_email ON quality.owners (email);

INSERT INTO quality.owners (code, email, group_code, active, run, updated_at)
    SELECT code, email, office, active, run, updated_at FROM quality.advisors;

-- A person's link to an owner code: by e-mail, or an administrator's
-- override (`admin`, the code none: linked to none).
CREATE TABLE quality.person_owners (
    account text PRIMARY KEY,
    owner text,
    source text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT person_owners_check CHECK ((source = 'admin') OR (owner IS NOT NULL)),
    CONSTRAINT person_owners_source_check CHECK (source IN ('email', 'admin'))
);

INSERT INTO quality.person_owners (account, owner, source, updated_at)
    SELECT account, advisor, source, updated_at FROM quality.person_advisors;

-- The groups a group supervisor reads.
CREATE TABLE quality.group_supervisors (
    account text NOT NULL,
    group_code text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (account, group_code)
);

INSERT INTO quality.group_supervisors (account, group_code, created_at)
    SELECT account, office, created_at FROM quality.supervisor_offices;

-- An owner's codes delegated to another person until a day.
CREATE TABLE quality.owner_delegations (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    owner text NOT NULL,
    delegate text NOT NULL,
    until date NOT NULL,
    reason text NOT NULL,
    created_by text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    revoked_by text,
    revoked_at timestamp with time zone,
    CONSTRAINT owner_delegations_revoked_check
        CHECK ((revoked_at IS NULL) = (revoked_by IS NULL))
);

CREATE UNIQUE INDEX owner_delegations_live
    ON quality.owner_delegations (owner, delegate) WHERE revoked_at IS NULL;

INSERT INTO quality.owner_delegations
    (id, owner, delegate, until, reason, created_by, created_at, revoked_by, revoked_at)
    SELECT id, advisor, delegate, until, reason, created_by, created_at, revoked_by, revoked_at
    FROM quality.advisor_delegations;

-- A campaign's owners: {kind: all | group, group | list, codes}.
ALTER TABLE quality.campaigns ADD COLUMN owners jsonb;

UPDATE quality.campaigns SET owners = CASE advisors->>'kind'
    WHEN 'office' THEN jsonb_build_object('kind', 'group', 'group', advisors->'office')
    WHEN 'list' THEN jsonb_build_object('kind', 'list', 'codes', advisors->'advisors')
    ELSE advisors END;

ALTER TABLE quality.campaign_deliveries ADD COLUMN owner text;
UPDATE quality.campaign_deliveries SET owner = advisor;
CREATE UNIQUE INDEX campaign_deliveries_owner
    ON quality.campaign_deliveries (campaign, key, owner);

ALTER TABLE quality.campaign_invitations ADD COLUMN owner text;
UPDATE quality.campaign_invitations SET owner = advisor;
CREATE UNIQUE INDEX campaign_invitations_owner
    ON quality.campaign_invitations (campaign, owner);

ALTER TABLE quality.campaign_progress ADD COLUMN owner text;
UPDATE quality.campaign_progress SET owner = advisor;
CREATE UNIQUE INDEX campaign_progress_owner
    ON quality.campaign_progress (campaign, dataset, owner);
