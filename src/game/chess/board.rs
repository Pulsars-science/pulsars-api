//! The rules of chess: positions (FEN), legal moves, check, mate and draws
//! by the position alone, and the SAN of a move. Pure, and checked against
//! the published perft numbers (tests below).
//!
//! Squares are numbered 0 to 63 from a1, b1… to h8. A position is a plain
//! 64-square board, copied for each move: a game asks for one position a
//! move, not for millions a second.

use std::fmt;

use serde::Serialize;

pub const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Color {
    White,
    Black,
}

impl Color {
    pub fn other(self) -> Self {
        match self {
            Color::White => Color::Black,
            Color::Black => Color::White,
        }
    }

    /// Its seat: White 0, Black 1.
    pub fn seat(self) -> usize {
        match self {
            Color::White => 0,
            Color::Black => 1,
        }
    }

    pub fn of_seat(seat: usize) -> Self {
        if seat == 0 {
            Color::White
        } else {
            Color::Black
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Color::White => "white",
            Color::Black => "black",
        }
    }

    /// The direction its pawns walk, in ranks.
    fn forward(self) -> i8 {
        match self {
            Color::White => 1,
            Color::Black => -1,
        }
    }

    /// The rank (0 to 7) its pieces start on.
    fn home(self) -> u8 {
        match self {
            Color::White => 0,
            Color::Black => 7,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Pawn,
    Knight,
    Bishop,
    Rook,
    Queen,
    King,
}

impl Kind {
    const PROMOTIONS: [Kind; 4] = [Kind::Queen, Kind::Rook, Kind::Bishop, Kind::Knight];

    /// The FEN letter, lower case.
    fn letter(self) -> char {
        match self {
            Kind::Pawn => 'p',
            Kind::Knight => 'n',
            Kind::Bishop => 'b',
            Kind::Rook => 'r',
            Kind::Queen => 'q',
            Kind::King => 'k',
        }
    }

    fn from_letter(letter: char) -> Option<Self> {
        Some(match letter {
            'p' => Kind::Pawn,
            'n' => Kind::Knight,
            'b' => Kind::Bishop,
            'r' => Kind::Rook,
            'q' => Kind::Queen,
            'k' => Kind::King,
            _ => return None,
        })
    }
}

type Piece = (Color, Kind);
type Board = [Option<Piece>; 64];

const DIAGONALS: [(i8, i8); 4] = [(1, 1), (1, -1), (-1, 1), (-1, -1)];
const STRAIGHTS: [(i8, i8); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
const ALL_AROUND: [(i8, i8); 8] = [
    (1, 1),
    (1, -1),
    (-1, 1),
    (-1, -1),
    (1, 0),
    (-1, 0),
    (0, 1),
    (0, -1),
];
const KNIGHT_JUMPS: [(i8, i8); 8] = [
    (1, 2),
    (2, 1),
    (2, -1),
    (1, -2),
    (-1, -2),
    (-2, -1),
    (-2, 1),
    (-1, 2),
];

fn file(square: u8) -> u8 {
    square % 8
}

fn rank(square: u8) -> u8 {
    square / 8
}

/// The square `files` to the right and `ranks` up, if it is on the board.
fn step(square: u8, (files, ranks): (i8, i8)) -> Option<u8> {
    let f = file(square) as i8 + files;
    let r = rank(square) as i8 + ranks;
    ((0..8).contains(&f) && (0..8).contains(&r)).then_some((r * 8 + f) as u8)
}

fn square_name(square: u8) -> String {
    format!(
        "{}{}",
        char::from(b'a' + file(square)),
        char::from(b'1' + rank(square))
    )
}

fn parse_square(text: &[u8]) -> Option<u8> {
    match text {
        [f @ b'a'..=b'h', r @ b'1'..=b'8'] => Some((r - b'1') * 8 + (f - b'a')),
        _ => None,
    }
}

/// A move: castling is the king's move, en passant the pawn's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Move {
    pub from: u8,
    pub to: u8,
    pub promotion: Option<Kind>,
}

impl Move {
    /// UCI text: `e2e4`, `e7e8q`. The promotion piece in lower case.
    pub fn from_uci(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        let promotion = match bytes.len() {
            4 => None,
            5 => {
                let kind = Kind::from_letter(char::from(bytes[4]))?;
                Some(kind).filter(|k| Kind::PROMOTIONS.contains(k))
            }
            _ => return None,
        };
        if bytes.len() == 5 && promotion.is_none() {
            return None;
        }
        Some(Self {
            from: parse_square(&bytes[..2])?,
            to: parse_square(&bytes[2..4])?,
            promotion,
        })
    }
}

impl fmt::Display for Move {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", square_name(self.from), square_name(self.to))?;
        match self.promotion {
            Some(kind) => write!(f, "{}", kind.letter()),
            None => Ok(()),
        }
    }
}

/// How a position ends the game by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// The side to move lost.
    Checkmate,
    Stalemate,
    Insufficient,
}

