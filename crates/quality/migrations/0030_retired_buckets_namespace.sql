-- A retired layers bucket's gold namespace dropped with its views
-- (`namespace_dropped_at`), after its tables (`gold_dropped_at`): the views
-- keep the namespace, and the core never unmarks a bucket with one. Rows
-- whose gold went before this column are looked at again.
ALTER TABLE quality.retired_layers_buckets ADD COLUMN namespace_dropped_at timestamptz;
