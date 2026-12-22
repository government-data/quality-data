-- The source a dataset's picks and loads of files came from. Two sources
-- may hold a file of the same name and content (a series landed in one and
-- listed from a bucket by another): deleting one source forgets only its
-- own picks and loads, never another source's datasets'. Rows from before
-- keep it empty and are matched as before (name and content).
ALTER TABLE quality.file_picks ADD COLUMN source text;
ALTER TABLE quality.file_loads ADD COLUMN source text;

-- A converted pick's object is under its source's landing prefix.
UPDATE quality.file_picks
   SET source = split_part(key, '/', 3)
 WHERE key LIKE 'quality/landing/%/%';
UPDATE quality.file_loads l
   SET source = p.source
  FROM quality.file_picks p
 WHERE p.dataset = l.dataset AND p.cut = l.cut AND p.name = l.name
   AND p.sha256 = l.sha256 AND p.source IS NOT NULL;
