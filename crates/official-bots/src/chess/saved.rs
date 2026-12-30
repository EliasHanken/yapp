//! A game written down, to go on after a restart or to look through later.
//!
//! - A half move is two letters, so one with forty is less than 300 bytes. Older moves can
//!   lie in a value of their own ([`Game::older`]), which has to be there before
//!   [`Game::write`] leaves them out.
//! - Reading plays every move again: what isn't a real game is refused, and a sum over all
//!   of it finds the rest of what can break. One damaged game never harms those beside it.
//! - A game read back stands still. Who was gone isn't kept: whoever comes back is there.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;

use super::clock::{Clock, FIRST_MOVE, Limit};
use super::game::{CALLED_OFF, Game, Offers, Why};
use super::position::{Move, Piece, Position, Side, Square};

/// What this program writes. One that adds something writes a higher number, and still
/// reads this.
const VERSION: u64 = 1;

/// A game as it's kept. Any JSON at all until [`Game::read`] has looked at it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Written(Value);

/// Why a game can't be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    Damaged,
    /// A later program wrote it: not ours to throw away.
    Newer,
}

#[derive(Deserialize)]
struct Version {
    v: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct First {
    v: u64,
    minutes: u8,
    /// So many half moves come before these, kept elsewhere.
    #[serde(default, skip_serializing_if = "is_zero")]
    before: usize,
    moves: String,
    /// What each has left, in milliseconds.
    left: [u32; 2],
    /// The same for a first move, while it's that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first: Option<u32>,
    /// Who has offered a draw since the other's last move, and whose offer stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    offers: Option<([bool; 2], Option<Side>)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    end: Option<(Why, Option<Side>)>,
    /// Over all of this and the moves before.
    sum: u32,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl First {
    fn summed(&self, before: &str) -> Option<u32> {
        let all = serde_json::to_vec(&First {
            moves: self.moves.clone(),
            sum: 0,
            ..*self
        });
        // FNV-1a: against accidents, not against anyone.
        let bytes = before.bytes().chain(all.ok()?);
        Some(bytes.fold(0x811c_9dc5, |sum, byte| {
            (sum ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        }))
    }
}

impl Game {
    /// The first `count` half moves, to keep elsewhere.
    pub fn older(&self, count: usize) -> String {
        let moves = self.played().iter().enumerate().take(count);
        moves.flat_map(|(ply, p)| letters(ply, p.mv)).collect()
    }

    /// The game as of the last time told, without its first `elsewhere` half moves.
    pub fn write(&self, elsewhere: usize) -> Written {
        let before = elsewhere.min(self.ply());
        let (older, all) = (self.older(before), self.older(self.ply()));
        let millis = |time: Duration| u32::try_from(time.as_millis()).unwrap_or(u32::MAX);
        let offers = self.offers;
        let mut first = First {
            v: VERSION,
            minutes: self.limit.minutes(),
            before,
            moves: all.get(older.len()..).unwrap_or_default().to_owned(),
            left: Side::BOTH.map(|side| millis(self.left(side))),
            first: self.first_move().map(millis),
            offers: (offers != Offers::default()).then_some((offers.made, offers.stands)),
            end: self.end.map(|end| (end.why, end.loser)),
            sum: 0,
        };
        first.sum = first.summed(&older).unwrap_or_default();
        Written(serde_json::to_value(first).unwrap_or_default())
    }

    /// A game written down, with `older` what [`Game::older`] gave for it: as many half
    /// moves as it left out, or more. It stands still until [`Game::go_on`].
    pub fn read(written: &Written, older: &str, now: OffsetDateTime) -> Result<Game, Unread> {
        let version = Version::deserialize(&written.0).map_err(|_| Unread::Damaged)?;
        match version.v {
            VERSION => {
                let first = First::deserialize(&written.0).map_err(|_| Unread::Damaged)?;
                Game::again(first, older, now).ok_or(Unread::Damaged)
            }
            later if later > VERSION => Err(Unread::Newer),
            _ => Err(Unread::Damaged),
        }
    }

    fn again(first: First, older: &str, now: OffsetDateTime) -> Option<Game> {
        let older = older.get(..first.before.checked_mul(2)?)?;
        if first.summed(older)? != first.sum {
            return None;
        }
        let limit = Limit::of_minutes(first.minutes)?;
        let left = first.left.map(|ms| Duration::from_millis(ms.into()));
        let for_first = first.first.map(|ms| Duration::from_millis(ms.into()));
        let for_first = for_first.unwrap_or(FIRST_MOVE);
        if left.iter().any(|left| *left > limit.time()) || for_first > FIRST_MOVE {
            return None;
        }
        let clock = Clock::kept(left, for_first, now);
        let mut game = Game::from(Position::start(), limit, clock);
        let moves = [older, &first.moves].concat();
        for two in moves.as_bytes().chunks(2) {
            let mv = read_letters(game.position(), two)?;
            // Nothing is played after the end.
            if game.end.is_some() {
                return None;
            }
            game.put(mv)?;
        }
        if let Some((made, stands)) = first.offers {
            game.offers = Offers { made, stands };
        }
        let by_the_board = game.end.map(|end| (end.why, end.loser));
        match first.end {
            end if end == by_the_board => {}
            Some((why, loser)) if by_the_board.is_none() => {
                let end = match (why, loser) {
                    (Why::GaveUp | Why::Left | Why::Time | Why::Claimed, Some(_))
                    | (Why::Agreed, None) => game.judged(why, loser),
                    (Why::CalledOff, None) => CALLED_OFF,
                    _ => return None,
                };
                game.end = (end.why == why).then_some(end);
                game.end?;
            }
            _ => return None,
        }
        // One that goes on has time to go on with.
        let out = match game.ply() {
            0 | 1 => for_first.is_zero(),
            _ => game.left(game.turn()).is_zero(),
        };
        (game.end.is_some() || !out).then_some(game)
    }
}

const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// What a pawn may become, by how far before the last row it's written.
const BECOMES: [Piece; 4] = [Piece::Queen, Piece::Rook, Piece::Bishop, Piece::Knight];

/// `mv`, the half move after `ply`, as two letters: from where and to where. A pawn that
/// becomes something else than a queen is written one to three rows short of the last,
/// where none can get to from the row before it.
fn letters(ply: usize, mv: Move) -> [char; 2] {
    let short = BECOMES.iter().position(|p| Some(*p) == mv.becomes);
    let to = mv.to as usize;
    let to = match (short, Side::after(ply)) {
        (None, _) => to,
        (Some(short), Side::White) => to - 8 * short,
        (Some(short), Side::Black) => to + 8 * short,
    };
    [mv.from as usize, to].map(|square| char::from(LETTERS[square % 64]))
}

fn read_letters(position: &Position, two: &[u8]) -> Option<Move> {
    let [from, to] = two else { return None };
    let at = |letter: &u8| LETTERS.iter().position(|l| l == letter);
    let (from, to) = (Square::try_index(at(from)?)?, at(to)?);
    let (last, before_last) = match position.turn() {
        Side::White => (7, 6),
        Side::Black => (0, 1),
    };
    let changes = position.piece(from) == Some(Piece::Pawn) && from.rank() as usize == before_last;
    if !changes {
        let to = Square::try_index(to)?;
        return Some(Move {
            from,
            to,
            becomes: None,
        });
    }
    Some(Move {
        from,
        to: Square::try_index(last * 8 + to % 8)?,
        becomes: BECOMES.get((to / 8).abs_diff(last)).copied(),
    })
}
