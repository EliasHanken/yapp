//! One game between two sides: the board, whose turn it is, every end, and the clocks.
//!
//! It knows no players, no server and no time: the desk that owns it says who is on which
//! side, and what time it is. What a page or the other player gets to hear is the desk's
//! too; the questions here ([`Game::moves`], [`Game::played`], [`Game::left`],
//! [`Game::ended`]) are what it's made from.
//!
//! **Any call that's told the time can end the game,** also one that refuses: a move that
//! comes too late is [`Refused::Over`]. So look at [`Game::ended`] after each.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use super::clock::{CLAIM, Clock, Limit};
use super::notation::{self, Unclear};
use super::position::{Move, Piece, Position, Side, Stuck};

/// So many half moves without a capture or a pawn move are a draw: 50 of each side.
const QUIET: u8 = 100;
/// The longest a game gets, in half moves, so that each fits where it's kept: a thousand
/// moves of each side. The longest played in a tournament had 269.
pub const LONGEST: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    Mate,
    GaveUp,
    /// Left for good, by their own choice.
    Left,
    Time,
    /// Gone for a minute, and the other claimed it.
    Claimed,
    /// A draw offered and taken.
    Agreed,
    /// Not in check, and no move left.
    NoMove,
    /// The same position three times.
    ThreeTimes,
    FiftyMoves,
    /// Neither could ever mate.
    TooFew,
    /// [`LONGEST`].
    TooLong,
    /// Nobody won and it counts for nothing: it ended before both had moved, or somebody
    /// was taken out.
    CalledOff,
}

/// How a game ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct End {
    pub why: Why,
    /// Whose doing it was: mated, given up, left, out of time, gone. Without a [`winner`] it
    /// was a draw all the same, since the other could never have mated.
    ///
    /// [`winner`]: End::winner
    pub loser: Option<Side>,
    pub winner: Option<Side>,
}

/// One half move that was played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Played {
    pub mv: Move,
    /// As people write it, like `Nf3`.
    pub said: String,
    /// What it took from the other side.
    pub took: Option<Piece>,
}

/// Why nothing was done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The game is over, perhaps only just.
    Over,
    /// The clocks stand still: the bot or the server is away.
    Still,
    /// Meant for a board that has moved on, or one that isn't there yet.
    OtherBoard,
    NotYourTurn,
    Move(Unclear),
    /// They offered a draw already, and the other hasn't moved since.
    OfferedAlready,
    /// There's no offer of the other's to answer.
    NoOffer,
    /// The other is here, or hasn't been gone for long enough.
    TooSoon,
}

/// The offers of a draw.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Offers {
    /// Who has offered since the other's last move.
    pub made: [bool; 2],
    /// Whose offer stands.
    pub stands: Option<Side>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub(super) limit: Limit,
    pub(super) clock: Clock,
    pub(super) offers: Offers,
    pub(super) end: Option<End>,
    position: Position,
    played: Vec<Played>,
    /// Every position since the last capture or pawn move, today's too: none before can
    /// come again.
    lately: Vec<Position>,
}

impl Game {
    pub fn new(limit: Limit, now: OffsetDateTime) -> Game {
        Game::from(Position::start(), limit, Clock::new(limit, now))
    }

    pub(super) fn from(position: Position, limit: Limit, clock: Clock) -> Game {
        Game {
            limit,
            clock,
            offers: Offers::default(),
            end: None,
            lately: vec![position.clone()],
            position,
            played: Vec::new(),
        }
    }

    /// A game going on at a position, as if both had moved.
    #[cfg(test)]
    pub fn at(fen: &str, limit: Limit, now: OffsetDateTime) -> Game {
        let mut game = Game::from(Position::at(fen), limit, Clock::new(limit, now));
        let before = Played {
            mv: game.position.moves()[0],
            said: "before".to_owned(),
            took: None,
        };
        game.played = vec![before; 2 + game.turn() as usize];
        game
    }

    /// `side` plays what `typed` says (`e2e4`, `Nf3`, `e8=Q`) on the board after `ply` half
    /// moves: one meant for the board before never becomes the next move.
    pub fn play(
        &mut self,
        side: Side,
        ply: usize,
        typed: &str,
        now: OffsetDateTime,
    ) -> Result<&Played, Refused> {
        self.on(now)?;
        if self.clock.is_still() {
            return Err(Refused::Still);
        }
        // Whoever moves is at the board.
        self.clock.here(side);
        if ply != self.ply() {
            return Err(Refused::OtherBoard);
        }
        if side != self.turn() {
            return Err(Refused::NotYourTurn);
        }
        let mv = notation::read(&self.position, typed).map_err(Refused::Move)?;
        self.put(mv).ok_or(Refused::Move(Unclear::Impossible))?;
        self.clock.moved(self.ply());
        // It says no to a draw offered, and the other may offer again.
        self.offers.made[side.other() as usize] = false;
        self.offers.stands.take_if(|by| *by != side);
        self.played.last().ok_or(Refused::OtherBoard)
    }

