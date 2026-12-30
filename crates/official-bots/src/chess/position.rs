//! One position on the board, and what may be played in it. The only file that knows the
//! library (`cozy-chess`), so the rest speaks of moves as people and pages do: castling is
//! the king's move, `e1g1`.

use std::fmt;

use cozy_chess::util::{display_san_move, parse_uci_move};
use cozy_chess::{BitBoard, Board, Color};
pub use cozy_chess::{File, Piece, Rank, Square};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    #[serde(rename = "w")]
    White,
    #[serde(rename = "b")]
    Black,
}

impl Side {
    pub const BOTH: [Side; 2] = [Side::White, Side::Black];

    pub fn other(self) -> Side {
        match self {
            Side::White => Side::Black,
            Side::Black => Side::White,
        }
    }

    /// Whose half move it is after `ply` of them.
    pub fn after(ply: usize) -> Side {
        Side::BOTH[ply % 2]
    }

    fn color(self) -> Color {
        match self {
            Side::White => Color::White,
            Side::Black => Color::Black,
        }
    }
}

/// A half move by its squares. Shown as `g1f3`, or `e7e8q` with what the pawn becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Move {
    pub from: Square,
    pub to: Square,
    pub becomes: Option<Piece>,
}

impl fmt::Display for Move {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.from, self.to)?;
        self.becomes.map_or(Ok(()), |piece| write!(f, "{piece}"))
    }
}

/// How a position ends the game by itself, whatever came before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stuck {
    /// In check without a move.
    Mate,
    /// Not in check, and without a move.
    NoMove,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Position(Board);

impl Position {
    pub fn start() -> Position {
        Position(Board::startpos())
    }

    /// A position by its FEN.
    #[cfg(test)]
    pub fn at(fen: &str) -> Position {
        Position(fen.parse().unwrap_or_else(|e| panic!("{fen}: {e}")))
    }

    #[cfg(test)]
    pub fn board(&self) -> &Board {
        &self.0
    }

    pub fn turn(&self) -> Side {
        match self.0.side_to_move() {
            Color::White => Side::White,
            Color::Black => Side::Black,
        }
    }

    /// Every move that may be played.
    pub fn moves(&self) -> Vec<Move> {
        let mut all = Vec::with_capacity(48);
        self.0.generate_moves(|some| {
            all.extend(some.into_iter().map(|mv| self.ours(mv)));
            false
        });
        all
    }

    /// Play `mv`, and say it as people write it: `Nf3`, `exd5`, `O-O`, `e8=Q#`. Nothing
    /// happens if it may not be played.
    pub fn play(&mut self, mv: Move) -> Option<String> {
        let theirs = self.theirs(mv)?;
        let said = display_san_move(&self.0, theirs).to_string();
        self.0.try_play(theirs).ok()?;
        Some(said)
    }

    /// The library writes castling as the king taking its own rook.
    fn ours(&self, mv: cozy_chess::Move) -> Move {
        let castles = self.0.colors(self.0.side_to_move()).has(mv.to);
        let to = match castles {
            true if mv.to.file() > mv.from.file() => Square::new(File::G, mv.to.rank()),
            true => Square::new(File::C, mv.to.rank()),
            false => mv.to,
        };
        Move {
            from: mv.from,
            to,
            becomes: mv.promotion,
        }
    }

    /// The library's move, if `mv` may be played.
    fn theirs(&self, mv: Move) -> Option<cozy_chess::Move> {
        // Its own spelling of castling isn't one of ours.
        if self.0.colors(self.turn().color()).has(mv.to) {
            return None;
        }
        let theirs = parse_uci_move(&self.0, &mv.to_string()).ok()?;
        self.0.is_legal(theirs).then_some(theirs)
    }

    pub fn piece(&self, on: Square) -> Option<Piece> {
        self.0.piece_on(on)
    }

    /// Whether `mv` is castling: the only move of a king by two files.
    pub fn castles(&self, mv: Move) -> bool {
        self.piece(mv.from) == Some(Piece::King)
            && (mv.from.file() as i8).abs_diff(mv.to.file() as i8) == 2
    }

    /// Whether `mv` takes something, en passant too.
    pub fn takes(&self, mv: Move) -> bool {
        self.piece(mv.to).is_some()
            || (self.piece(mv.from) == Some(Piece::Pawn) && mv.from.file() != mv.to.file())
    }

    pub fn stuck(&self) -> Option<Stuck> {
        match self.0.generate_moves(|_| true) {
            true => None,
            false if self.0.checkers().is_empty() => Some(Stuck::NoMove),
            false => Some(Stuck::Mate),
        }
    }

    pub fn in_check(&self) -> bool {
        !self.0.checkers().is_empty()
    }

    /// Where the pieces are, as the first part of a FEN says it: `rnbqkbnr/pppppppp/8/…`.
    pub fn pieces(&self) -> String {
        let all = self.0.to_string();
        all.split(' ').next().unwrap_or_default().to_owned()
    }

    /// Half moves since the last capture or pawn move, 100 at most.
    pub fn quiet(&self) -> u8 {
        self.0.halfmove_clock()
    }

    /// The same by the official rules: pieces, side to move, castling, and en passant only
    /// if a pawn can really take. Not the library's `same_position`: for that, any piece
    /// that may go to the square stepped over counts as en passant.
    pub fn same(&self, other: &Position) -> bool {
        let (a, b) = (&self.0, &other.0);
        a.side_to_move() == b.side_to_move()
            && Color::ALL
                .iter()
                .all(|c| a.colors(*c) == b.colors(*c) && a.castle_rights(*c) == b.castle_rights(*c))
            && Piece::ALL.iter().all(|p| a.pieces(*p) == b.pieces(*p))
            && self.en_passant() == other.en_passant()
    }

    /// The square a pawn stepped over, if another can take it there.
    fn en_passant(&self) -> Option<Square> {
        let board = &self.0;
        let side = board.side_to_move();
        let to = Square::new(board.en_passant()?, Rank::Sixth.relative_to(side));
        let mut pawns = board.colored_pieces(side, Piece::Pawn).iter();
        let takes = pawns.any(|from| {
            board.is_legal(cozy_chess::Move {
                from,
                to,
                promotion: None,
            })
        });
        takes.then_some(to)
    }

    /// Whether `side` could still mate, however badly the other plays: by the pieces left,
    /// as the table in the plan has it (section 3). A locked board isn't seen.
    pub fn could_mate(&self, side: Side) -> bool {
        let of = |side: Side, piece| self.0.colored_pieces(side.color(), piece);
        let mine = |piece| of(side, piece);
        let has = |piece| !of(side.other(), piece).is_empty();
        let (knights, bishops) = (mine(Piece::Knight), mine(Piece::Bishop));
        let strong = [Piece::Pawn, Piece::Rook, Piece::Queen];
        if strong.into_iter().any(|piece| !mine(piece).is_empty()) {
            return true;
        }
        let (light, dark) = (BitBoard::LIGHT_SQUARES, BitBoard::DARK_SQUARES);
        match (knights.len(), bishops.is_empty()) {
            (0, true) => false,
            // What can stand in its own king's way.
            (1, true) => {
                has(Piece::Pawn) || has(Piece::Knight) || has(Piece::Bishop) || has(Piece::Rook)
            }
            (0, false) => {
                let all = bishops | of(side.other(), Piece::Bishop);
                let both_colours = !all.is_disjoint(light) && !all.is_disjoint(dark);
                both_colours || has(Piece::Pawn) || has(Piece::Knight)
            }
            _ => true,
        }
    }
}
