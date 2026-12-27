-- A files source's layout changes (decision 0114, amendment of 2026-12-27,
-- ruling 8 and 9): each save of a set's format by a person, the version it
-- made (a new version once a file of the set was converted under the one
-- before: older files keep theirs), and which items changed, as paths
-- (`columns.saldo.type.scale`), never a value. Append-only; removed with
-- its source.
CREATE TABLE quality.layout_changes (
    id bigserial PRIMARY KEY,
    source text NOT NULL,
    series text NOT NULL,
    part text NOT NULL,
    version integer NOT NULL CHECK (version > 0),
    new_version boolean NOT NULL,
    changed jsonb NOT NULL DEFAULT '[]'::jsonb,
    saved_by text NOT NULL,
    saved_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE INDEX layout_changes_by_set ON quality.layout_changes (source, series, part, saved_at DESC);
