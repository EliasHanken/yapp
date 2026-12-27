//! A move as somebody types it: by squares (`g1f3`, `e7e8q`) or as people write it (`Nf3`,
//! `exd5`, `Nbd2`, `O-O`, `e8=Q`). What isn't clear is never guessed.
//!
//! - Small letters do for `n`, `r`, `q`, `k` and `o-o`. A small `b` is always the b file.
//! - A pawn that takes says its file, and an `x` needs something to take. `x` itself, `+`
//!   and `#` may be left out.

use super::position::{File, Move, Piece, Position, Rank, Square};

/// Why a move typed isn't one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unclear {
    /// Not written like a move at all.
    NotAMove,
    /// Written like one, but it can't be played here.
    Impossible,
    /// Several pieces could do it: these.
    WhichOne(Vec<Move>),
    /// The pawn gets to the other end, and nobody said what it becomes.
    BecomesWhat,
}

/// What was typed, taken apart. Without a `piece` and with both `file` and `rank` it's a
/// move by squares, of whatever stands there.
struct Typed {
    piece: Option<Piece>,
    file: Option<File>,
    rank: Option<Rank>,
    takes: bool,
    to: Square,
    becomes: Option<Piece>,
}

/// Longer than any move is written, spaces and marks and all.
const LONGEST: usize = 16;

/// The move `typed` means in `position`.
pub fn read(position: &Position, typed: &str) -> Result<Move, Unclear> {
    if typed.len() > LONGEST {
        return Err(Unclear::NotAMove);
    }
    let typed: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    let typed = typed.trim_end_matches(['+', '#', '!', '?']);
    let fits: Vec<Move> = match typed.replace(['o', '0'], "O").as_str() {
        castling @ ("O-O" | "O-O-O") => {
            let to = if castling == "O-O" { File::G } else { File::C };
            let all = position.moves().into_iter();
            all.filter(|mv| position.castles(*mv) && mv.to.file() == to)
                .collect()
        }
        _ => {
            let typed = apart(typed).ok_or(Unclear::NotAMove)?;
            let all = position.moves().into_iter();
            let fits: Vec<Move> = all.filter(|mv| typed.fits(position, *mv)).collect();
            if typed.becomes.is_none() && fits.iter().any(|mv| mv.becomes.is_some()) {
                return Err(Unclear::BecomesWhat);
            }
            let exact = fits.into_iter().filter(|mv| mv.becomes == typed.becomes);
            exact.collect()
        }
    };
    match fits.as_slice() {
        [] => Err(Unclear::Impossible),
        [one] => Ok(*one),
        _ => Err(Unclear::WhichOne(fits)),
    }
}

impl Typed {
    fn by_squares(&self) -> bool {
        self.piece.is_none() && self.file.is_some() && self.rank.is_some()
    }

    /// Whether `mv` is meant, whatever a pawn becomes.
    fn fits(&self, position: &Position, mv: Move) -> bool {
        let takes = position.takes(mv);
        let way = self.by_squares() || {
            let piece = self.piece.unwrap_or(Piece::Pawn);
            let said = piece != Piece::Pawn || !takes || self.file.is_some();
            position.piece(mv.from) == Some(piece) && said && !position.castles(mv)
        };
        way && mv.to == self.to
            && self.file.is_none_or(|file| file == mv.from.file())
            && self.rank.is_none_or(|rank| rank == mv.from.rank())
            && (takes || !self.takes)
    }
}

fn apart(typed: &str) -> Option<Typed> {
    let mut left: Vec<char> = typed.chars().collect();
    let mut becomes = None;
    if left.last()?.is_ascii_alphabetic() {
        becomes = Some(match left.pop()?.to_ascii_lowercase() {
            'q' => Piece::Queen,
            'r' => Piece::Rook,
            'b' => Piece::Bishop,
            'n' => Piece::Knight,
            _ => return None,
        });
        left.pop_if(|c| *c == '=');
    }
    let rank = left.pop()?.try_into().ok()?;
    let to = Square::new(left.pop()?.try_into().ok()?, rank);
    let takes = left.pop_if(|c| *c == 'x').is_some();
    if !takes {
        left.pop_if(|c| *c == '-');
    }
    let rank = left.pop_if(|c| c.is_ascii_digit());
    let file = left.pop_if(|c| ('a'..='h').contains(c));
    let piece = match left.pop() {
        None => None,
        Some('N' | 'n') => Some(Piece::Knight),
        Some('B') => Some(Piece::Bishop),
        Some('R' | 'r') => Some(Piece::Rook),
        Some('Q' | 'q') => Some(Piece::Queen),
        Some('K' | 'k') => Some(Piece::King),
        Some(_) => return None,
    };
    if !left.is_empty() {
        return None;
    }
    Some(Typed {
        piece,
        file: file.map(File::try_from).transpose().ok()?,
        rank: rank.map(Rank::try_from).transpose().ok()?,
        takes,
        to,
        becomes,
    })
}