/// Castling rights, in FEN order (`KQkq`), with the rook's corner.
const CASTLINGS: [(Color, char, u8); 4] = [
    (Color::White, 'K', 7),
    (Color::White, 'Q', 0),
    (Color::Black, 'k', 63),
    (Color::Black, 'q', 56),
];

/// What makes two positions the same for the threefold repetition: pieces,
/// side to move, castling rights and en passant possibility.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Placement {
    board: Board,
    turn: Color,
    castling: [bool; 4],
    /// The square behind a pawn that just moved two squares, only when it
    /// can legally be taken en passant.
    en_passant: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Position {
    placement: Placement,
    /// Plies since the last capture or pawn move.
    halfmove: u32,
    fullmove: u32,
}

impl Default for Position {
    fn default() -> Self {
        const BACK: [Kind; 8] = [
            Kind::Rook,
            Kind::Knight,
            Kind::Bishop,
            Kind::Queen,
            Kind::King,
            Kind::Bishop,
            Kind::Knight,
            Kind::Rook,
        ];
        let mut board: Board = [None; 64];
        for (f, kind) in BACK.into_iter().enumerate() {
            board[f] = Some((Color::White, kind));
            board[8 + f] = Some((Color::White, Kind::Pawn));
            board[48 + f] = Some((Color::Black, Kind::Pawn));
            board[56 + f] = Some((Color::Black, kind));
        }
        Self {
            placement: Placement {
                board,
                turn: Color::White,
                castling: [true; 4],
                en_passant: None,
            },
            halfmove: 0,
            fullmove: 1,
        }
    }
}

impl Position {
    /// `None` when the text is not a FEN or the position is impossible (a
    /// king missing, a pawn on the last rank, the side that just moved in
    /// check). Rights that the pieces deny (castling without the rook, en
    /// passant that no pawn can play) are dropped.
    pub fn from_fen(fen: &str) -> Option<Self> {
        let mut fields = fen.split_ascii_whitespace();
        let mut board: Board = [None; 64];
        let rows: Vec<&str> = fields.next()?.split('/').collect();
        if rows.len() != 8 {
            return None;
        }
        for (row, r) in rows.iter().zip((0..8u8).rev()) {
            let mut f = 0u8;
            for c in row.chars() {
                if let Some(empty @ 1..=8) = c.to_digit(10) {
                    f += empty as u8;
                } else {
                    let kind = Kind::from_letter(c.to_ascii_lowercase())?;
                    let color = if c.is_ascii_uppercase() {
                        Color::White
                    } else {
                        Color::Black
                    };
                    if f > 7 || (kind == Kind::Pawn && (r == 0 || r == 7)) {
                        return None;
                    }
                    board[usize::from(r * 8 + f)] = Some((color, kind));
                    f += 1;
                }
                if f > 8 {
                    return None;
                }
            }
            if f != 8 {
                return None;
            }
        }
        let turn = match fields.next()? {
            "w" => Color::White,
            "b" => Color::Black,
            _ => return None,
        };
        let rights = fields.next()?;
        let castling = CASTLINGS.map(|(color, letter, corner)| {
            rights.contains(letter)
                && board[usize::from(corner)] == Some((color, Kind::Rook))
                && board[usize::from(color.home() * 8 + 4)] == Some((color, Kind::King))
        });
        let en_passant = match fields.next()? {
            "-" => None,
            square => Some(parse_square(square.as_bytes())?),
        };
        let halfmove = fields.next().map_or(Some(0), |n| n.parse().ok())?;
        let fullmove = fields.next().map_or(Some(1), |n| n.parse().ok())?;
        for color in [Color::White, Color::Black] {
            let kings = board.iter().filter(|p| **p == Some((color, Kind::King)));
            if kings.count() != 1 {
                return None;
            }
        }
        if in_check(&board, turn.other()) {
            return None;
        }
        let mut position = Self {
            placement: Placement {
                board,
                turn,
                castling,
                en_passant: None,
            },
            halfmove,
            fullmove,
        };
        position.placement.en_passant = en_passant.filter(|square| {
            let pushed = step(*square, (0, -turn.forward()));
            rank(*square) == turn.other().home().abs_diff(2)
                && position.at(*square).is_none()
                && pushed.is_some_and(|p| position.at(p) == Some((turn.other(), Kind::Pawn)))
                && position.can_take_en_passant(*square)
        });
        Some(position)
    }

