# Certifications and certificates

Decided with the product owner on 2026-12-27. A **certification** is a
path of courses (the first one: quantitative trading). A member who went
through it takes a **certificate**: a document in their name, signed by
Pulsars, that anyone can check.

The routes are in `openapi.yaml` (tag `certifications`, and `admin`); the
tables in `migrations/20261228000000_certifications.sql`.

## 1. A certification

| Column of `contenu.certifications` | Note |
|---|---|
| `slug` | From the French title when created; **never changes**: certificates sign it |
| `titre`, `description` | One text per language (`{"fr": …, "en": …}`), `fr` required. Served in the language asked, else in English, else in French |
| `seuil` | Share of the graded exercises to solve, in percent (80 by default) |
| `statut` | `brouillon` or `publie`. Only a published one is listed, shown, and gives certificates |

`contenu.certification_courses` lists its courses, in order. Only the
**published** ones count: a course taken back from the library no longer
asks anything, and counts again once published. A certification without a
published course cannot be published, and gives no certificate.

The admins write them (`/v1/admin/certifications`). One that members took
the certificate of cannot be deleted, only unpublished; the certificates
taken stay valid either way.

## 2. Who may take the certificate

A verified member, once, for a published certification, when both hold:

- **every course is completed**: all its lessons are done
  (`site.lesson_progress`). A course without lessons never is;
- **enough exercises are solved**: `seuil` percent, rounded up, of the
  exercises the API grades over every course (every type but
  `reponse_libre`), each counted once however many attempts it took.

`GET /v1/certifications/{slug}` gives a member where they stand
(`progress`) and whether they are `eligible`. Nothing is stored about it:
it is counted when asked.

An **admin may give the certificate** to any member
(`POST /v1/admin/certifications/{slug}/certificates`, with the member's
pseudo or e-mail and the name to print), whatever their progress and even
while the certification is a draft: for a jury, a class taught in a room, a
correction. It is signed and checked as any other; nothing on it says who
gave it.

This is **not a proctored exam**: the solution of an exercise is shown
after a first attempt, and a program runs in the learner's browser
(`code` exercises, graded on the output the site sends). The certificate
says that the member went through the path, not that they were watched
doing it. A supervised exam, if one is wanted, would be a new rule here.

## 3. A certificate

`POST /v1/certifications/{slug}/certificate` with the name to print (2 to
80 characters, on one line) stores a row of `site.certificats`:

| Column | Note |
|---|---|
| `code` | The public reference: 12 characters among `ABCDEFGHJKMNPQRSTUVWXYZ23456789` (no `0`, `O`, `1`, `I`, `L`). It is also the secret: whoever holds it may read the certificate |
| `nom` | The name the member asked for. Not their pseudo, which is never shown with a certificate |
| `titre` | The certification's French title when the certificate was taken |
| `delivre_le` | UTC, to the second |
| `kid`, `signature` | The key that signed and the signature |
| `revoque_le`, `revoque_motif` | Set by an admin (`PUT /v1/admin/certificates/{code}/revocation`) |

One certificate per member and certification. Asked again, the one they
have comes back; its name does not change.

### What is signed

The Ed25519 signature (base64url, no padding) of this text, six lines
joined by a line feed, no final one:

```
pulsars-certificate-v1
<code>
<slug of the certification>
<name>
<title>
<issued at, as the API writes dates: 2027-01-15T08:00:00Z>
```

The key is the one the API signs game tokens with (`auth-jwt.md` §3):
`JWT_SIGNING_KEY_FILE`, published at `/.well-known/jwks.json` under its
`kid`. The first line keeps the two uses apart: this text can never be the
signing input of a token, which is two base64url segments joined by a dot.
Without a signing key (development), taking a certificate answers 503.

Anyone can check a certificate without Pulsars: take the key whose `kid`
is the certificate's from the JWKS, rebuild the text from what the
certificate shows, verify.

### Checking

`GET /v1/certificates/{code}` (the page its QR code leads to) answers the
certificate with:

- `status`: `valid`, or `revoked` with the date and the reason;
- `signature.check`: `valid`; `invalid` when what is stored no longer
  matches the signature (a row changed by hand); `unknown_key` when the
  API no longer signs with the key that signed it.

**Key rotation.** The API keeps one signing key. After a rotation, the
certificates signed with the previous key answer `unknown_key`: they are
still stored, but the API can no longer vouch for them. Re-signing them
with the new key is a migration to write when the key is rotated; until
then, keep the key.

## 4. The PDF

The API does not draw the certificate. The site does, from
`GET /v1/certificates/{code}`: the name, the title, the date, the code, a
QR code of `verify_url`, and the signature with its `kid`. The PDF itself
carries no embedded digital signature (PAdES): what is signed is the
certificate's content, which the QR code and the code let anyone check.

## 5. The two exercise types that came with it

Stored in `contenu.exercises.donnees`, like a QCM's options:

| Type | `donnees` | Shown (`GET /v1/exercises/{id}`) | Answer sent | Right when |
|---|---|---|---|---|
| `paires` | `gauche` and `droite`: `[{"id", "texte"}]`, the right column stored already shuffled; `correctes`: `{"<left id>": "<right id>"}` | `pairs.left`, `pairs.right` | `{"pairs": {"<left id>": "<right id>"}}` | every left id got its right id, nothing else sent |
| `code` | `langage` (`python`), `code_depart`, `sorties`: the outputs accepted | `code.language`, `code.starter` | `{"code", "output"}` | the output is one of `sorties`; line ends, spaces at the end of a line and empty lines at both ends do not count |

Translations (`contenu_translations.champs`) hold the pairs' texts under
`gauche` and `droite` (`{"<id>": "…"}`), and may hold `code_depart` (the
comments of the starting code). `content translate` translates the pairs;
`content check` asks for them, and refuses pairs without their right side
and a program without an expected output.
