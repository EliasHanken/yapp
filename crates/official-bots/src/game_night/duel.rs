//! The duel: four in a row, one against one. Someone asks, whoever presses Play takes them
//! on, and a rematch needs both.
//!
//! - A move has [`TURN`]. Whoever lets it run out loses, or, if they hardly played, the
//!   duel is called off: nobody wins by asking someone who walked away.
//! - A button names the move it's for, so a press meant for the board before never becomes
//!   the next move.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_bot::types::UserId;
use yapp_bot::{Card, Message};

use super::board::{Board, COLUMNS, Side};
use super::game::{Clock, Outcome, Person, Points, Press, Pressed, Refused};
use super::words;

/// How long a duel waits for someone to take it.
const OPEN: Duration = Duration::from_secs(10 * 60);
/// How long a move may take.
const TURN: Duration = Duration::from_secs(3 * 60);
/// How long a rematch can be asked for.
const REMATCH: Duration = Duration::from_secs(10 * 60);
/// From this many moves on, running out of time loses: each made two.
const SERIOUS: usize = 4;
const WIN_POINTS: u32 = 3;
const DRAW_POINTS: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    /// Waiting for someone.
    Open,
    Playing,
    /// It ended; one of the two may want a rematch.
    Done {
        end: End,
        again: Option<UserId>,
    },
    /// Nothing more happens; how it ended, if it was played.
    Closed(Option<End>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum End {
    /// Whoever moved last won.
    Won,
    Draw,
    /// Whoever's turn it was ran out of time.
    Late,
    /// Too little was played to count.
    CalledOff,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Duel {
    /// Who asked, until someone took it; then who moves first, and second.
    first: Person,
    second: Option<Person>,
    /// Who asked.
    host: UserId,
    /// Each move's column.
    moves: Vec<u8>,
    stage: Stage,
    /// Which duel on this message.
    round: u32,
    pub(super) clock: Clock,
}

impl Duel {
    pub fn new(host: Person, now: OffsetDateTime) -> Duel {
        Duel {
            host: host.id,
            first: host,
            second: None,
            moves: Vec::new(),
            stage: Stage::Open,
            round: 1,
            clock: Clock::new(OPEN, now),
        }
    }

    pub fn press(&mut self, who: &Person, press: Press, now: OffsetDateTime) -> Pressed {
        match press {
            Press::Join => self.join(who, now),
            Press::Cancel if who.id != self.host => Err(Refused::Because(words::NOT_YOUR_DUEL)),
            Press::Cancel if self.stage != Stage::Open => Err(Refused::Stale),
            Press::Cancel => {
                self.stage = Stage::Closed(None);
                Ok(true)
            }
            Press::Drop { turn, column } => self.drop_disc(who, turn, column, now),
            Press::Again => self.again(who, now),
            Press::Start | Press::Answer { .. } => Err(Refused::Stale),
        }
    }

    fn join(&mut self, who: &Person, now: OffsetDateTime) -> Pressed {
        if self.stage != Stage::Open {
            return match self.side(who.id) {
                Some(_) => Err(Refused::Stale),
                None => Err(Refused::Because(words::TAKEN)),
            };
        }
        if who.id == self.host {
            return Err(Refused::Because(words::YOUR_OWN_DUEL));
        }
        // Whoever takes it is at the keyboard for sure: they begin.
        self.second = Some(std::mem::replace(&mut self.first, who.clone()));
        self.begin(now);
        Ok(true)
    }

    fn begin(&mut self, now: OffsetDateTime) {
        self.moves.clear();
        self.stage = Stage::Playing;
        self.clock = Clock::new(TURN, now);
    }

    fn drop_disc(
        &mut self,
        who: &Person,
        turn: usize,
        column: usize,
        now: OffsetDateTime,
    ) -> Pressed {
        let Some(side) = self.side(who.id) else {
            return Err(Refused::Because(words::NOT_PLAYING));
        };
        if self.stage != Stage::Playing || turn != self.moves.len() {
            return Err(Refused::Stale);
        }
        if side != self.turn() {
            return Err(Refused::Because(words::NOT_YOUR_TURN));
        }
        let column = match u8::try_from(column) {
            Ok(at) if Board::after(&self.moves).has_room(column) => at,
            _ => return Err(Refused::Because(words::COLUMN_FULL)),
        };
        self.moves.push(column);
        let board = Board::after(&self.moves);
        match () {
            () if !board.winning().is_empty() => self.end(End::Won, now),
            () if board.is_full() => self.end(End::Draw, now),
            () => self.clock = Clock::new(TURN, now),
        }
        Ok(true)
    }

    fn again(&mut self, who: &Person, now: OffsetDateTime) -> Pressed {
        if self.side(who.id).is_none() {
            return Err(Refused::Because(words::NOT_PLAYING));
        }
        let Stage::Done { again, .. } = &mut self.stage else {
            return Err(Refused::Stale);
        };
        match again {
            None => *again = Some(who.id),
            Some(first) if *first == who.id => return Ok(false),
            Some(_) => {
                // The other one begins this time.
                if let Some(second) = &mut self.second {
                    std::mem::swap(&mut self.first, second);
                }
                self.round += 1;
                self.begin(now);
            }
        }
        Ok(true)
    }

    /// Whether `who` pressing Rematch would start another duel.
    pub fn agreed_by(&self, who: UserId) -> bool {
        self.side(who).is_some()
            && matches!(self.stage, Stage::Done { again: Some(first), .. } if first != who)
    }

    fn end(&mut self, end: End, now: OffsetDateTime) {
        self.stage = Stage::Done { end, again: None };
        self.clock = Clock::new(REMATCH, now);
    }

    pub fn tick(&mut self, now: OffsetDateTime) {
        if !self.clock.is_out(now) {
            return;
        }
        match self.stage {
            Stage::Open => self.stage = Stage::Closed(None),
            Stage::Playing if self.moves.len() >= SERIOUS => self.end(End::Late, now),
            Stage::Playing => self.end(End::CalledOff, now),
            Stage::Done { end, .. } => self.stage = Stage::Closed(Some(end)),
            Stage::Closed(_) => {}
        }
    }

    pub fn wake(&mut self, now: OffsetDateTime) {
        if !self.clock.is_forgotten(now) {
            return;
        }
        match self.stage {
            Stage::Open => self.stage = Stage::Closed(None),
            Stage::Playing => self.stage = Stage::Closed(Some(End::CalledOff)),
            Stage::Done { end, .. } => self.stage = Stage::Closed(Some(end)),
            Stage::Closed(_) => {}
        }
    }

    pub fn next(&self, now: OffsetDateTime) -> OffsetDateTime {
        self.clock.ends(now)
    }

    pub fn is_on(&self) -> bool {
        matches!(self.stage, Stage::Open | Stage::Playing)
    }

    pub fn is_closed(&self) -> bool {
        matches!(self.stage, Stage::Closed(_))
    }

    pub fn host(&self) -> UserId {
        self.host
    }

    pub fn stage_number(&self) -> (u32, usize, u8) {
        let stage = match &self.stage {
            Stage::Open => 0,
            Stage::Playing => 1,
            Stage::Done { again: None, .. } => 2,
            Stage::Done { again: Some(_), .. } => 3,
            Stage::Closed(_) => 4,
        };
        (self.round, self.moves.len(), stage)
    }

    fn side(&self, who: UserId) -> Option<Side> {
        match &self.second {
            _ if self.first.id == who => Some(Side::First),
            Some(second) if second.id == who => Some(Side::Second),
            _ => None,
        }
    }

    fn player(&self, side: Side) -> &Person {
        match (side, &self.second) {
            (Side::Second, Some(second)) => second,
            _ => &self.first,
        }
    }

    /// Whose move it is.
    fn turn(&self) -> Side {
        Side::of_move(self.moves.len())
    }

    fn ended(&self) -> Option<End> {
        match self.stage {
            Stage::Done { end, .. } => Some(end),
            Stage::Closed(end) => end,
            Stage::Open | Stage::Playing => None,
        }
    }

    /// Who won, if someone did. Whoever moved last isn't the one to move.
    fn winner(&self) -> Option<Side> {
        matches!(self.ended()?, End::Won | End::Late).then(|| self.turn().other())
    }

    pub fn outcome(&self) -> Option<Outcome> {
        let end = self.ended()?;
        let both = [Side::First, Side::Second].map(|side| {
            let won = self.winner() == Some(side);
            Points {
                who: self.player(side).id,
                points: match end {
                    End::Won | End::Late if won => WIN_POINTS,
                    End::Draw => DRAW_POINTS,
                    _ => 0,
                },
                won,
            }
        });
        (end != End::CalledOff).then(|| Outcome {
            round: self.round,
            points: both.to_vec(),
        })
    }

    pub fn message(&self, now: OffsetDateTime) -> Message {
        match &self.stage {
            Stage::Open => Message::text(format!(
                "{} is up for a duel: four in a row. Who takes it?",
                self.first.name
            ))
            .card(
                Card::new()
                    .people("Asked by", [self.host])
                    .text(
                        "Take turns dropping a disc. Four in a row wins: across, up or diagonally.",
                    )
                    .time("Open until", self.clock.ends(now)),
            )
            .primary(words::JOIN, "Play")
            .button(words::CANCEL, "Cancel"),
            Stage::Playing => self.playing(now),
            Stage::Done { again, .. } => {
                let message = Message::text(self.said()).card(self.result(*again));
                message.primary(words::AGAIN, "Rematch")
            }
            Stage::Closed(None) => {
                Message::text(format!("{}'s duel is off: nobody played.", self.first.name))
            }
            Stage::Closed(Some(_)) => Message::text(self.said()).card(self.result(None)),
        }
    }

    fn playing(&self, now: OffsetDateTime) -> Message {
        let turn = self.player(self.turn());
        let last = match self.moves.last() {
            Some(column) => {
                let who = self.player(self.turn().other());
                format!("{} played {}. ", who.name, column + 1)
            }
            None => String::new(),
        };
        let board = Board::after(&self.moves);
        let text = format!(
            "{}. {last}{}'s turn.\n{}",
            self.names(),
            turn.name,
            board.draw()
        );
        let card = Card::new()
            .people(format!("Turn {}", self.turn().disc()), [turn.id])
            .time("Move by", self.clock.ends(now));
        (0..COLUMNS).fold(Message::text(text).card(card), |message, column| {
            let label = match board.has_room(column) {
                true => format!("{}", column + 1),
                false => format!("{} is full", column + 1),
            };
            let turn = self.moves.len();
            message.button(format!("{}:{turn}-{column}", words::DROP), label)
        })
    }

    /// "Ada 🔵 against Bo 🔶".
    fn names(&self) -> String {
        let [first, second] =
            [Side::First, Side::Second].map(|s| format!("{} {}", self.player(s).name, s.disc()));
        format!("{first} against {second}")
    }

    /// How it ended, and the board.
    fn said(&self) -> String {
        let name = |side: Side| &self.player(side).name;
        let how = match (self.ended(), self.winner()) {
            (Some(End::Won), Some(won)) => {
                format!("{} wins in {} moves.", name(won), self.moves.len())
            }
            (Some(End::Late), Some(won)) => {
                format!("{} wins: {} ran out of time.", name(won), name(won.other()))
            }
            (Some(End::Draw), _) => "The board is full: it's a draw.".to_owned(),
            _ => "Called off, since it went quiet.".to_owned(),
        };
        let board = Board::after(&self.moves).draw();
        format!("{}. {how}\n{board}", self.names())
    }

    fn result(&self, again: Option<UserId>) -> Card {
        let players = [self.first.id, self.player(Side::Second).id];
        let card = match (self.ended(), self.winner()) {
            (_, Some(won)) => Card::new()
                .people("Winner", [self.player(won).id])
                .row("Worth", format!("{WIN_POINTS} points")),
            (Some(End::Draw), _) => Card::new()
                .people("Draw", players)
                .row("Worth", format!("{DRAW_POINTS} point each")),
            _ => Card::new().people("Played", players),
        };
        card.people("Wants a rematch", again)
    }
}

#[cfg(test)]
mod tests {
    use super::super::game::tests::{NOW, SECOND, buttons, person};
    use super::*;

    /// Bo takes Ada's duel: he moves first.
    fn duel() -> (Duel, Person, Person) {
        let (ada, bo) = (person("Ada"), person("Bo"));
        let mut duel = Duel::new(ada.clone(), NOW);
        assert_eq!(duel.press(&bo, Press::Join, NOW), Ok(true));
        duel.clock.seen(NOW);
        (duel, ada, bo)
    }

    fn drop_in(duel: &mut Duel, who: &Person, column: usize) -> Pressed {
        let turn = duel.moves.len();
        duel.press(who, Press::Drop { turn, column }, NOW)
    }

    /// Both play `columns` in turn, `first` first.
    fn play(duel: &mut Duel, first: &Person, second: &Person, columns: &[usize]) {
        for (n, column) in columns.iter().enumerate() {
            let who = [first, second][n % 2];
            assert_eq!(drop_in(duel, who, *column), Ok(true), "move {n}");
        }
    }

    const FIRST_WINS: &[usize] = &[0, 0, 1, 1, 2, 2, 3];

    #[test]
    fn one_takes_it_and_the_next_is_told_so() {
        let ada = person("Ada");
        let mut duel = Duel::new(ada.clone(), NOW);
        let own = duel.press(&ada, Press::Join, NOW);
        assert_eq!(own, Err(Refused::Because(words::YOUR_OWN_DUEL)));
        let (bo, cy) = (person("Bo"), person("Cy"));
        assert_eq!(duel.press(&bo, Press::Join, NOW), Ok(true));
        let late = duel.press(&cy, Press::Join, NOW);
        assert_eq!(late, Err(Refused::Because(words::TAKEN)));
        assert_eq!(duel.press(&bo, Press::Join, NOW), Err(Refused::Stale));
        assert!(
            duel.message(NOW)
                .body
                .starts_with("Bo 🔵 against Ada 🔶. Bo's turn.")
        );
        assert_eq!(buttons(&duel.message(NOW)), ["1", "2", "3", "4", "5"]);
    }

    #[test]
    fn only_whose_turn_it_is_moves_and_a_press_for_the_board_before_does_nothing() {
        let (mut duel, ada, bo) = duel();
        assert_eq!(
            drop_in(&mut duel, &ada, 0),
            Err(Refused::Because(words::NOT_YOUR_TURN))
        );
        assert_eq!(
            drop_in(&mut duel, &person("Cy"), 0),
            Err(Refused::Because(words::NOT_PLAYING))
        );
        let first = Press::Drop { turn: 0, column: 3 };
        assert_eq!(duel.press(&bo, first, NOW), Ok(true));
        // Pressed twice, and by the other who still sees the empty board.
        assert_eq!(duel.press(&bo, first, NOW), Err(Refused::Stale));
        assert_eq!(duel.press(&ada, first, NOW), Err(Refused::Stale));
        assert_eq!(duel.moves, [3]);
        let said = duel.message(NOW).body;
        assert!(said.contains("Bo played 4. Ada's turn."), "{said}");
    }

    #[test]
    fn a_full_column_says_so_and_takes_no_more() {
        let (mut duel, ada, bo) = duel();
        play(&mut duel, &bo, &ada, &[2; 6]);
        assert_eq!(
            drop_in(&mut duel, &bo, 2),
            Err(Refused::Because(words::COLUMN_FULL))
        );
        assert_eq!(buttons(&duel.message(NOW))[2], "3 is full");
        assert_eq!(
            drop_in(&mut duel, &bo, 9),
            Err(Refused::Because(words::COLUMN_FULL))
        );
    }

    #[test]
    fn four_in_a_row_wins_three_points_and_ends_it() {
        let (mut duel, ada, bo) = duel();
        assert_eq!(duel.outcome(), None);
        play(&mut duel, &bo, &ada, FIRST_WINS);
        let said = duel.message(NOW);
        assert!(said.body.contains("Bo wins in 7 moves."), "{}", said.body);
        assert_eq!(buttons(&said), ["Rematch"]);
        let points = duel.outcome().map(|o| o.points).unwrap_or_default();
        let of = |who: &Person| {
            points
                .iter()
                .find(|p| p.who == who.id)
                .map(|p| (p.points, p.won))
        };
        assert_eq!((of(&bo), of(&ada)), (Some((3, true)), Some((0, false))));
        assert_eq!(drop_in(&mut duel, &ada, 4), Err(Refused::Stale));
    }

    #[test]
    fn a_full_board_is_a_draw_worth_a_point_each() {
        let (mut duel, ada, bo) = duel();
        // Column by column in an order that never makes four.
        let columns = [
            0, 1, 0, 1, 1, 0, 1, 0, 0, 1, 0, 1, 2, 3, 2, 3, 3, 2, 3, 2, 2, 3, 2, 3,
        ];
        play(&mut duel, &bo, &ada, &columns);
        play(&mut duel, &bo, &ada, &[4; 6]);
        assert_eq!(duel.ended(), Some(End::Draw), "{}", duel.message(NOW).body);
        let points = duel.outcome().map(|o| o.points).unwrap_or_default();
        assert!(points.iter().all(|p| p.points == 1 && !p.won));
    }

    #[test]
    fn a_rematch_needs_both_and_the_other_begins() {
        let (mut duel, ada, bo) = duel();
        play(&mut duel, &bo, &ada, FIRST_WINS);
        let cy = duel.press(&person("Cy"), Press::Again, NOW);
        assert_eq!(cy, Err(Refused::Because(words::NOT_PLAYING)));
        assert!(!duel.agreed_by(ada.id));
        assert_eq!(duel.press(&bo, Press::Again, NOW), Ok(true));
        assert_eq!(
            duel.press(&bo, Press::Again, NOW),
            Ok(false),
            "once is enough"
        );
        assert!(duel.agreed_by(ada.id) && !duel.agreed_by(bo.id));
        assert!(duel.outcome().is_some(), "the last one still counts");
        assert_eq!(duel.press(&ada, Press::Again, NOW), Ok(true));
        assert_eq!((duel.round, duel.outcome()), (2, None));
        assert!(
            duel.message(NOW)
                .body
                .starts_with("Ada 🔵 against Bo 🔶. Ada's turn.")
        );
    }

    #[test]
    fn who_runs_out_of_time_loses_unless_they_hardly_played() {
        let (mut early, ada, bo) = duel();
        play(&mut early, &bo, &ada, &[0, 1, 0]);
        let mut late = early.clone();
        early.clock.seen(NOW);
        early.tick(NOW + TURN);
        assert_eq!(early.ended(), Some(End::CalledOff));
        assert_eq!(early.outcome(), None);

        play(&mut late, &ada, &bo, &[1]);
        late.clock.seen(NOW);
        late.tick(NOW + TURN - SECOND);
        assert!(late.is_on());
        late.tick(NOW + TURN);
        let said = late.message(NOW).body;
        assert!(said.contains("Ada wins: Bo ran out of time."), "{said}");
        // And then nothing is left to press.
        late.clock.seen(NOW + TURN);
        late.tick(NOW + TURN + REMATCH);
        assert!(late.is_closed() && buttons(&late.message(NOW)).is_empty());
        assert!(late.message(NOW).body.contains("Ada wins"));
    }

    #[test]
    fn nobody_took_it_or_it_was_called_off() {
        let (ada, bo) = (person("Ada"), person("Bo"));
        let mut duel = Duel::new(ada.clone(), NOW);
        let theirs = duel.press(&bo, Press::Cancel, NOW);
        assert_eq!(theirs, Err(Refused::Because(words::NOT_YOUR_DUEL)));
        let mut waited = duel.clone();
        assert_eq!(duel.press(&ada, Press::Cancel, NOW), Ok(true));
        waited.clock.seen(NOW);
        waited.tick(NOW + OPEN);
        for duel in [duel, waited] {
            assert!(duel.is_closed() && duel.outcome().is_none());
            assert_eq!(duel.message(NOW).body, "Ada's duel is off: nobody played.");
            assert!(duel.message(NOW).components.is_empty());
        }
    }

    #[test]
    fn after_a_night_away_nobody_loses() {
        let (mut duel, ada, bo) = duel();
        play(&mut duel, &bo, &ada, &[0, 1, 0, 1]);
        let mut soon = duel.clone();
        soon.wake(NOW + 5 * TURN / 2);
        assert!(soon.is_on());
        duel.wake(NOW + 100 * TURN);
        assert!(duel.is_closed() && duel.outcome().is_none());
    }
}