    /// The en passant square is written only when the capture is legal.
    pub fn fen(&self) -> String {
        let mut out = String::with_capacity(90);
        for r in (0..8u8).rev() {
            let mut empty = 0;
            for f in 0..8u8 {
                match self.at(r * 8 + f) {
                    None => empty += 1,
                    Some((color, kind)) => {
                        if empty > 0 {
                            out.push_str(&empty.to_string());
                            empty = 0;
                        }
                        out.push(match color {
                            Color::White => kind.letter().to_ascii_uppercase(),
                            Color::Black => kind.letter(),
                        });
                    }
                }
            }
            if empty > 0 {
                out.push_str(&empty.to_string());
            }
            if r > 0 {
                out.push('/');
            }
        }
        let mut rights: String = CASTLINGS
            .iter()
            .zip(self.placement.castling)
            .filter(|(_, held)| *held)
            .map(|((_, letter, _), _)| *letter)
            .collect();
        if rights.is_empty() {
            rights.push('-');
        }
        let turn = match self.placement.turn {
            Color::White => 'w',
            Color::Black => 'b',
        };
        let en_passant = self
            .placement
            .en_passant
            .map_or_else(|| "-".to_owned(), square_name);
        format!(
            "{out} {turn} {rights} {en_passant} {} {}",
            self.halfmove, self.fullmove
        )
    }

    pub fn turn(&self) -> Color {
        self.placement.turn
    }

    /// Plies since the last capture or pawn move.
    pub fn halfmove(&self) -> u32 {
        self.halfmove
    }

    pub fn placement(&self) -> &Placement {
        &self.placement
    }

    fn at(&self, square: u8) -> Option<Piece> {
        self.placement.board[usize::from(square)]
    }

    pub fn in_check(&self) -> bool {
        in_check(&self.placement.board, self.turn())
    }

    /// Every legal move of the side to move.
    pub fn legal_moves(&self) -> Vec<Move> {
        let mut moves = self.pseudo_legal();
        moves.retain(|m| self.keeps_king_safe(*m));
        moves
    }

    pub fn is_legal(&self, m: Move) -> bool {
        self.pseudo_legal().contains(&m) && self.keeps_king_safe(m)
    }

    fn keeps_king_safe(&self, m: Move) -> bool {
        !in_check(&moved(&self.placement.board, m), self.turn())
    }

    /// Moves of the pieces, whatever happens to the king. Castling is
    /// complete here: no check, no attacked square on the king's way.
    fn pseudo_legal(&self) -> Vec<Move> {
        let turn = self.turn();
        let mut moves = Vec::with_capacity(48);
        for from in 0..64u8 {
            let Some((color, kind)) = self.at(from) else {
                continue;
            };
            if color != turn {
                continue;
            }
            match kind {
                Kind::Pawn => self.pawn_moves(from, &mut moves),
                Kind::Knight => self.reach(from, &KNIGHT_JUMPS, false, &mut moves),
                Kind::Bishop => self.reach(from, &DIAGONALS, true, &mut moves),
                Kind::Rook => self.reach(from, &STRAIGHTS, true, &mut moves),
                Kind::Queen => self.reach(from, &ALL_AROUND, true, &mut moves),
                Kind::King => {
                    self.reach(from, &ALL_AROUND, false, &mut moves);
                    self.castlings(from, &mut moves);
                }
            }
        }
        moves
    }

    /// Moves along `directions`, one step or as far as the way is free.
    fn reach(&self, from: u8, directions: &[(i8, i8)], slides: bool, moves: &mut Vec<Move>) {
        for direction in directions {
            let mut square = from;
            while let Some(to) = step(square, *direction) {
                let target = self.at(to);
                if target.is_some_and(|(color, _)| color == self.turn()) {
                    break;
                }
                moves.push(Move {
                    from,
                    to,
                    promotion: None,
                });
                if target.is_some() || !slides {
                    break;
                }
                square = to;
            }
        }
    }

