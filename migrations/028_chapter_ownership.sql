-- 028_chapter_ownership.sql
-- Bonus rows ('00' prologue, non-numeric special, duplicate number) are
-- excluded from the uniqueness rule and from the read-progress ratio:
--   is_bonus : excluded from the unique index and from the main read ratio
--
-- The full UNIQUE (provider, external_id, chapter_number) from 012 is replaced
-- by a PARTIAL unique index over main rows only (WHERE NOT is_bonus), otherwise
-- a bonus duplicating a main number could not be stored at all. Writers must
-- therefore say ON CONFLICT (provider, external_id, chapter_number)
-- WHERE NOT is_bonus to infer that index.

ALTER TABLE series_chapters
    ADD COLUMN IF NOT EXISTS is_bonus BOOLEAN NOT NULL DEFAULT FALSE;

COMMENT ON COLUMN series_chapters.is_bonus IS
    'bonus chapter (prologue, special, duplicate number) - excluded from the unique index and from the read ratio';

ALTER TABLE series_chapters
    DROP CONSTRAINT IF EXISTS series_chapters_provider_external_id_chapter_number_key;

CREATE UNIQUE INDEX IF NOT EXISTS series_chapters_main_unique
    ON series_chapters (provider, external_id, chapter_number)
    WHERE NOT is_bonus;
