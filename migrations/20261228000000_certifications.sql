-- Certifications (docs/contract/certifications.md): a certification is a list
-- of courses; a member who completed every lesson of them and solved enough
-- of their exercises may take a certificate, signed by the API's key.
--
-- `titre` and `description` hold one text per language (`fr` required), as
-- the tables of `langues` do. The admins edit these rows
-- (/v1/admin/certifications).

CREATE TABLE contenu.certifications (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    slug character varying(255) NOT NULL UNIQUE
        CHECK (slug ~ '^[a-z0-9]+(-[a-z0-9]+)*$'),
    titre jsonb NOT NULL CHECK (titre ? 'fr'),
    description jsonb NOT NULL CHECK (description ? 'fr'),
    -- Share of the auto-corrected exercises of the courses to solve, in percent.
    seuil smallint NOT NULL DEFAULT 80 CHECK (seuil BETWEEN 0 AND 100),
    statut character varying(20) NOT NULL DEFAULT 'brouillon'
        CHECK (statut IN ('brouillon', 'publie')),
    created_at timestamp(0) without time zone NOT NULL DEFAULT (now() AT TIME ZONE 'UTC'),
    updated_at timestamp(0) without time zone NOT NULL DEFAULT (now() AT TIME ZONE 'UTC')
);

-- The courses of a certification, in the order they are taken.
CREATE TABLE contenu.certification_courses (
    certification_id bigint NOT NULL
        REFERENCES contenu.certifications (id) ON DELETE CASCADE,
    course_id bigint NOT NULL REFERENCES contenu.courses (id) ON DELETE CASCADE,
    ordre smallint NOT NULL,
    PRIMARY KEY (certification_id, course_id)
);

CREATE INDEX certification_courses_course_id_index
    ON contenu.certification_courses (course_id);

-- The certificates taken. `titre` is the certification's French title when
-- it was taken and `nom` the name the member asked for: both are part of
-- what is signed, and neither changes afterwards. A certification that has
-- certificates cannot be deleted.
CREATE TABLE site.certificats (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    -- The public reference, printed on the certificate.
    code character varying(16) NOT NULL UNIQUE,
    certification_id bigint NOT NULL
        REFERENCES contenu.certifications (id) ON DELETE RESTRICT,
    user_id bigint NOT NULL REFERENCES site.users (id) ON DELETE CASCADE,
    nom character varying(80) NOT NULL,
    titre character varying(255) NOT NULL,
    delivre_le timestamp(0) without time zone NOT NULL,
    -- The key that signed (its `kid`) and the Ed25519 signature, base64url.
    kid text NOT NULL,
    signature text NOT NULL,
    revoque_le timestamp(0) without time zone,
    revoque_motif character varying(300),
    UNIQUE (certification_id, user_id)
);

CREATE INDEX certificats_user_id_index ON site.certificats (user_id);