    fn pawn_moves(&self, from: u8, moves: &mut Vec<Move>) {
        let turn = self.turn();
        let forward = turn.forward();
        let mut push = |to: u8| {
            if rank(to) == turn.other().home() {
                moves.extend(Kind::PROMOTIONS.map(|kind| Move {
                    from,
                    to,
                    promotion: Some(kind),
                }));
            } else {
                moves.push(Move {
                    from,
                    to,
                    promotion: None,
                });
            }
        };
        if let Some(one) = step(from, (0, forward))
            && self.at(one).is_none()
        {
            push(one);
            if rank(from) == turn.home().abs_diff(1)
                && let Some(two) = step(one, (0, forward))
                && self.at(two).is_none()
            {
                push(two);
            }
        }
        for side in [-1, 1] {
            if let Some(to) = step(from, (side, forward))
                && (self.at(to).is_some_and(|(color, _)| color != turn)
                    || self.placement.en_passant == Some(to))
            {
                push(to);
            }
        }
    }

    fn castlings(&self, from: u8, moves: &mut Vec<Move>) {
        let turn = self.turn();
        for ((color, _, corner), held) in CASTLINGS.iter().zip(self.placement.castling) {
            if !held || *color != turn {
                continue;
            }
            let (side, between): (i8, u8) = if *corner > from { (1, 2) } else { (-1, 3) };
            let way: Vec<u8> = (1..=between as i8)
                .filter_map(|n| step(from, (side * n, 0)))
                .collect();
            let free = way.iter().all(|s| self.at(*s).is_none());
            let safe = std::iter::once(&from)
                .chain(way.iter().take(2))
                .all(|s| !attacked(&self.placement.board, *s, turn.other()));
            if free
                && safe
                && let Some(to) = way.get(1)
            {
                moves.push(Move {
                    from,
                    to: *to,
                    promotion: None,
                });
            }
        }
    }

    /// Can a pawn of the side to move legally take en passant on `square`?
    fn can_take_en_passant(&self, square: u8) -> bool {
        let turn = self.turn();
        [-1, 1]
            .iter()
            .filter_map(|side| step(square, (*side, -turn.forward())))
            .filter(|from| self.at(*from) == Some((turn, Kind::Pawn)))
            .any(|from| {
                self.keeps_king_safe(Move {
                    from,
                    to: square,
                    promotion: None,
                })
            })
    }

    /// The position after `m`, which must be legal.
    pub fn play(&self, m: Move) -> Self {
        let turn = self.turn();
        let pawn = matches!(self.at(m.from), Some((_, Kind::Pawn)));
        let resets = pawn || self.at(m.to).is_some();
        let mut castling = self.placement.castling;
        for ((color, _, corner), held) in CASTLINGS.iter().zip(&mut castling) {
            let king = color.home() * 8 + 4;
            if [m.from, m.to].iter().any(|s| s == corner || *s == king) {
                *held = false;
            }
        }
        let mut next = Self {
            placement: Placement {
                board: moved(&self.placement.board, m),
                turn: turn.other(),
                castling,
                en_passant: None,
            },
            halfmove: if resets { 0 } else { self.halfmove + 1 },
            fullmove: self.fullmove + u32::from(turn == Color::Black),
        };
        if pawn && m.from.abs_diff(m.to) == 16 {
            let behind = m.from.midpoint(m.to);
            if next.can_take_en_passant(behind) {
                next.placement.en_passant = Some(behind);
            }
        }
        next
    }

    /// Checkmate, stalemate or insufficient material.
    pub fn ending(&self) -> Option<Ending> {
        if self.legal_moves().is_empty() {
            return Some(if self.in_check() {
                Ending::Checkmate
            } else {
                Ending::Stalemate
            });
        }
        self.insufficient_material().then_some(Ending::Insufficient)
    }

