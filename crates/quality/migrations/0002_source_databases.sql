-- A source is a server whose databases are read one Trino catalog each
-- (decision 0108): the source's own database is its catalog `src_<source>`,
-- as before; every other database a mapping names or a person opens gets
-- `src_<key>`, its key made of the source and the database in Trino's
-- names (what the job runners take as a job's source).

-- Each catalog of a database other than the source's own: its key, the
-- source and the database as the server names it.
CREATE TABLE quality.source_catalogs (
    key text PRIMARY KEY CHECK (key ~ '^[a-z][a-z0-9_]{0,62}$'),
    source text NOT NULL REFERENCES quality.sources(name) ON DELETE CASCADE,
    database text NOT NULL CHECK (length(database) BETWEEN 1 AND 128),
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    UNIQUE (source, database)
);

-- The last listing of such a database, as quality.source_tables keeps the
-- source's own.
CREATE TABLE quality.catalog_tables (
    key text PRIMARY KEY REFERENCES quality.source_catalogs(key) ON DELETE CASCADE,
    job uuid NOT NULL,
    asked_at timestamp with time zone NOT NULL,
    listed_at timestamp with time zone DEFAULT now() NOT NULL,
    tables jsonb NOT NULL,
    truncated boolean DEFAULT false NOT NULL
);

-- The databases a source's login may read, as its last listing found them
-- (names only), to show the ones no mapping reads, listed when opened.
CREATE TABLE quality.source_databases (
    source text PRIMARY KEY REFERENCES quality.sources(name) ON DELETE CASCADE,
    databases jsonb NOT NULL,
    listed_at timestamp with time zone DEFAULT now() NOT NULL
);
