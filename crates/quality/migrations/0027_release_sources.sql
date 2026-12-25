-- The source files a configuration release carries (`catalog/sources/
-- <s>.yaml`, quality-sdk decision 0025, point 4), as received: their text,
-- by name. "Cambios por exportar" writes a source's `monitoring:` edited
-- here (decision 0115) back into that file. Declarations only: never a
-- secret (a release that carries one is refused before it is kept).
ALTER TABLE quality.configuration_releases ADD COLUMN sources jsonb;
