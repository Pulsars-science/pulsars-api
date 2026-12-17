-- Personal API keys (src/routes/api_keys.rs, src/rate_limit.rs).
--
-- A member makes keys from their account; a request that carries one
-- (`Authorization: Bearer pulsars_…`) is counted against the account
-- instead of the client IP, with a higher limit. A key is not a login: it
-- opens nothing the public cannot read.
--
-- Only the SHA-256 of a key is stored; the key itself is shown once, when
-- it is made. `prefix` is its beginning, kept to tell keys apart in a list.
CREATE TABLE site.api_keys (
    id uuid PRIMARY KEY,
    user_id bigint NOT NULL REFERENCES site.users (id) ON DELETE CASCADE,
    name varchar(60) NOT NULL,
    prefix varchar(16) NOT NULL,
    token_hash bytea NOT NULL UNIQUE,
    created_at timestamptz NOT NULL DEFAULT now(),
    last_used_at timestamptz,
    revoked_at timestamptz
);

CREATE INDEX api_keys_user_index ON site.api_keys (user_id);

-- The accounts whose keys get another limit than the default one
-- (`RATE_LIMIT_AUTHENTICATED_PER_MINUTE`), given by hand after a request:
--
--     INSERT INTO site.api_quotas (user_id, per_minute, note)
--     VALUES (42, 600, 'school project, asked on 2026-12-17')
--     ON CONFLICT (user_id) DO UPDATE
--        SET per_minute = EXCLUDED.per_minute, note = EXCLUDED.note, updated_at = now();
CREATE TABLE site.api_quotas (
    user_id bigint PRIMARY KEY REFERENCES site.users (id) ON DELETE CASCADE,
    per_minute integer NOT NULL CHECK (per_minute BETWEEN 1 AND 1000000),
    note text,
    updated_at timestamptz NOT NULL DEFAULT now()
);

-- Making and revoking a key are security events of the account.
ALTER TABLE site.security_events DROP CONSTRAINT security_events_kind_check;
ALTER TABLE site.security_events ADD CONSTRAINT security_events_kind_check CHECK (kind IN (
    'signup', 'login', 'login_failed', 'logout', 'password_changed',
    'password_reset_requested', 'password_reset', 'email_changed',
    'email_verified', 'oauth_login', 'oauth_linked', 'oauth_unlinked',
    'session_revoked', 'account_deleted', 'api_key_created', 'api_key_revoked'));
