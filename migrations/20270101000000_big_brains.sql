-- Brains amounts past 2^31: a bet of a billion, doubled and won, gives back
-- four. The ledger and the blackjack hands move to bigint, and so does the
-- balance. A view pins the type of the columns it reads: it is dropped and
-- created again, its rights coming from the schema's default privileges.

DROP VIEW site.member_brains;

ALTER TABLE site.cerveaux_mouvements ALTER COLUMN montant TYPE bigint;

ALTER TABLE game.casino_blackjack
    ALTER COLUMN bet TYPE bigint,
    ALTER COLUMN payout TYPE bigint;

CREATE VIEW site.member_brains AS
SELECT u.id AS user_id,
       coalesce((SELECT sum(m.montant) FROM site.cerveaux_mouvements m
                  WHERE m.user_id = u.id), 0)::bigint AS balance,
       u.cerveaux_publics AS public
  FROM site.users u;