    /// Every piece but the kings, with its square.
    fn material(&self) -> impl Iterator<Item = (u8, Color, Kind)> + '_ {
        (0..64u8).filter_map(|square| match self.at(square) {
            Some((color, kind)) if kind != Kind::King => Some((square, color, kind)),
            _ => None,
        })
    }

    /// King v king, king and one minor piece v king, or kings and bishops
    /// all on squares of one color.
    pub fn insufficient_material(&self) -> bool {
        let pieces: Vec<(u8, Color, Kind)> = self.material().collect();
        match pieces.as_slice() {
            [] | [(_, _, Kind::Knight | Kind::Bishop)] => true,
            [(first, _, _), ..] => {
                let shade = |square: u8| (file(square) + rank(square)) % 2;
                pieces.iter().all(|(square, _, kind)| {
                    *kind == Kind::Bishop && shade(*square) == shade(*first)
                })
            }
        }
    }

    /// False for a lone king, king and bishop, king and knight: this side
    /// does not win when the opponent runs out of time.
    pub fn can_mate(&self, side: Color) -> bool {
        let kinds: Vec<Kind> = self
            .material()
            .filter(|(_, color, _)| *color == side)
            .map(|(_, _, kind)| kind)
            .collect();
        !matches!(kinds.as_slice(), [] | [Kind::Knight | Kind::Bishop])
    }

    /// Standard algebraic notation of `m`, which must be legal.
    pub fn san(&self, m: Move) -> String {
        let Some((_, kind)) = self.at(m.from) else {
            return m.to_string();
        };
        let origin = square_name(m.from);
        let target = square_name(m.to);
        let mut san = String::new();
        if kind == Kind::King && file(m.from).abs_diff(file(m.to)) == 2 {
            san.push_str(if m.to > m.from { "O-O" } else { "O-O-O" });
        } else {
            let en_passant = kind == Kind::Pawn && self.placement.en_passant == Some(m.to);
            let captures = self.at(m.to).is_some() || en_passant;
            if kind == Kind::Pawn {
                if captures {
                    san.push_str(&origin[..1]);
                }
            } else {
                san.push(kind.letter().to_ascii_uppercase());
                // The file if it is enough to tell the pieces apart, else
                // the rank, else both.
                let rivals: Vec<u8> = self
                    .legal_moves()
                    .into_iter()
                    .filter(|o| {
                        o.to == m.to
                            && o.from != m.from
                            && self.at(o.from).is_some_and(|(_, k)| k == kind)
                    })
                    .map(|o| o.from)
                    .collect();
                if !rivals.is_empty() {
                    san.push_str(if rivals.iter().all(|r| file(*r) != file(m.from)) {
                        &origin[..1]
                    } else if rivals.iter().all(|r| rank(*r) != rank(m.from)) {
                        &origin[1..]
                    } else {
                        &origin
                    });
                }
            }
            if captures {
                san.push('x');
            }
            san.push_str(&target);
            if let Some(promotion) = m.promotion {
                san.push('=');
                san.push(promotion.letter().to_ascii_uppercase());
            }
        }
        let next = self.play(m);
        if next.in_check() {
            san.push(if next.legal_moves().is_empty() {
                '#'
            } else {
                '+'
            });
        }
        san
    }
}

/// The board after a pseudo-legal move, with the rook of a castling and the
/// pawn taken en passant.
fn moved(board: &Board, m: Move) -> Board {
    let mut next = *board;
    let (from, to) = (usize::from(m.from), usize::from(m.to));
    let piece = next[from].take();
    if let Some((color, kind)) = piece {
        match kind {
            Kind::Pawn if file(m.from) != file(m.to) && next[to].is_none() => {
                next[usize::from(rank(m.from) * 8 + file(m.to))] = None;
            }
            Kind::King if m.from.abs_diff(m.to) == 2 => {
                let row = color.home() * 8;
                let (corner, beside) = if m.to > m.from {
                    (row + 7, row + 5)
                } else {
                    (row, row + 3)
                };
                next[usize::from(beside)] = next[usize::from(corner)].take();
            }
            _ => {}
        }
        next[to] = Some((color, m.promotion.unwrap_or(kind)));
    }
    next
}

fn in_check(board: &Board, color: Color) -> bool {
    (0..64u8)
        .find(|s| board[usize::from(*s)] == Some((color, Kind::King)))
        .is_some_and(|king| attacked(board, king, color.other()))
}