    /// Put `mv` on the board, and see if that ends the game.
    pub(super) fn put(&mut self, mv: Move) -> Option<()> {
        let took = self.position.takes(mv).then(|| {
            // En passant takes from beside the square.
            self.position.piece(mv.to).unwrap_or(Piece::Pawn)
        });
        let said = self.position.play(mv)?;
        self.played.push(Played { mv, said, took });
        if self.position.quiet() == 0 {
            self.lately.clear();
        }
        self.lately.push(self.position.clone());
        self.end = self.by_the_board();
        Some(())
    }

    /// The end that the board itself makes. Mate comes before any draw.
    fn by_the_board(&self) -> Option<End> {
        let (now, turn) = (&self.position, self.turn());
        let draw = |why| End {
            why,
            loser: None,
            winner: None,
        };
        match now.stuck() {
            Some(Stuck::Mate) => {
                return Some(End {
                    why: Why::Mate,
                    loser: Some(turn),
                    winner: Some(turn.other()),
                });
            }
            Some(Stuck::NoMove) => return Some(draw(Why::NoMove)),
            None => {}
        }
        let times = self.lately.iter().filter(|p| p.same(now)).count();
        match () {
            () if !Side::BOTH.iter().any(|s| now.could_mate(*s)) => Some(draw(Why::TooFew)),
            () if times >= 3 => Some(draw(Why::ThreeTimes)),
            () if now.quiet() >= QUIET => Some(draw(Why::FiftyMoves)),
            () if self.ply() >= LONGEST => Some(draw(Why::TooLong)),
            () => None,
        }
    }

    /// Let the time pass. Call it at [`Game::next`] at the latest.
    pub fn tick(&mut self, now: OffsetDateTime) {
        if self.end.is_none() && self.clock.pass(self.ply(), now) {
            self.lost(Why::Time, self.turn());
        }
    }

    /// The time passes, and the game must still be going on.
    fn on(&mut self, now: OffsetDateTime) -> Result<(), Refused> {
        self.tick(now);
        self.end.map_or(Ok(()), |_| Err(Refused::Over))
    }

    /// `loser` lost it by `why`, which isn't the board's doing.
    fn lost(&mut self, why: Why, loser: Side) {
        self.end = Some(self.judged(why, Some(loser)));
    }

    /// What `why` comes to: nothing before both have moved, and a draw if the one who would
    /// win could never mate.
    pub(super) fn judged(&self, why: Why, loser: Option<Side>) -> End {
        if self.ply() < 2 {
            return CALLED_OFF;
        }
        let winner = loser.map(Side::other);
        End {
            why,
            loser,
            winner: winner.filter(|side| self.position.could_mate(*side)),
        }
    }

    pub fn give_up(&mut self, side: Side, now: OffsetDateTime) -> Result<(), Refused> {
        self.on(now)?;
        self.lost(Why::GaveUp, side);
        Ok(())
    }

    /// `side` left the channel or the community, or wants to be forgotten: their own choice.
    /// If it wasn't, it's [`Game::call_off`].
    pub fn leave(&mut self, side: Side, now: OffsetDateTime) -> Result<(), Refused> {
        self.on(now)?;
        self.lost(Why::Left, side);
        Ok(())
    }

    /// Nobody wins: somebody was taken out, or it's our fault.
    pub fn call_off(&mut self, now: OffsetDateTime) -> Result<(), Refused> {
        self.on(now)?;
        self.end = Some(CALLED_OFF);
        Ok(())
    }

    /// Offer a draw, on one's own turn or the other's, once until the other has moved. If
    /// the other's offer stands, that takes it.
    pub fn offer(&mut self, side: Side, now: OffsetDateTime) -> Result<(), Refused> {
        self.on(now)?;
        if self.offers.stands == Some(side.other()) {
            return self.accept(side, now);
        }
        if std::mem::replace(&mut self.offers.made[side as usize], true) {
            return Err(Refused::OfferedAlready);
        }
        self.offers.stands = Some(side);
        Ok(())
    }

    /// `side` takes the other's offer.
    pub fn accept(&mut self, side: Side, now: OffsetDateTime) -> Result<(), Refused> {
        self.answered(side, now)?;
        self.end = Some(self.judged(Why::Agreed, None));
        Ok(())
    }

    /// `side` says no to the other's offer.
    pub fn refuse(&mut self, side: Side, now: OffsetDateTime) -> Result<(), Refused> {
        self.answered(side, now)
    }

