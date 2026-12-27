# Languages section

`pulsars.science/langues` teaches foreign languages: Mandarin (vocabulary
by HSK level, writing), English (vocabulary by CEFR level, grammar topics)
and Korean (the Hangul letters, then themed levels of beginner words with
their Revised Romanization).
The front end is the `pulsars-langues` repository (Vue 3 + Vite, static,
served by nginx under `/langues/`, like the games under `/jeux/`). This API
serves its content.

## Data

Schema `langues`, written by this API only, created with the others by
`deploy/sql/roles.sql` and `migrations/20261101000000_schema.sql`.

| Table | Content |
|---|---|
| `languages` | One row per language taught: BCP 47 `code` (`zh`), `native_name` (`中文`), ISO 15924 `script` (`Hans`), `reading_system` (`pinyin`, or null), `countries` (ISO 3166-1 codes where it is spoken, `{CN,TW,SG}`), `position`, `published`. |
| `levels` | The levels of a language, in `position` order: `slug` (`hsk-1`), `framework` (`HSK`, `CECRL`…). |
| `words` | The words of a level, in `position` order: `text` (`你`), `reading` (`nǐ`), `meaning`. |
| `topics` | The grammar topics of a language, in `position` order: `slug` (`on-in`), `title`, `description`, `choices` (the words a blank takes, `{on,in}`), `lesson` (per interface language, a list of sections `{title, text, examples: [{text, note}]}`). |
| `topic_exercises` | The sentences of a topic, in `position` order: `sentence` with one blank `___`, `answer` (one of the choices), `phrase` (`on holiday`), `explanation`. |

Interface texts (`name`, `title`, `description`, `meaning`, `lesson`,
`explanation`) are JSON objects
keyed by interface language, French required (`{"fr": "…", "en": "…"}`).
Adding an interface language needs no schema change: only the `?lang=`
values of the API (today `fr` and `en`; Russian readers get French).

A new language taught is a new `languages` row with its levels and words,
added by a new migration until the site has an editor for it. Unpublished
languages are invisible to the API.

## Endpoints

Public content, same rules as the courses (`contract/README.md`): any
origin, ETags, `Cache-Control: public, max-age=300`, `?lang=fr|en` with
per-field fallback to French. See `contract/openapi.yaml`, tag `languages`.

- `GET /v1/languages`: published languages, with level and word counts.
- `GET /v1/languages/{code}`: one language, its levels and its topics.
- `GET /v1/languages/{code}/levels/{level}`: one level, all its words, and
  the previous and next levels.
- `GET /v1/languages/{code}/topics/{topic}`: one grammar topic, its lesson
  and all its sentences (200 for `en/on-in`), and the previous and next
  topics. The front end draws the game's questions from them.

## Statistics

The front end posts what learners do to `POST /v1/languages/events`, and
the site's admin dashboard reads the sums from
`GET /v1/admin/languages/stats` (session), like the game's;
`GET /v1/languages/admin/stats` gives the same to an admin game token,
server to server. See `contract/openapi.yaml`.

- `lesson.completed`: level, score, right answers out of questions,
  duration, ids of the missed words.
- `writing.completed`: level, character, `trace` (over the model) or
  `memory`, mistakes.

Rows go to `langues.events`. They are anonymous: `learner` is a random UUID
the browser draws once (one person on two devices counts twice); no
account, no IP address, no user agent. The posting origin must be in
`CORS_ALLOWED_ORIGINS` (`https://pulsars.science` in production).

## Brains

A signed-in member also earns brains for a lesson finished
(`contract/brains.md` §2): the front end gets a game token
(`POST /v1/auth/token`) and posts `{language, level, attempt}` to
`POST /v1/languages/me/lessons`, beside the anonymous event above, which it
still sends. 5 brains a lesson, no daily cap; `attempt`, a UUID
drawn once per lesson finished, makes a retry pay once. The two calls are
not linked: the statistics stay anonymous.

## Later

Progress of each member (words learnt, reviews) will live in `langues` too,
behind a game token, like `/v1/game/me`. Only the brains are tied to an
account so far.
