-- The casino (docs/contract/casino.md): the blackjack hands. Roulette needs
-- no table, a spin is settled in one request; both write their stakes and
-- winnings in site.cerveaux_mouvements (raison 'casino').
--
-- One row per person's hand at a table (src/casino/salle.rs): written with
-- the bet, settled at the end of the round. One hand in play per member at
-- most; a hand left in play by a stopped API is refunded ('refund').

CREATE TABLE game.casino_blackjack (
    id uuid PRIMARY KEY,
    user_id bigint NOT NULL REFERENCES site.users (id) ON DELETE CASCADE,
    -- The table (src/casino/blackjack.rs, TABLES): its limits and its shoe.
    table_slug text NOT NULL,
    bet integer NOT NULL CHECK (bet > 0),
    state jsonb NOT NULL,
    outcome text CHECK (outcome IN ('blackjack', 'win', 'push', 'lose', 'bust', 'refund')),
    payout integer,
    created_at timestamptz NOT NULL DEFAULT now(),
    ended_at timestamptz
);

CREATE UNIQUE INDEX casino_blackjack_one_in_play
    ON game.casino_blackjack (user_id) WHERE ended_at IS NULL;

CREATE INDEX casino_blackjack_user_created
    ON game.casino_blackjack (user_id, created_at DESC);