    fn answered(&mut self, side: Side, now: OffsetDateTime) -> Result<(), Refused> {
        self.on(now)?;
        let other = self.offers.stands.take_if(|by| *by != side);
        other.map(drop).ok_or(Refused::NoOffer)
    }

    /// `side` claims the win, since the other is gone.
    pub fn claim(&mut self, side: Side, now: OffsetDateTime) -> Result<(), Refused> {
        self.on(now)?;
        if self.clock.is_still() {
            return Err(Refused::Still);
        }
        if !self.may_claim(side) {
            return Err(Refused::TooSoon);
        }
        self.lost(Why::Claimed, side.other());
        Ok(())
    }

    /// Whether the other has been gone for long enough, as of the last time told.
    pub fn may_claim(&self, side: Side) -> bool {
        let gone = self.clock.gone_for(side.other());
        self.end.is_none() && !self.clock.is_still() && gone.is_some_and(|long| long >= CLAIM)
    }

    /// Whether time, a claim, giving up or leaving would give `side` the win, or a draw.
    pub fn could_win(&self, side: Side) -> bool {
        self.position.could_mate(side)
    }

    /// `side` is at the board, for the first time or again.
    pub fn here(&mut self, side: Side, now: OffsetDateTime) {
        self.tick(now);
        if !self.clock.is_still() {
            self.clock.here(side);
        }
    }

    /// `side`'s line dropped, or they closed the game. Their clock goes on.
    pub fn gone(&mut self, side: Side, now: OffsetDateTime) {
        self.tick(now);
        self.clock.gone(side);
    }

    /// `side` is a computer: always at the board, and its thinking costs it nothing. It has to
    /// wait in line for the one engine that thinks.
    pub fn is_computers(&mut self, side: Side, now: OffsetDateTime) {
        self.tick(now);
        match self.turn() == side {
            true => self.clock.awaits(side),
            false => self.here(side, now),
        }
    }

    /// The bot lost the table: the clocks stand still.
    pub fn stand_still(&mut self, now: OffsetDateTime) {
        self.tick(now);
        self.clock.stand_still();
    }

    /// The bot is back at the table. The clocks go on when the player to move is at the
    /// board, or after a minute. Then say [`Game::here`] for everybody who is.
    pub fn go_on(&mut self, now: OffsetDateTime) {
        self.tick(now);
        self.clock.go_on();
    }

    /// Whether the clock of the player to move counts right now.
    pub fn runs(&self) -> bool {
        self.end.is_none() && self.clock.runs(self.ply())
    }

    /// When to call [`Game::tick`] next, unless the game is over.
    pub fn next(&self, now: OffsetDateTime) -> Option<OffsetDateTime> {
        let soon = self.clock.next(self.ply());
        self.end.is_none().then(|| now + soon)
    }

    /// What `side` has left for the game, as of the last time told.
    pub fn left(&self, side: Side) -> Duration {
        self.clock.left(side)
    }

    /// What the player to move has left for their first move, if it's that.
    pub fn first_move(&self) -> Option<Duration> {
        (self.end.is_none() && self.ply() < 2).then(|| self.clock.first())
    }

    /// Whose offer of a draw stands.
    pub fn offered(&self) -> Option<Side> {
        self.offers.stands.filter(|_| self.end.is_none())
    }

    /// Whether `side` may offer one, or take the other's.
    pub fn may_offer(&self, side: Side) -> bool {
        self.end.is_none()
            && (self.offers.stands == Some(side.other()) || !self.offers.made[side as usize])
    }

    /// Whether the bot was away, and `side` isn't back at the board yet.
    pub fn is_awaited(&self, side: Side) -> bool {
        self.clock.is_awaited(side)
    }

    /// Whether `side` isn't at the board, as far as it's known.
    pub fn is_gone(&self, side: Side) -> bool {
        self.clock.gone_for(side).is_some()
    }

    pub fn limit(&self) -> Limit {
        self.limit
    }

    /// How many half moves were played.
    pub fn ply(&self) -> usize {
        self.played.len()
    }

    pub fn turn(&self) -> Side {
        self.position.turn()
    }

    pub fn position(&self) -> &Position {
        &self.position
    }

    pub fn played(&self) -> &[Played] {
        &self.played
    }

    /// What the player to move may play. Nothing once it's over.
    pub fn moves(&self) -> Vec<Move> {
        match self.end {
            Some(_) => Vec::new(),
            None => self.position.moves(),
        }
    }

    pub fn ended(&self) -> Option<End> {
        self.end
    }
}

pub(super) const CALLED_OFF: End = End {
    why: Why::CalledOff,
    loser: None,
    winner: None,
};