/// Is `square` attacked by a piece of `by`?
fn attacked(board: &Board, square: u8, by: Color) -> bool {
    let at = |s: u8| board[usize::from(s)];
    let holds = |s: Option<u8>, kind: Kind| s.is_some_and(|s| at(s) == Some((by, kind)));
    if [-1, 1]
        .iter()
        .any(|side| holds(step(square, (*side, -by.forward())), Kind::Pawn))
        || KNIGHT_JUMPS
            .iter()
            .any(|d| holds(step(square, *d), Kind::Knight))
        || ALL_AROUND
            .iter()
            .any(|d| holds(step(square, *d), Kind::King))
    {
        return true;
    }
    let sees = |directions: &[(i8, i8)], slider: Kind| {
        directions.iter().any(|direction| {
            let first = std::iter::successors(step(square, *direction), |s| step(*s, *direction))
                .find_map(at);
            first
                .is_some_and(|(color, kind)| color == by && (kind == slider || kind == Kind::Queen))
        })
    };
    sees(&DIAGONALS, Kind::Bishop) || sees(&STRAIGHTS, Kind::Rook)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fen(text: &str) -> Position {
        Position::from_fen(text).unwrap_or_else(|| panic!("bad FEN: {text}"))
    }

    fn uci(text: &str) -> Move {
        Move::from_uci(text).unwrap_or_else(|| panic!("bad move: {text}"))
    }

    fn legal(position: &Position, text: &str) -> bool {
        position.is_legal(uci(text))
    }

    /// Plays `moves`, each of which must be legal.
    fn after(mut position: Position, moves: &str) -> Position {
        for m in moves.split_whitespace() {
            assert!(legal(&position, m), "{m} in {}", position.fen());
            position = position.play(uci(m));
        }
        position
    }

    fn san(position: &str, m: &str) -> String {
        let position = fen(position);
        assert!(legal(&position, m), "{m}");
        position.san(uci(m))
    }

    fn perft(position: &Position, depth: u32) -> u64 {
        let moves = position.legal_moves();
        if depth == 1 {
            return moves.len() as u64;
        }
        moves
            .into_iter()
            .map(|m| perft(&position.play(m), depth - 1))
            .sum()
    }

    #[test]
    fn perft_from_the_start() {
        let start = Position::default();
        assert_eq!(perft(&start, 1), 20);
        assert_eq!(perft(&start, 2), 400);
        assert_eq!(perft(&start, 3), 8_902);
        assert_eq!(perft(&start, 4), 197_281);
    }

    #[test]
    fn perft_of_kiwipete() {
        let p = fen("r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1");
        assert_eq!(perft(&p, 1), 48);
        assert_eq!(perft(&p, 2), 2_039);
        assert_eq!(perft(&p, 3), 97_862);
    }

    #[test]
    fn perft_of_an_endgame_with_en_passant_pins() {
        let p = fen("8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1");
        assert_eq!(perft(&p, 3), 2_812);
        assert_eq!(perft(&p, 4), 43_238);
    }

    #[test]
    fn perft_with_promotions_and_checks() {
        let p = fen("rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8");
        assert_eq!(perft(&p, 2), 1_486);
        assert_eq!(perft(&p, 3), 62_379);
    }

    #[test]
    fn fen_round_trips() {
        assert_eq!(Position::default().fen(), START_FEN);
        assert_eq!(fen(START_FEN), Position::default());
        for text in [
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
            "rnbqkbnr/ppp1p1pp/8/3pPp2/8/8/PPPP1PPP/RNBQKBNR w KQkq f6 0 3",
            "4k3/8/8/8/8/8/8/R3K3 b Q - 12 40",
        ] {
            assert_eq!(fen(text).fen(), text);
        }
    }

    #[test]
    fn bad_fens_are_refused() {
        for bad in [
            "",
            "8/8/8/8/8/8/8/8 w - - 0 1",
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP w KQkq - 0 1",
            "rnbqkbnr/ppppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPP/RNBQKBNR w KQkq - 0 1",
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR x KQkq - 0 1",
            "P3k3/8/8/8/8/8/8/4K3 w - - 0 1",
            // Black to have just moved into check.
            "4k3/8/8/8/8/8/8/4RK2 w - - 0 1",
            "4k3/8/8/8/8/8/8/4K3 w - z9 0 1",
        ] {
            assert_eq!(Position::from_fen(bad), None, "{bad}");
        }
        // Rights the pieces deny are dropped.
        assert_eq!(
            fen("4k3/8/8/8/8/8/8/4K2R w KQkq e6 0 1").fen(),
            "4k3/8/8/8/8/8/8/4K2R w K - 0 1"
        );
    }

    #[test]
    fn uci_moves() {
        assert_eq!(uci("e2e4").to_string(), "e2e4");
        assert_eq!(uci("e7e8q").to_string(), "e7e8q");
        for bad in [
            "", "e2", "e2e9", "i2e4", "e7e8k", "e7e8p", "e7e8Q", "e2e4qq", "é2e4",
        ] {
            assert_eq!(Move::from_uci(bad), None, "{bad}");
        }
        // A promotion names its piece, and only a promotion does.
        let p = fen("7k/P7/8/8/8/8/8/K7 w - - 0 1");
        assert!(legal(&p, "a7a8q") && legal(&p, "a7a8n"));
        assert!(!legal(&p, "a7a8"));
        assert!(!legal(&Position::default(), "e2e4q"));
    }

    #[test]
    fn castling_needs_its_right_and_a_free_safe_way() {
        let p = fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1");
        assert!(legal(&p, "e1g1") && legal(&p, "e1c1"));
        assert_eq!(
            after(p.clone(), "e1g1 e8c8").fen(),
            "2kr3r/8/8/8/8/8/8/R4RK1 w - - 2 2"
        );

        // A king or rook that moved, even back home, lost the right.
        let p2 = after(p.clone(), "h1h2 a8a7 h2h1 a7a8");
        assert!(!legal(&p2, "e1g1") && legal(&p2, "e1c1"));
        assert!(p2.fen().contains(" w Qk "));
        let p3 = after(p.clone(), "e1e2 h8h7 e2e1 h7h8");
        assert!(!legal(&p3, "e1g1") && !legal(&p3, "e1c1"));
        // A captured rook too.
        let p4 = after(p, "h1h8 e8e7");
        assert!(p4.fen().contains(" w Q "), "{}", p4.fen());

        // In check, through an attacked square, or over a piece.
        let check = fen("4r1k1/8/8/8/8/8/8/R3K2R w KQ - 0 1");
        assert!(!legal(&check, "e1g1") && !legal(&check, "e1c1"));
        let through = fen("3r2k1/8/8/8/8/8/8/R3K2R w KQ - 0 1");
        assert!(legal(&through, "e1g1") && !legal(&through, "e1c1"));
        let over = fen("4k3/8/8/8/8/8/8/RN2K1NR w KQ - 0 1");
        assert!(!legal(&over, "e1g1") && !legal(&over, "e1c1"));
        // Only the king's way counts: the rook may cross an attacked b1.
        let rook = fen("1r4k1/8/8/8/8/8/8/R3K3 w Q - 0 1");
        assert!(legal(&rook, "e1c1"));
    }

    #[test]
    fn en_passant_lasts_one_move() {
        let p = after(Position::default(), "e2e4 a7a6 e4e5 d7d5");
        assert!(p.fen().ends_with(" w KQkq d6 0 3"), "{}", p.fen());
        assert_eq!(p.san(uci("e5d6")), "exd6");
        let taken = after(p.clone(), "e5d6");
        assert_eq!(
            taken.fen(),
            "rnbqkbnr/1pp1pppp/p2P4/8/8/8/PPPP1PPP/RNBQKBNR b KQkq - 0 3"
        );
        let later = after(p, "h2h3 h7h6");
        assert!(!legal(&later, "e5d6"));

        // No pawn can take: the square is not a possibility.
        let p = after(Position::default(), "e2e4");
        assert!(p.fen().contains(" b KQkq - "), "{}", p.fen());
        // Taking would uncover the king: neither.
        let p = after(fen("8/8/8/8/k2p3R/8/4P3/4K3 w - - 0 1"), "e2e4");
        assert!(!legal(&p, "d4e3"));
        assert!(p.fen().contains(" b - - "), "{}", p.fen());
    }

    #[test]
    fn promotions_change_the_piece() {
        let p = fen("3n3k/4P3/8/8/8/8/8/K7 w - - 5 60");
        assert_eq!(
            p.legal_moves()
                .iter()
                .filter(|m| m.promotion.is_some())
                .count(),
            8,
            "four by pushing, four by capturing"
        );
        assert_eq!(p.san(uci("e7e8q")), "e8=Q+");
        assert_eq!(p.san(uci("e7d8n")), "exd8=N");
        assert_eq!(after(p, "e7d8r").fen(), "3R3k/8/8/8/8/8/8/K7 b - - 0 60");
    }

    #[test]
    fn san_tells_pieces_apart() {
        let start = Position::default();
        assert_eq!(start.san(uci("g1f3")), "Nf3");
        assert_eq!(start.san(uci("e2e4")), "e4");
        // By the file, then the rank, then both.
        assert_eq!(san("4k3/8/8/8/8/8/8/R3K2R w - - 0 1", "a1d1"), "Rd1");
        assert_eq!(san("6k1/8/8/8/8/8/K7/R6R w - - 0 1", "a1d1"), "Rad1");
        assert_eq!(san("R7/6k1/8/8/8/K7/8/R7 w - - 0 1", "a1a2"), "Ra2");
        assert_eq!(san("7k/R7/8/8/8/8/6K1/R7 w - - 0 1", "a1a4"), "R1a4");
        assert_eq!(san("8/k7/8/8/4Q2Q/8/8/K6Q w - - 0 1", "h4e1"), "Qh4e1");
        // A pinned rival is no rival.
        assert_eq!(san("4r2k/8/8/8/8/4N3/8/N3K3 w - - 0 1", "a1c2"), "Nc2");
        assert_eq!(san("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1", "e1c1"), "O-O-O");
        assert_eq!(san("5k2/8/8/8/8/8/8/4K2R w K - 0 1", "e1g1"), "O-O+");
        assert_eq!(san("7k/8/8/3p4/8/8/8/K2Q4 w - - 0 1", "d1d5"), "Qxd5");
    }

    #[test]
    fn checkmate_and_stalemate() {
        let p = after(Position::default(), "f2f3 e7e5 g2g4");
        assert_eq!(p.ending(), None);
        assert_eq!(p.san(uci("d8h4")), "Qh4#");
        let mate = after(p, "d8h4");
        assert_eq!(mate.ending(), Some(Ending::Checkmate));
        assert_eq!(mate.turn(), Color::White);
        assert!(mate.legal_moves().is_empty());

        let stale = fen("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1");
        assert_eq!(stale.ending(), Some(Ending::Stalemate));
    }

    #[test]
    fn insufficient_material() {
        for (text, expected) in [
            ("4k3/8/8/8/8/8/8/4K3 w - - 0 1", true),
            ("4k3/8/8/8/8/8/8/3NK3 w - - 0 1", true),
            ("3bk3/8/8/8/8/8/8/4K3 w - - 0 1", true),
            // c1 and f8 are both dark; c1 and c8 are not.
            ("4kb2/8/8/8/8/8/8/2B1K3 w - - 0 1", true),
            ("2b1k3/8/8/8/8/8/8/2B1K3 w - - 0 1", false),
            ("4k3/8/8/8/8/8/8/2NNK3 w - - 0 1", false),
            ("3nk3/8/8/8/8/8/8/3NK3 w - - 0 1", false),
            ("4k3/7p/8/8/8/8/8/4K3 w - - 0 1", false),
            ("4k3/8/8/8/8/8/8/R3K3 w - - 0 1", false),
        ] {
            assert_eq!(fen(text).insufficient_material(), expected, "{text}");
        }
        let p = fen("3nk3/7p/8/8/8/8/8/2BNK3 w - - 0 1");
        assert!(p.can_mate(Color::White) && p.can_mate(Color::Black));
        let p = fen("3nk3/8/8/8/8/8/8/3QK3 w - - 0 1");
        assert!(p.can_mate(Color::White) && !p.can_mate(Color::Black));
    }

    #[test]
    fn the_halfmove_counter_restarts_on_pawns_and_captures() {
        let p = after(Position::default(), "g1f3 g8f6 f3e5 f6e4");
        assert_eq!(p.halfmove(), 4);
        assert_eq!(after(p.clone(), "d2d3").halfmove(), 0);
        assert_eq!(after(p, "e5d7").halfmove(), 0);
    }

    #[test]
    fn placements_repeat_with_rights_and_en_passant() {
        let start = Position::default();
        let shuffled = after(start.clone(), "g1f3 g8f6 f3g1 f6g8");
        assert_eq!(shuffled.placement(), start.placement());
        // Same pieces, but the rook lost its castling right.
        let p = fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1");
        let q = after(p.clone(), "h1h2 h8h7 h2h1 h7h8");
        assert_ne!(p.placement(), q.placement());
    }
}
