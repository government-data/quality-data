-- An approved campaign withdrawn by a steward: it notifies no more (its
-- queued e-mails are not sent), its progress is no longer written, and it
-- stays with what it notified and who withdrew it, when and why. Only an
-- approved campaign is withdrawn; a withdrawn one does not come back.
ALTER TABLE quality.campaigns
    ADD COLUMN withdrawn_by text,
    ADD COLUMN withdrawn_at timestamp with time zone,
    ADD COLUMN withdrawn_reason text;

ALTER TABLE quality.campaigns DROP CONSTRAINT campaigns_state_check;
ALTER TABLE quality.campaigns ADD CONSTRAINT campaigns_state_check
    CHECK (state = ANY (ARRAY['draft'::text, 'approved'::text, 'withdrawn'::text]));
ALTER TABLE quality.campaigns ADD CONSTRAINT campaigns_withdrawn_check
    CHECK ((state = 'withdrawn') = (withdrawn_at IS NOT NULL));
