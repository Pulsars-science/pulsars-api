# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.20.0] - 2027-01-01

### Upgrading

- Run `pulsars-api migrate`, then restart the service at once: brains amounts
  become `bigint` (`site.cerveaux_mouvements.montant`, the blackjack `bet` and
  `payout`, `site.member_brains.balance`). 0.19.1 and older cannot read the
  balance after it, so rolling back the binary needs the view back in `int`.

### Changed

- Casino: stakes up to 1 000 000 000 000 at the blackjack table without a
  ceiling (25 000 000 before) and at the roulette (50 000 000 before).

### Fixed

- A casino winning over 2 147 483 647 brains was not credited.

## [0.19.1] - 2026-12-31

### Changed

- `POST /v1/admin/brains/grants`: an admin gives up to 10 000 000 brains in
  one grant (100 000 before). A day of the login calendar still pays
  100 000 at most.

## [0.19.0] - 2026-12-31

### Upgrading

- Run `pulsars-api migrate` before restarting the service: a new table,
  `game.chess_games`, and `chess` accepted as a mode of `game.matches` and
  as a subject of `game.matches` and `game.ratings`.

### Added

- Online chess (`docs/chess-protocol.md`), on the WebSocket of the duels
  (`/v1/game/ws`): matchmaking per clock (ranked between accounts, casual
  between guests), private rooms, server clocks with increment, draw
  offers, resignation, 60 s to come back after a disconnection. The server
  checks every move with its own move generator. One Glicko-2 rating for
  every clock, `chess` in `GET /v1/game/leaderboard?subject=chess` and
  `GET /v1/game/me`. A finished game earns the XP of a duel; no brains, no
  seasons.
- `GET /v1/game/admin/stats` counts the chess games: `chess` in
  `live.matches` and in each day of `daily`.

## [0.18.0] - 2026-12-31

### Added

- The shared roulette table (`docs/contract/casino.md`): `GET
  /v1/casino/roulette/table` (long polling) and `POST
  /v1/casino/roulette/table/bets`. Every player sees the bets of the
  others and one number is drawn for all; stakes and winnings are written
  when it is drawn. `POST /v1/casino/roulette` is unchanged.
- `POST /v1/members/{pseudo}/brain-gifts`: a member gives 1 to 100000 of
  their brains to another, friend or not, by pseudo (reason `don`, key
  `don:<attempt>`, `docs/contract/brains.md` §2). 409 `insufficient_brains`
  over the giver's balance. `GET /v1/me/brains` names the other member of
  a gift in `pseudo`.

## [0.17.0] - 2026-12-31

### Added

- Blackjack: `split` (`POST /v1/casino/blackjack/tables/{id}/action`). Two
  first cards of the same value become two hands, each with the bet; a seat
  now carries `split` (the second hand) and `hand` (the one being played).
  Ledger keys `blackjack:<hand>:split` and `:double2`
  (`docs/contract/casino.md`).

## [0.16.0] - 2026-12-27

### Added

- `POST /v1/admin/certifications/{slug}/certificates`: an admin gives the
  certificate of a certification to a member (pseudo or e-mail, and the
  name to print), whatever their progress. 409 `already_certified` when the
  member has it.

## [0.15.0] - 2026-12-27

### Upgrading

- Run `pulsars-api migrate` before restarting the service: three new
  tables, `contenu.certifications`, `contenu.certification_courses` and
  `site.certificats`.
- Certificates are signed with the key of the game tokens
  (`JWT_SIGNING_KEY_FILE`). Keep that key: after a rotation, the
  certificates it signed can no longer be checked
  (`docs/contract/certifications.md` §3).

### Added

