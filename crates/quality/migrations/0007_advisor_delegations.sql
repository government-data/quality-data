-- An advisor's codes delegated to another person until a day (an
-- administrator's decision): the delegate reads those codes' rows as the
-- advisor does and gets a copy of the advisor's campaign e-mails while the
-- delegation lasts. Revoked or past its day, it no longer holds; it stays
-- with who made and who revoked it.
CREATE TABLE quality.advisor_delegations (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    advisor text NOT NULL,
    delegate text NOT NULL,
    until date NOT NULL,
    reason text NOT NULL,
    created_by text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    revoked_by text,
    revoked_at timestamp with time zone,
    CONSTRAINT advisor_delegations_revoked_check
        CHECK ((revoked_at IS NULL) = (revoked_by IS NULL))
);

-- One live delegation of a code to a person.
CREATE UNIQUE INDEX advisor_delegations_live
    ON quality.advisor_delegations (advisor, delegate) WHERE revoked_at IS NULL;
