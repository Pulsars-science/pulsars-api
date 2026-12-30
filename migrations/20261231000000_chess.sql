-- Online chess (docs/chess-protocol.md). A game is a row of game.matches
-- (mode and subject 'chess', the clock as its rules) with its two players
-- in game.match_players, White on seat 0; its rating is a row of
-- game.ratings under the subject 'chess'. game.seasons keeps its subjects:
-- chess has no seasons.

ALTER TABLE game.matches
    DROP CONSTRAINT matches_mode_check,
    ADD CONSTRAINT matches_mode_check
        CHECK (mode IN ('duel', 'room', 'ghost', 'chess')),
    DROP CONSTRAINT matches_subject_check,
    ADD CONSTRAINT matches_subject_check
        CHECK (subject IN ('maths', 'physics', 'chemistry', 'computer-science', 'all', 'chess'));

ALTER TABLE game.ratings
    DROP CONSTRAINT ratings_subject_check,
    ADD CONSTRAINT ratings_subject_check
        CHECK (subject IN ('maths', 'physics', 'chemistry', 'computer-science', 'all', 'chess'));

-- What a finished game adds to its match; an aborted one has no row here.
CREATE TABLE game.chess_games (
    match_id uuid PRIMARY KEY REFERENCES game.matches (id) ON DELETE CASCADE,
    -- UCI, separated by spaces.
    moves text NOT NULL,
    result text NOT NULL CHECK (result IN ('white', 'black', 'draw')),
    reason text NOT NULL CHECK (reason IN (
        'checkmate', 'resign', 'timeout', 'stalemate', 'repetition',
        'fifty-moves', 'insufficient', 'agreement', 'abandon')),
    final_fen text NOT NULL
);