- Certifications (`docs/contract/certifications.md`): a path of courses a
  member goes through to take a certificate in their name, signed by the
  API (Ed25519). `GET /v1/certifications` and `/v1/certifications/{slug}`
  (with the member's standing), `POST
  /v1/certifications/{slug}/certificate`, `GET /v1/me/certificates`, and
  `GET /v1/certificates/{code}`, which anyone holding the code calls to
  check a certificate (revoked or not, signature valid or not).
- `/v1/admin/certifications` (list, create, read, replace, delete, publish,
  unpublish) and `PUT`/`DELETE /v1/admin/certificates/{code}/revocation`.
- Two exercise types. `paires`: two columns to match (`pairs` in
  `GET /v1/exercises/{id}`, `{"pairs": {…}}` as an attempt). `code`: a
  program to write (`code.language`, `code.starter`), which the site runs
  in the learner's browser and whose output the API grades (`{"code",
  "output"}`). The catalogue and `GET /v1/exercises` filter on both
  (`type=paires`, `type=code`); `content check` and `content translate`
  know them.

## [0.14.0] - 2026-12-27

### Upgrading

- Run `pulsars-api migrate` before restarting the service: `contenu.courses`
  gets `langue`, the language a course is written in (`fr` for every
  existing course).
- Run `pulsars-api migrate` before restarting the service: the login
  calendar is a new table, `site.calendrier_connexion`, with its 30 days.

### Added

- A course may be written in another language than French
  (`contenu.courses.langue`): `available_langs` lists that language and the
  course's translations, `available_in` counts it, and `content check` asks
  for no translation into it. `content translate` skips such courses.
- The login calendar (`docs/contract/brains.md` §2): `GET
  /v1/me/login-calendar` gives its days and where the member is, `POST
  /v1/me/login-calendar/claims` takes today's day and pays its brains
  (once per UTC day, ledger reason `connexion`; a day missed costs
  nothing, and the calendar starts again after its last day).
- `GET` and `PUT /v1/admin/login-calendar`: the admins read and replace
  the days (1 to 60, each 1 to 100000 brains, with an optional name).

### Changed

- A course, chapter, lesson or exercise asked in a language it does not
  have is served in English when it has an English text, and only then in
  the language the course is written in; `lang` says which. It used to fall
  back to French directly.

## [0.13.0] - 2026-12-27

### Added

- Korean (`ko`) as a site language: accepted as a profile locale, as a
  content language (`?lang=ko`), as a forum translation target and as a
  target of `content translate`. Mail, game and flash messages have no
  Korean text and fall back.
- `POST /v1/languages/me/lessons`: a signed-in member (game token) earns 5
  brains for each lesson finished in the languages section (no daily cap);
  the front end's `attempt` UUID makes a retry pay once (ledger reason
  `langue`). The anonymous `POST /v1/languages/events` does not change.
- `POST /v1/admin/brains/grants`: an admin gives 1 to 100000 brains to an
  account named by its pseudo (ledger reason `ajustement`, the admin's id
  in the details).
- `GET /v1/rewards`: `brains.language_lesson`.

## [0.12.0] - 2026-12-26

### Added

- `GET /v1/admin/stats`: `projects`, the audience (visitors and page views
  over 24 hours, 7 and 28 days and in all) of the server's other sites
  measured by the same Umami, declared in `UMAMI_PROJECTS`
  (`Name=website-id,…`); `available` false when Umami does not answer for
  one of them.

## [0.11.0] - 2026-12-13

### Upgrading

- Run `pulsars-api migrate` before restarting the service: Korean in the
  languages section (content only, no schema change).

### Added

- Korean (`ko`) in the languages section: the Hangul letters in 3 levels
  (vowels, consonants, double consonants and compound vowels), then 30
  themed levels of 25 beginner words, each with its Revised Romanization
  (`reading_system`: `romanisation`) and French and English meanings.
- `GET /v1/admin/stats`: `assistant_events`, what the site's study
  assistant counted over the period (the Umami events named
  `assistant-*`: openings, questions, links followed, accounts it
  brought); null when Umami does not answer.

### Changed

- The search (`q`) of `/v1/courses`, `/v1/exercises`, `/v1/exams`,
  `/v1/resources` and `/v1/news` no longer needs the exact text: every
  word must be found, in any order, whatever the case, the accents, the
  spaces and the punctuation (`alex net` finds « AlexNet », `algebre`
  finds « Algèbre »).

### Security

- `lettre` 0.11.26, which fixes RUSTSEC-2026-0665, RUSTSEC-2026-0666
  (a message body with very many line feeds kept a CPU core busy) and
  RUSTSEC-2026-0667.

## [0.10.0] - 2026-12-09

### Upgrading

- Run `pulsars-api migrate` before restarting the service: column
  `site.users.banner`.

### Added

- `PUT` / `DELETE /v1/me/banner`: the wide image at the top of a member's
  public profile, under the rules of the avatar (field `banner`, at most
  4 MiB and 6000 px a side, stored under `banners/`). `banner_url` in
  `GET /v1/members/{pseudo}` and `GET /v1/me/profile`.

## [0.9.1] - 2026-12-09

### Changed

- `POST /v1/auth/token` no longer answers `403 Onboarding required.`: a
  verified member gets a game token before the welcome questions. The games
  and the languages section showed such a member as signed out. The site
  now sends them to the questions on every page.

## [0.9.0] - 2026-12-09

### Upgrading

- Run `pulsars-api migrate` before restarting the service: tables
  `site.http_errors` and `site.http_routes`.

### Added

- `GET /v1/admin/stats`: `http.errors`, where the 5xx responses of the
  period came from. By method, route template and status: how many, day by
  day and by hour of the day, with the time and the path of the last one.
  Kept in `site.http_errors`, written every minute with the daily counts;
  errors answered before this release were only counted.
- `GET /v1/admin/stats`: `http.routes`, the traffic of each route over the
  period: requests, 5xx among them, mean and longest latency. Kept by day in
  `site.http_routes`.

## [0.8.0] - 2026-12-07

### Upgrading

- Run `pulsars-api migrate` before restarting the service: the English
  grammar and vocabulary, the HSK vocabulary and the casino table are
  migrations. The content migrations change nothing where the same SQL was
  already loaded by hand.

### Added

- The casino (`docs/contract/casino.md`): European roulette
  (`POST /v1/casino/roulette`) and multiplayer blackjack tables with bots
  (`/v1/casino/blackjack…`), played with brains. Table
  `game.casino_blackjack`.
- English in the languages section. Grammar first: tables
  `langues.topics` and `langues.topic_exercises`, the topic « On ou in ? »
  (a lesson in ten sections and 200 sentences to fill in, explained in
  French and English), `topics` and `topic_count` in `GET /v1/languages…`,
  and `GET /v1/languages/{code}/topics/{topic}`.
- English vocabulary: the 3000 most common words, translated into French,
  in 17 CEFR levels (A1 to B2).
- Mandarin: the HSK 1 to 6 vocabulary (4993 words) in 200 levels of about
  25 words, with pinyin and French and English meanings.
- English: a review level, « Les 3000 mots », with every word at once.
- `GET /v1/admin/courses/{slug}`: the original content of a course for an
  admin, drafts included (chapters, lessons, exercises with solutions).

### Changed

- `word_count` of a language counts distinct words, so a review level does
  not count its words twice.
- English: distinct French meanings for 22 near-synonyms (huge / enormous,
  town / city…), so that no two words of a level share one.

### Security

- Updated lettre (SMTP command injection, STARTTLS response injection),
  serde_json and curve25519-dalek, which had security advisories.

## [0.7.1] - 2026-11-21

### Upgrading

- Nothing to migrate: install the new archive and restart the service.

### Fixed

- Account mails carry a `Message-ID` on the sender's domain; spam filters
  scored them down without one.

## [0.7.0] - 2026-11-19

The ESGI space, the Pulsars+ subscription through Stripe, Spanish and
Mandarin Chinese, and the admin journal and dashboard series.

### Upgrading

- Still a **fresh install** for a server coming from the Laravel site
  (`docs/deployment.md`). From 0.6.0, `deploy-api` runs the new migrations
  (`esgi`, `esgi_access`, `subscriptions`, `spanish`, `chinese`); they only
  add tables, rows and roles.
- Then load the content translations, kept outside the repository:
  `psql -f contenu-espagnol.sql` and `psql -f contenu-chinois.sql`, as
  `pulsars_migrate`, after `import-content`.
- Deploy this release **before** a `pulsars-web` that offers Spanish or
  Chinese: the site asks for `?lang=es|zh` without a fallback.
- Optional: `STRIPE_SECRET_KEY`, `STRIPE_WEBHOOK_SECRET`,
  `STRIPE_PRICE_MONTHLY` (all three or none), `STRIPE_PRICE_YEARLY`,
  `STRIPE_RETURN_URL`. Unset, `/v1/billing/*` answers 503 and the site says
  the subscription is coming soon. The Stripe webhook endpoint is
  `https://api.pulsars.science/v1/billing/webhook`.
- `DEEPL_LANGUAGES` now defaults to `fr=FR,en=EN-GB,es=ES,ru=RU,zh=ZH-HANS`.

### Added

- The subscription, paid through Stripe (`/v1/billing/*`,
  `GET /v1/me/subscription`): Checkout for a verified member who waived the
  withdrawal period (kept in `site.checkout_sessions`), Stripe's billing
  portal for cancellation, and a signed webhook that copies each
  subscription into `site.subscriptions` and gives or takes the new
  `abonne` role. `STRIPE_*` variables; unset, the routes answer 503.
- The ESGI space (`/v1/esgi/*`): subjects, courses with quizzes,
  flashcards and PDF handouts, readable by verified @myskolae.fr accounts,
  site admins and members given the new `esgi` role (category `acces`, which
  any admin can grant); imports and deletions need the isolated `admin_esgi`
  role or a super admin.
- Spanish (`es`): `?lang=es` reads the Spanish translations of the content
  (falling back to French per object and per field, as English and Russian
  do), `es` is accepted as an account locale, for mails, for forum
  translations and in `content translate --lang es`
  (`DEEPL_LANGUAGES` gains `es=ES`). The flash questions and the game server
  speak Spanish too: `src/flash/es.json` (copy of the game's
  `src/i18n/es.json`), `DuelQuestion::es`, Spanish numbers (U+00A0
  thousands separator, decimal comma), guests named « Invitado ».
- Mandarin Chinese in simplified characters (`zh`), everywhere Spanish is:
  content (`?lang=zh`), account locale, mails, forum translations,
  `content translate --lang zh` (`zh=ZH-HANS` for DeepL), the flash
  questions (`src/flash/zh.json`, numbers grouped like English) and the game
  server (guests named « 访客 »).
- The admin dashboard (`GET /v1/admin/stats`) also gives `series.duels`,
  `series.pdf_downloads`, the API's own traffic by day (`http`: requests,
  5xx and p95 latency, kept in `site.http_daily` by every instance),
  the published content by subject (`catalog`) and the most viewed courses
  and exams (`top_content`, from `site.content_views`).
- `POST /v1/courses/{slug}/view`: the course page counts its views
  (`contenu.courses.vues` was never incremented).
- `GET /v1/admin/containers`: the containers' state, health, restarts, CPU
  and memory, read from the snapshot a root timer writes every minute
  (`deploy/podman/`, `PODMAN_SNAPSHOT_PATH`); the API never gets the
  Podman socket.
- `GET /v1/admin/game/leaderboard`: the game leaderboard for an admin's
  session (the site's relay refuses `/v1/game*`).
- The admin journal (`docs/privacy.md`): `POST /v1/telemetry/page-view`
  (only after consent, with a member or the `Pulsars-Visitor` id) and
  `POST /v1/consent` (proofs); security events written by the auth routes;
  a visitor's page views linked to the member when a session opens;
  `GET /v1/admin/people`, `/v1/admin/people/members/{id}`,
  `/v1/admin/people/visitors/{id}`, their `/events` timelines and
  `GET /v1/admin/activity`. New tables `site.page_views`,
  `site.security_events` and `site.consents`, purged daily past 13, 12 and
  25 months.

### Removed

- `POST /v1/auth/sessions` and `POST /v1/auth/password/reset` (service
  key): the Laravel site opened sessions and reset passwords itself;
  pulsars-web uses `oauth/resolve` and `reset-with-token`, and its relay
  refuses both.

### Security

- lettre 0.11.24: fixes RUSTSEC-2026-0560 (STARTTLS response injection) and
  the missing dot-stuffing after a bare LF or CR. The chrono "unmaintained"
  advisory (RUSTSEC-2026-0543, no safe upgrade) is ignored in `deny.toml`
  until a move to jiff or time.

## [0.6.0] - 2026-10-29

The API owns the database and every feature of the site: the Laravel site
is gone, replaced by `pulsars-web` (Nuxt), which calls the API from its
server.

### Upgrading

- **Fresh install only**, on a new server: see `docs/deployment.md`. There
  is no upgrade path from 0.5.0 or from the Laravel site's database; only
  its content is copied over (`pulsars-api import-content`,
  `deploy/sql/README.md`).
- New required variables in production: `JWT_SIGNING_KEY_FILE` and
  `JWT_SIGNING_KID` (`pulsars-api jwt-keygen`), `MESSAGES_KEY`
  (`openssl rand -base64 32`). `/etc/pulsars-api/migrate.env`
  (`DATABASE_MIGRATION_URL`) is required by `deploy-api`.
- Removed variables, ignored if still set: `JWKS_URL`, `JWT_ISSUER`,
  `JWT_AUDIENCE`, `JWT_OWN_ISSUER`, `BCRYPT_COST`, `LARAVEL_WEBHOOK_*`.

### Changed

- The API owns the whole database: one migration creates the `site`,
  `contenu`, `game` and `langues` schemas from scratch, without Laravel's
  own tables, and a second one the reference data (roles, forum themes,
  licences, subjects, official sources, Mandarin). The earlier migrations
  are folded into them.
- `deploy/sql/roles.sql` replaces `phase-1.sql`: `pulsars_owner`,
  `pulsars_migrate` and `pulsars_api`, which reads and writes every table
  and changes no structure. `pulsars_site` and the `api_read` views are
  gone; member profiles come from the `site.member*` views.
- Passwords are hashed with argon2id (`ARGON2_MEMORY_KIB`, default 19 456),
  no longer bcrypt.
- The API verifies only the game tokens it signs itself (`iss`
  `https://api.pulsars.science`), with its own key, by `kid`, without any
  network. The signing key is required in production; in development,
  without it, the token routes answer 503.
- `GET /healthz` no longer waits for a key set: `down` only while
  PostgreSQL is down, `degraded` while Redis is.
- The release archive carries `deploy/sql/` at the same path as the
  repository (it was `sql/`). `deploy-api` requires `migrate.env`, and
  enables the unit on the first installation.
- `docs/deployment.md` is rewritten for a new server, with every variable;
  `docs/contract/` describes the API as the owner of the data and
  `pulsars-web` as the site.

### Added

- The administration, `/v1/admin/*` for an admin's session: the dashboard
  statistics (`/v1/admin/stats`, with Umami when `UMAMI_*` is set) and the
  pending badge, the donation goal, news, courses, exams (PDF upload in
  `multipart/form-data` and import of the AI's JSON answer), resource
  requests (accept, reject, file), roles, reports and suggestions, and the
  game and languages statistics for a session. The two uploads have their
  own body limits (21 MiB and 16 MiB).
- `pulsars-api content check`, `content fix <file.json>` and
  `content translate` (the old `contenu:verifier`, `contenu:corriger`,
  `contenu:traduire`), the last with DeepL (`DEEPL_API_KEY`,
  `DEEPL_API_URL`).
- The languages section: `GET /v1/languages`, `/v1/languages/{code}`,
  `/v1/languages/{code}/levels/{level}`, `POST /v1/languages/events` and
  `GET /v1/languages/admin/stats` (`docs/languages.md`).
- `pulsars-api create-admin <pseudo> <email>` (password on standard input)
  and `pulsars-api import-content <old database url> <author>`.
- Member extractors for the site's routes (`src/auth/member.rs`): the
  session of `Pulsars-Session`, with the permission level of its roles.
- The forum (`/v1/forum/*`): themes, question lists (pinned first, by
  `recent`, `popular` or `unanswered`), threads with their answer tree,
  views, asking, answering and replying (refused while muted or locked),
  accepted answers, votes, reports, and DeepL translations of posts cached
  in `site.forum_translations` (`DEEPL_API_KEY`, `DEEPL_API_URL`,
  `DEEPL_LANGUAGES`; 503 `not_configured` without a key).
- Forum moderation (`/v1/moderation/forum/*`): hide, lock, pin, delete and
  restore questions; hide, delete and restore answers. Muting members
  (`PUT` and `DELETE /v1/moderation/members/{id}/mute`), only those of a
  lower permission level.
- The social part (tags `members`, `friends`, `rooms`, `conversations`):
  the pseudo search and public profiles, follows, friend requests and the
  friend QR code, rooms with their invitation links, and private messages
  between friends, polled with `?after={id}`. Private messages are sealed
  with AES-256-GCM under `MESSAGES_KEY` (required in production).
  Migration `20261104000000_social`.
- The members' routes (tags `progress`, `practice`, `dashboard`,
  `profile`, `feedback`): course progress and lesson completion
  (`/v1/me/progress`, `/v1/me/courses/{slug}/progress`,
  `PUT /v1/me/lessons/{id}/completion`), exercises graded by the API with
  their solution after an attempt (`/v1/me/exercises/{id}`,
  `POST /v1/exercises/{id}/attempts`, `/v1/exercises/catalog`, `/random`,
  `/facets`), the dashboard, brains history and XP leaderboards
  (`/v1/me/dashboard`, `/v1/me/brains`, `/v1/leaderboard/xp`,
  `/v1/leaderboard/top`, `/v1/rewards`), the profile, welcome steps,
  language and avatar (`/v1/me/profile`, `/v1/me/onboarding`,
  `/v1/me/locale`, `/v1/me/avatar`, `/v1/storage/{path}`, `/v1/roles`),
  reports with their captcha, suggestions and proposed resources
  (`/v1/captcha`, `/v1/reports`, `/v1/suggestions`,
  `/v1/resource-requests`, `/v1/licenses`), the donations goal
  (`/v1/settings/donation-goal`), and the exam page's corrections,
  counters and correction PDF (`/v1/exams/{slug}/corrections`,
  `/v1/exams/{slug}/correction-pdf`).
- `GET /v1/me` also answers the site's session, with the owner's `email`,
  `email_verified`, `onboarded`, `locale` and `forum_muted_until`.
- Exam downloads (`disposition=attachment`) are counted, per visitor
  fingerprint (`site.reglages`, `sel_visiteurs`), robots excepted.

### Removed

- The verification of the Laravel site's tokens: the JWKS client and its
  refresh (`src/auth/jwks.rs`), the two-issuer logic, the `jwks_fetches_total`
  and `jwks_keys` metrics, and the game-token `Moderator` extractor, which
  no route used. The `no_keys` reason of `auth_rejections_total` is now
  `no_key`.
- `pulsars-api check-content` and `deploy-api --no-content-check`.
- The results webhook to Laravel: a match end writes `site.game_results`
  and the players' brains in its own transaction, and a season close
  credits its rewards. `game.webhook_outbox`, `game.seasons.event_id`,
  `site.game_results.game_event_id`, `LARAVEL_WEBHOOK_*`,
  `pulsars-api webhooks replay`, the `webhook_*` metrics and the `webhook`
  field of `GET /v1/game/admin/stats` are gone (migration
  `20261102000000_members`).
- The documents of the migration: `docs/contract/views.sql`,
  `postgres-migration.md`, `laravel-tasks.md` and `webhooks.md`.

### Fixed

- `docker compose up` could not initialise the database: it did not mount
  `deploy/sql` and `migrations/`, and the Alpine image has no `sha384sum`.

## [0.5.0] - 2026-10-29

### Upgrading

- From 0.2.0 (0.3.0 and 0.4.0 were never installed): `deploy/sql/README.md`,
  phase 1 (steps 1 to 7), then phase 2 (steps 8 to 10).

- Two migrations (`20261029000000_auth_sessions`,
  `20261030000000_auth_roles`): `deploy-api` applies them as
  `pulsars_migrate`. They give `pulsars_api` the login columns of
  `site.users` and read access to the permission roles. A third
  (`20261031000000_email_tokens`) adds the links sent by mail and lets the
  API mark addresses verified and link Google accounts.
- Optional: `MAIL_SMTP_URL` (and `MAIL_FROM`) for the account mails; unset,
  they are only logged, without their link.
- Optional: the API's game-token key (`pulsars-api jwt-keygen`, then
  `JWT_SIGNING_KEY_FILE` and `JWT_SIGNING_KID`).

### Added

- Account mails sent by the API (`lettre`, SMTP), in fr/en/ru with the
  site's wording: `POST /v1/auth/email/verification` and
  `/v1/auth/email/verify` (verification link, 24 h, sent on sign-up too),
  `POST /v1/auth/password/forgot` (never says whether the account exists,
  one mail a minute per account) and `/v1/auth/password/reset-with-token`
  (60 min, revokes every session). Links are single-use token hashes in
  `site.email_tokens`.
- `POST /v1/auth/oauth/resolve` (service key): finds, links or creates the
  account of a Google identity with the site's rules, then opens a
  session; `DELETE /v1/auth/oauth/{provider}` unlinks, except the last way
  to log in.
- Problems `invalid-token` (422) and `conflict` (409, with a `reason`).

- `/v1/auth/*` (`docs/contract/auth-sessions.md`): log in by e-mail or
  pseudo (ignoring case), sign up with Laravel's rules, sessions as opaque
  tokens in `site.auth_sessions` (`Pulsars-Session`), log out, change a
  password (also for accounts made through Google), and, with the service
  key, open a session for an account or reset its password. Bcrypt in
  Laravel's `$2y$` format; per-action limits on logins and sign-ups.
- `422 invalid-body` with a `code` per field, `invalid-credentials`,
  `session-invalid`.
- `BCRYPT_COST` (default 12).
- `POST /v1/auth/token`: the API issues the game token itself, from the
  member's session (`pulsars_auth` cookie or `Pulsars-Session`), with the
  same origin checks, gates and body as Laravel's `/jeu/jeton`. Signed with
  the API's own key, `iss` `https://api.pulsars.science`; 503
  `token-unavailable` without a key.
- `GET /.well-known/jwks.json` on the API: its public signing key.
- `pulsars-api jwt-keygen <kid> <dir>`: makes that key.

### Changed

- Game tokens are accepted from two issuers: the API's own (verified with
  its key, no network) and the site's (its JWKS), as before.

## [0.4.0] - 2026-10-28 (never tagged: its changes ship in 0.5.0)

### Upgrading

- From 0.2.0, as 0.3.0 was never installed: follow `deploy/sql/README.md`
  (the phase 1 script before `deploy-api`, as for 0.3.0), with the new
  step for `SERVICE_KEY`.
- From 0.3.0: a plain `deploy-api`. No migration.
- `SERVICE_KEY` is optional; the site needs it before it reads content
  through the API.

### Added

- `lang=ru`: Russian translations, falling back to French per object and
  per field as English does. `available_in=ru`, and `ru` in
  `available_langs`.
- `GET /v1/courses`: `sort=recent` (latest published first), `theme`, and
  `page` for numbered pages, answered with `total`.
- `GET /v1/exams`: `page` and `total`.
- `GET /v1/exams/facets`: the levels and countries of published exams.
- Lessons carry their `id`, in a course's outline and in a lesson.
- Exams in `GET /v1/exams` carry their `description`, as the detail did.
- `SERVICE_KEY`: requests carrying it in `Pulsars-Service-Key` (the site,
  reading content for its visitors) are not rate limited.

## [0.3.0] - 2026-10-28

### Upgrading

Not a plain `deploy-api`: 0.3.0 reads the `contenu` schema that
`deploy/sql/phase-1.sql` creates, and migrates as `pulsars_migrate`. Follow
`deploy/sql/README.md`: the site's `DB_SEARCH_PATH`, the script (from this
archive's `sql/`), `pg_hba.conf` and `/etc/pulsars-api/migrate.env`, then
`deploy-api`, which stops before the switch if anything is missing or if
`check-content` finds a difference. 0.2.0 keeps serving in between.

### Added

- `GET /v1/exams/{slug}/pdf` and `GET /v1/resources/{slug}/file`: the
  statement PDF of a published exam and the hosted file of a published
  resource, read from `contenu.fichiers`. One `Range`, `If-Range`,
  `If-None-Match`, `disposition=inline|attachment`; 416
  `range-not-satisfiable` past the end. Never a correction, a draft's file
  or a storage path: files are found by the published content's slug only.
  PDF responses are not compressed (that would drop `Accept-Ranges`).
- `GET /v1/news` and `GET /v1/news/{slug}`: the team's published
  announcements (`contenu.actualites`), newest first, with `q`, `lang` and
  cursor pagination; the detail adds the Markdown content. Drafts (no date)
  and scheduled ones (future date) answer 404, as on the site.
- `extract::Json<T>`, the extractor for JSON request bodies of the write
  endpoints to come. Its rejections are problems in this API's vocabulary:
  415 `unsupported-media-type` for a `Content-Type` other than
  `application/json`, 413 `payload-too-large`, and 400 `invalid-body`, whose
  `errors` names the field at fault by JSON Pointer (`docs/contract/README.md`,
  "Errors" and "Request bodies").
- `auth::Admin` and `auth::Moderator` extractors: a verified token whose
  `roles` include `admin`/`super-admin` (or also `moderateur`), else 403
  `insufficient-scope`. `GET /v1/game/admin/stats` uses `Admin`; its 403
  detail is now "This endpoint needs the admin or super-admin role.".
- `scripts/site-schema-snapshot.sh`: regenerates `dev/db/20-site-schema.sql`
  from the Laravel migrations, run on a throwaway PostgreSQL 17.
- `pulsars-api migrate`: applies the embedded migrations and exits, as
  `DATABASE_MIGRATION_URL` (the new `pulsars_migrate` role) or, without it,
  `DATABASE_URL`. `deploy-api` runs it with the new release before the
  switch, reading the migration account from `/etc/pulsars-api/migrate.env`
  (root only, never the service).
- `deploy/sql/phase-1.sql` and `phase-1-retour.sql` (in the release archive
  under `sql/`): `pulsars_owner` owns every table, `pulsars_migrate` runs the
  migrations, the content tables move to a `contenu` schema, and neither
  `pulsars_site` nor `pulsars_api` may create, alter or drop anything
  (`docs/contract/database.md` §2.1). Production order and rollback:
  `deploy/sql/README.md`. `scripts/dev-db-init.sh` applies it, so local and
  CI databases have the production layout.

- `pulsars-api check-content`: compares what the API reads of `contenu`
  with the `api_read` views it replaces, row for row, on the real data, and
  fails on a single difference (`deploy/sql/README.md`).
- Migration `20261028000000_contenu_reference`: `contenu.licences`,
  `contenu.matieres` (fr, en, ru) and `contenu.sources_officielles`, the
  values the views copied from PHP, and `contenu.slugify()`. It refuses to
  run before `deploy/sql/phase-1.sql`, so `deploy-api` stops before the
  switch on a database that is not ready.
- `dev/db/25-api-read.sql`: the `api_read` views as Laravel builds them,
  generated by `scripts/site-schema-snapshot.sh`; the tests run on them
  instead of `docs/contract/views.sql`, which had drifted.

### Changed

- Content is read from `contenu` directly, through the subqueries of
  `src/db/sources.rs` (same published rows, same columns as the views; no
  solution, no correction): `docs/contract/database.md` §2.2. Responses are
  byte for byte the same: compared on a copy of the production database.
  Needs `deploy/sql/phase-1.sql`.
- The service no longer migrates at startup: it waits, logging the missing
  versions, until every embedded migration is applied, then starts the
  season close. Integration tests migrate with `TEST_MIGRATION_DATABASE_URL`.
- `dev/db/20-site-schema.sql` is the real Laravel `site` schema (48 tables,
  generated), no longer a hand-written stand-in with only the columns the
  views read. Local and CI databases now have every table and constraint the
  site has; the demo data gained the forum theme a question requires.

### Security

- Dependencies with RustSec advisories published after 0.2.0 updated:
  tokio 1.54.1 (RUSTSEC-2026-0386), rustls-webpki 0.103.16
  (RUSTSEC-2026-0382), webpki-roots and webpki-root-certs 1.0.11
  (RUSTSEC-2026-0381, -0383), ctutils 0.4.6 (RUSTSEC-2026-0385).

### Fixed

- A 405 lists the methods of the path it answers for (`Allow: GET,HEAD`),
  instead of the same `GET, HEAD, OPTIONS` everywhere.
- CI and release workflows no longer set `SQLX_OFFLINE`: no query uses the
  checked macros, so it did nothing.

## [0.2.0] - 2026-10-17

### Added

- Russian (`ru`) for the flash questions and the game server
  (`docs/game-protocol.md` §2, §3.1): `Lang::Ru` (any locale starting with
  `ru`), `src/flash/ru.json` (copy of the game's `src/i18n/ru.json`),
  Russian numbers as `Intl.NumberFormat('ru')` writes them (U+00A0 thousands
  separator, decimal comma, real minus), `DuelQuestion::ru` drawn from the
  same cloned stream as English and held to the same agreement check with
  French. Players whose token or guest `auth` frame has a `ru*` locale get
  their questions, series titles and choices in Russian; guests are named
  `Гость 1234`. Unit symbols (`kg`, `m/s`, `base 2`…) now go through the
  dictionary so Russian can write them in Cyrillic; French and English
  output is unchanged (`ucfirst` also capitalises a non-ASCII first letter,
  which no French or English text starts with).
  `scripts/flash-fixtures.mjs` now also writes Russian duels and
  `tests/fixtures/flash/generators-ru.json`; `tests/flash.rs` checks the
  Rust port against them.

- `GET /v1/game/admin/stats?days=30` (`docs/game-protocol.md` §9.1), for
  the Laravel admin dashboard: live counters from the hub (sessions,
  guests, queued players, open rooms, running matches by mode, seated
  players), today's matches per UTC hour with the accounts and guest
  seats (running matches included), `days` (1–90) daily rows zero-filled,
  matches per subject and per rules, match quality (mean duration,
  answers per player, accuracy), rated players, webhook outbox backlog and
  the last 12 closed seasons. Needs a game token whose `roles` contain
  `admin` or `super-admin`, else `403` problem with
  `reason: insufficient_scope` and an RFC 6750 `insufficient_scope`
  challenge. Restricted CORS; `Cache-Control: no-store`. The queries run
  in one read-only repeatable-read transaction; new migration with the
  `game.matches (started_at)` index and a partial index on dead outbox
  rows.

- Brains (`docs/contract/brains.md`): monthly duel season close. At startup
  and every 10 minutes, the previous UTC month is closed for each subject
  key in one transaction: standings (at least 5 ranked duels ended in the
  month; by rating, then ranked duels, then `user_id`), a `season.ended`
  webhook when they are not empty, the decay of every rating of the subject
  (`1500 + 0.8 × (rating − 1500)`, RD + 50 capped at 350), and a
  `game.seasons` row (new migration) so that a month closes once, across
  restarts and instances (advisory lock). Metric
  `game_seasons_closed_total`.
- `brains` (the balance, from the new `api_read.member_brains` view) in
  `GET /v1/me` and `GET /v1/game/me`.

- Flash-duel game server (`docs/game-protocol.md`): WebSocket
  `GET /v1/game/ws` with the `Origin` checked before the upgrade, `auth`
  first frame for accounts (game token, single-use `jti` in Redis) and
  guests (resume token), one live session per account (`4009`), 20 frames
  a second per client (`4029`), pings every 30 s.
- Matches: 3-second countdown, the same seeded questions for every player at
  their own pace, one at a time, never with the answer; duration (60 s,
  300 s) and target (10 points, 300 s cap) modes, optional wrong-answer
  penalty; end reasons `completed`, `timeout`, `forfeit` and `void`; 20 s
  reconnection grace; ranking by score then total answer time; anti-cheat
  (more than 3 correct answers under 300 ms make the match unranked).
- In-memory matchmaking per subject and rules, with a rating window of ±100
  widened by 50 every 5 s; guests in a casual queue; private rooms of 2 to 8
  players with invitation codes; ghost matches replaying another account's
  recorded run on the same seed.
- Glicko-2 ratings per subject (and `all`) for ranked duels between
  accounts.
- `GET /v1/game/leaderboard` (public) and `GET /v1/game/me` (token): ratings,
  ranks and the last 20 matches.
- The `game` schema (`migrations/`), applied at startup: `matches`,
  `match_players`, `ratings`, `webhook_outbox`.
- Results webhook (`docs/contract/webhooks.md`): `match.completed` written to
  the outbox in the match-end transaction, delivered with an HMAC-SHA256
  signature over `timestamp.body`, exponential backoff with full jitter,
  dead letters after 20 attempts or 24 hours, and
  `pulsars-api webhooks replay <event_id>`. Settings
  `LARAVEL_WEBHOOK_URL`, `LARAVEL_WEBHOOK_SECRET`, `LARAVEL_WEBHOOK_HOST`.
- Metrics `game_connections_total`, `game_auth_failures_total`,
  `game_sessions`, `game_queued_players`, `game_matches_live`,
  `game_matches_started_total`, `game_matches_ended_total`,
  `game_persist_errors_total`, `webhook_attempts_total`, `webhook_pending`,
  `webhook_dead_total`, `webhook_latency_seconds`.
- `flash` module: the 30 flash-question generators of the site, ported from
  `pulsars-game` with PHP's Mt19937 randomness (`Hasard`), French and
  English texts and number formatting, and `duel_questions`, the questions
  of a duel in both languages (the "défi" algorithm, for any subject; a
  question with fewer than four distinct choices is padded without
  disturbing the following ones). Parity tests against fixtures produced
  by PHP and by the TypeScript port (`scripts/flash-fixtures.mjs`).

### Fixed

- The local and CI database stand-in (`dev/db/`) has the `site` tables the
  views now read: `game_events`, `game_results` (needed by
  `api_read.member_xp` since the game XP), `cerveaux_mouvements` and
  `users.cerveaux_publics`; demo brains for `ada`.
- QCM options are translated: `GET /v1/exercises` and `/v1/exercises/{id}`
  with `lang=en` serve the English option texts (same ids and order), falling
  back to the original text option by option. Needs the Laravel migration
  `add_options_to_api_read_exercise_translations`.

## [0.1.0] - 2026-10-16

### Added

- Architecture and API contract documents (`docs/`).
- Axum service skeleton: typed configuration validated at startup, JSON logs,
  W3C `traceparent` handling, Prometheus metrics on an internal listener,
  RFC 9457 problem responses, graceful shutdown on SIGTERM.
- `GET /healthz` checking PostgreSQL and Redis.
- Local development stack (`compose.yaml`) with demo data and the real
  `api_read` views.
- CI: formatting, Clippy, tests against PostgreSQL and Redis, cargo-deny,
  DCO sign-off check.
- Open-source project files: licence, contributing guide, code of conduct,
  security policy, trademark policy, issue and pull request templates.
- Game token verification (`docs/contract/auth-jwt.md`): EdDSA (Ed25519)
  JWTs checked in the contract's order, with 401 problems carrying a
  `reason` and a `WWW-Authenticate` challenge. Laravel's JWKS is loaded at
  startup, refreshed every 10 minutes, kept for up to 24 hours when Laravel
  is unreachable, and refetched at most once a minute on an unknown `kid`.
- `GET /v1/me`: public profile, roles and XP of the token's member.
- Settings `JWKS_URL` (required), `JWT_ISSUER`, `JWT_AUDIENCE` and
  `PUBLIC_STORAGE_URL`.
- Metrics `auth_rejections_total`, `jwks_fetches_total` and `jwks_keys`.
- Public content endpoints, read from the `api_read` views only:
  `GET /v1/catalog`, `/v1/courses`, `/v1/courses/{slug}`,
  `/v1/courses/{slug}/lessons/{lesson}`, `/v1/exercises`,
  `/v1/exercises/{id}`, `/v1/exams`, `/v1/exams/{slug}`, `/v1/resources`
  and `/v1/resources/{slug}`. Filters and search as in `openapi.yaml`,
  keyset pagination with opaque cursors bound to their filters,
  `?lang=fr|en` with per-field fallback to French, strong ETags and
  `304 Not Modified`, public caching headers, CORS for any origin, and
  RFC 9457 problems (`invalid-parameter`, `invalid-cursor`, `not-found`,
  `not-acceptable`). Never solutions, corrections, drafts or personal
  data.
- Rate limits in Redis: 60 requests a minute per client IP, 120 per token
  `sub`, with `RateLimit-*` headers and `429` + `Retry-After`. They fail
  open while Redis is down. Settings `RATE_LIMIT_ANONYMOUS_PER_MINUTE` and
  `RATE_LIMIT_AUTHENTICATED_PER_MINUTE`; metrics `rate_limited_total` and
  `rate_limit_errors_total`.
- Deployment (`deploy/`, `docs/deployment.md`), prepared but not deployed:
  a hardened systemd unit (`pulsars-api.service`), the nginx vhost for
  `api.pulsars.science` (TLS, WebSocket location, `X-Forwarded-For` set by
  nginx only, security headers, flood guard), a production environment
  file, and `deploy-api`, which installs a release, swaps it in atomically,
  checks `/healthz` and rolls back on failure (`--rollback` by hand).
- Release workflow: a `vX.Y.Z` tag builds `x86_64-unknown-linux-gnu` and
  publishes the archive that `deploy-api` installs, with its SHA-256.
- CI: `shellcheck` on every shell script.

### Changed

- `GET /healthz` answers 503 (`down`) until Laravel's JWKS has been loaded
  once.

[Unreleased]: https://github.com/Pulsars-science/pulsars-api/compare/v0.20.0...HEAD
[0.20.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.19.1...v0.20.0
[0.19.1]: https://github.com/Pulsars-science/pulsars-api/compare/v0.19.0...v0.19.1
[0.19.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.18.0...v0.19.0
[0.18.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.17.0...v0.18.0
[0.17.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.16.0...v0.17.0
[0.16.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.15.0...v0.16.0
[0.15.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.12.0...v0.13.0
[0.12.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.9.1...v0.10.0
[0.9.1]: https://github.com/Pulsars-science/pulsars-api/compare/v0.9.0...v0.9.1
[0.9.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.7.1...v0.8.0
[0.7.1]: https://github.com/Pulsars-science/pulsars-api/compare/v0.7.0...v0.7.1
[0.7.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.3.0...v0.5.0
[0.4.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/Pulsars-science/pulsars-api/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/Pulsars-science/pulsars-api/releases/tag/v0.1.0
