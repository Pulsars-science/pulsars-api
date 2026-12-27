-- The language a course is written in. French until now, and still the
-- default: `titre`, `description`, the chapters, lessons and exercises of a
-- course hold its text in this language, and `contenu_translations` the
-- other languages. A course written in English only is `en` with no
-- translation.
ALTER TABLE contenu.courses
    ADD COLUMN IF NOT EXISTS langue character varying(5) NOT NULL DEFAULT 'fr';

ALTER TABLE contenu.courses DROP CONSTRAINT IF EXISTS courses_langue_check;
ALTER TABLE contenu.courses
    ADD CONSTRAINT courses_langue_check CHECK (langue IN ('fr', 'en', 'es', 'ko', 'ru', 'zh'));
