-- Which database engine each SQL source reaches, as its own listing last
-- asked it (`quality::source_engine`): what is compared (`engine_id`,
-- trimmed, lower case) and the engine's own name (`label`). Two sources
-- with the same driver and `engine_id` are warned about, never refused.
-- None before a source's first listing that asked it, or when its fields
-- changed since.
CREATE TABLE quality.source_engines (
    source text PRIMARY KEY REFERENCES quality.sources(name) ON DELETE CASCADE,
    engine_id text NOT NULL,
    label text NOT NULL,
    read_at timestamp with time zone DEFAULT now() NOT NULL
);
