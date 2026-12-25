-- A layers bucket whose leftovers an administrator deleted (no dataset
-- lives there): left out of gold's install, so every bucket's views stop
-- reading it; its gold tables are dropped once an install done without
-- it (`gold_dropped_at`). A dataset recorded in it again takes it back.
CREATE TABLE quality.retired_layers_buckets (
    bucket text PRIMARY KEY,
    retired_at timestamptz DEFAULT now() NOT NULL,
    retired_by text,
    gold_dropped_at timestamptz
);
