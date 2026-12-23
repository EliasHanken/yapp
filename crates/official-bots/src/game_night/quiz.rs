//! The quiz: five questions, four answers each, for everyone in the channel at once. Being
//! right is worth points, and being quick some more.
//!
//! - **Your first answer counts**, and nobody sees what others picked until the time is
//!   up or everyone who plays has answered.
//! - **The right answer stays here** until then: a button only says which place it has, and
//!   the places are shuffled.
//! - **It never waits for someone who left**: who missed two questions in a row isn't waited
//!   for, and when that's everyone, the quiz ends.
//! - After a restart it asks the same question once more, with the points from before.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_bot::types::UserId;
use yapp_bot::{Card, Message};

use super::game::{Clock, Outcome, Person, Points, Press, Pressed, Refused};
use super::questions::{ANSWERS, QUESTIONS, Question};
use super::words;

/// Questions in one quiz.
pub const LENGTH: usize = 5;
/// How long people have to join before it starts.
const LOBBY: Duration = Duration::from_secs(20);
/// How long a question can be answered.
const QUESTION: Duration = Duration::from_secs(20);
/// When the message says that time is running out.
const HURRY: Duration = Duration::from_secs(10);
/// How long an answer stands before the next question.
const REVEAL: Duration = Duration::from_secs(8);
/// How long another quiz can be started from the message.
const AGAIN: Duration = Duration::from_secs(10 * 60);
/// The most people in one.
pub const MOST: usize = 30;
/// Who missed this many questions in a row isn't waited for.
const GONE_AFTER: u8 = 2;
/// How many people the final standings show.
const SHOWN: usize = 10;

/// For a right answer, and the most on top of it for a quick one.
const RIGHT: u32 = 100;
const QUICK: u32 = 50;
/// For the scoreboard: first, second and third place.
const PLACES: [u32; 3] = [3, 2, 1];

/// Which question, and which of its answers is at each place. Answer 0 is the right one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Asked {
    question: u16,
    places: [u8; ANSWERS],
}

impl Asked {
    fn new(question: u16) -> Asked {
        let mut places = [0, 1, 2, 3];
        fastrand::shuffle(&mut places);
        Asked { question, places }
    }

    fn question(&self) -> Option<&'static Question> {
        QUESTIONS.get(usize::from(self.question))
    }

    fn is_right(&self, place: usize) -> bool {
        self.places.get(place) == Some(&0)
    }

    /// The answers as they're shown.
    fn answers(&self, question: &Question) -> [&'static str; ANSWERS] {
        self.places
            .map(|n| question.answers[usize::from(n) % ANSWERS])
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Player {
    #[serde(flatten)]
    who: Person,
    points: u32,
    /// Questions in a row they didn't answer.
    missed: u8,
    /// Whether they answered any.
    played: bool,
    /// What they answered to this question. Not kept: after a restart it's asked again.
    #[serde(skip)]
    pick: Option<Pick>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pick {
    place: usize,
    /// What it's worth.
    points: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    /// People join.
    Lobby,
    /// Question `at` is open.
    Question,
    /// Its answer shows.
    Reveal,
    /// It's over: the standings show.
    Done,
    /// Nothing more happens.
    Closed,
    /// It was called off before it started.
    CalledOff,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quiz {
    host: Person,
    /// In the order they came.
    players: Vec<Player>,
    deck: Vec<Asked>,
    /// Which question it's at.
    at: usize,
    stage: Stage,
    /// Which quiz on this message.
    round: u32,
    /// What the last question's answers were, by place: who picked it. Shown with the
    /// answer.
    picked: Vec<Vec<UserId>>,
    pub(super) clock: Clock,
}

impl Quiz {
    /// `host` starts one with `questions`, by their number.
    pub fn new(host: Person, questions: &[u16], now: OffsetDateTime) -> Quiz {
        Quiz {
            players: vec![player(&host)],
            host,
            deck: questions.iter().copied().map(Asked::new).collect(),
            at: 0,
            stage: Stage::Lobby,
            round: 1,
            picked: Vec::new(),
            clock: Clock::new(LOBBY, now),
        }
    }

    /// Another one on the same message, started by `host`.
    pub fn another(&self, host: Person, questions: &[u16], now: OffsetDateTime) -> Quiz {
        Quiz {
            round: self.round + 1,
            ..Quiz::new(host, questions, now)
        }
    }

    pub fn press(&mut self, who: &Person, press: Press, now: OffsetDateTime) -> Pressed {
        match press {
            Press::Join if !self.is_on() => Err(Refused::Stale),
            Press::Join => self.join(who).map(|_| true),
            Press::Start | Press::Cancel if self.stage != Stage::Lobby => Err(Refused::Stale),
            Press::Start | Press::Cancel if who.id != self.host.id => {
                Err(Refused::Because(words::NOT_YOUR_QUIZ))
            }
            Press::Start => {
                self.ask(0, now);
                Ok(true)
            }
            Press::Cancel => {
                self.stage = Stage::CalledOff;
                Ok(true)
            }
            Press::Answer {
                round,
                question,
                place,
            } => {
                let open = self.stage == Stage::Question && !self.clock.is_out(now);
                match (round, question) == (self.round, self.at) && open {
                    true => self.answer(who, place, now),
                    false => Err(Refused::Because(words::TOO_LATE)),
                }
            }
            // The desk starts another one, with new questions.
            Press::Again | Press::Drop { .. } => Err(Refused::Stale),
        }
    }

    /// `who`'s place among the players, one more if they're new.
    fn join(&mut self, who: &Person) -> Result<usize, Refused> {
        let known = self.players.iter().position(|p| p.who.id == who.id);
        match known {
            Some(at) => Ok(at),
            None if self.players.len() >= MOST => Err(Refused::Because(words::QUIZ_FULL)),
            None => {
                self.players.push(player(who));
                Ok(self.players.len() - 1)
            }
        }
    }

    fn answer(&mut self, who: &Person, place: usize, now: OffsetDateTime) -> Pressed {
        if place >= ANSWERS {
            return Err(Refused::Stale);
        }
        let at = self.join(who)?;
        let left = self.clock.left(now).as_millis() as u32;
        let quick = QUICK * left / QUESTION.as_millis() as u32;
        let right = self.deck.get(self.at).is_some_and(|q| q.is_right(place));
        let player = &mut self.players[at];
        if player.pick.is_some() {
            return Ok(false);
        }
        player.pick = Some(Pick {
            place,
            points: if right { RIGHT + quick } else { 0 },
        });
        Ok(true)
    }

    /// Ask question `at`, or end if there's none.
    fn ask(&mut self, at: usize, now: OffsetDateTime) {
        self.picked.clear();
        if at >= self.deck.len() {
            self.finish(now);
            return;
        }
        self.at = at;
        self.stage = Stage::Question;
        self.clock = Clock::new(QUESTION, now);
    }

    /// Show the answer, and count it.
    fn reveal(&mut self, now: OffsetDateTime) {
        self.picked = vec![Vec::new(); ANSWERS];
        for player in &mut self.players {
            match player.pick.take() {
                Some(pick) => {
                    player.points += pick.points;
                    player.missed = 0;
                    player.played = true;
                    self.picked[pick.place].push(player.who.id);
                }
                None => player.missed = player.missed.saturating_add(1),
            }
        }
        self.stage = Stage::Reveal;
        self.clock = Clock::new(REVEAL, now);
    }

    fn finish(&mut self, now: OffsetDateTime) {
        self.stage = Stage::Done;
        self.clock = Clock::new(AGAIN, now);
    }

    /// Those worth waiting for.
    fn awake(&self) -> impl Iterator<Item = &Player> {
        self.players.iter().filter(|p| p.missed < GONE_AFTER)
    }

    fn everyone_answered(&self) -> bool {
        self.awake().next().is_some() && self.awake().all(|p| p.pick.is_some())
    }

    pub fn tick(&mut self, now: OffsetDateTime) {
        let out = self.clock.is_out(now);
        match self.stage {
            Stage::Lobby if out => self.ask(0, now),
            Stage::Question if out || self.everyone_answered() => self.reveal(now),
            Stage::Reveal if out && self.awake().next().is_none() => self.finish(now),
            Stage::Reveal if out => self.ask(self.at + 1, now),
            Stage::Done if out => self.stage = Stage::Closed,
            _ => {}
        }
    }

    pub fn wake(&mut self, now: OffsetDateTime) {
        // A deck from another version may name questions this one doesn't have.
        let unreadable = self.deck.iter().any(|q| q.question().is_none());
        if self.is_on() && (unreadable || self.clock.is_forgotten(now)) {
            self.finish(now);
        }
    }

    pub fn next(&self, now: OffsetDateTime) -> OffsetDateTime {
        let ends = self.clock.ends(now);
        match self.stage {
            Stage::Question if self.clock.left(now) > HURRY => ends - HURRY,
            _ => ends,
        }
    }

    pub fn is_on(&self) -> bool {
        matches!(self.stage, Stage::Lobby | Stage::Question | Stage::Reveal)
    }

    pub fn is_closed(&self) -> bool {
        matches!(self.stage, Stage::Closed | Stage::CalledOff)
    }

    /// Whether another one can be started from its message.
    pub fn is_done(&self) -> bool {
        self.stage == Stage::Done
    }

    pub fn host(&self) -> UserId {
        self.host.id
    }

    pub fn stage_number(&self) -> (u32, usize, u8) {
        (self.round, self.at, self.stage as u8)
    }

    /// Everyone who answered something, best first, each with their place from 1: as many
    /// points, the same place.
    fn standings(&self) -> Vec<(usize, &Player)> {
        let mut players: Vec<&Player> = self.players.iter().filter(|p| p.played).collect();
        players.sort_by_key(|p| std::cmp::Reverse(p.points));
        let place = |p: &Player| 1 + players.iter().filter(|o| o.points > p.points).count();
        players.iter().map(|p| (place(p), *p)).collect()
    }

    pub fn outcome(&self) -> Option<Outcome> {
        if !matches!(self.stage, Stage::Done | Stage::Closed) {
            return None;
        }
        let standings = self.standings();
        // Alone, it's practice.
        if standings.len() < 2 {
            return None;
        }
        let points = standings.iter().filter(|(_, p)| p.points > 0);
        let points = points.map(|(place, p)| Points {
            who: p.who.id,
            points: PLACES.get(place - 1).copied().unwrap_or(0),
            won: *place == 1,
        });
        Some(Outcome {
            round: self.round,
            points: points.collect(),
        })
    }

    pub fn message(&self, now: OffsetDateTime) -> Message {
        let asked = self.deck.get(self.at);
        let question = asked.and_then(|asked| Some((asked, asked.question()?)));
        match (self.stage, question) {
            (Stage::Lobby, _) => self.lobby(),
            (Stage::Question, Some((asked, question))) => self.question(asked, question, now),
            (Stage::Reveal, Some((asked, question))) => self.answer_shown(asked, question),
            (Stage::CalledOff, _) => {
                Message::text(format!("{}'s quiz is called off.", self.host.name))
            }
            (Stage::Closed, _) => self.done(),
            _ => self.done().primary(words::AGAIN, "Another quiz"),
        }
    }

    fn lobby(&self) -> Message {
        Message::text(format!(
            "{} starts a quiz: {LENGTH} questions, for everyone here. Who's playing?",
            self.host.name
        ))
        .card(
            Card::new()
                .text(format!(
                    "It starts within {} seconds. You can also join later: just answer. A right \
                     answer is {RIGHT} points, and up to {QUICK} more if you're quick. Your \
                     first answer counts.",
                    LOBBY.as_secs()
                ))
                .people("Playing", self.players.iter().map(|p| p.who.id)),
        )
        .primary(words::JOIN, "I'm in")
        .button(words::START, "Start now")
        .button(words::CANCEL, "Call it off")
    }

    fn question(&self, asked: &Asked, question: &Question, now: OffsetDateTime) -> Message {
        let time = match self.clock.left(now) > HURRY {
            true => format!("You have {} seconds.", QUESTION.as_secs()),
            false => format!("Quick: less than {} seconds left.", HURRY.as_secs()),
        };
        let answered = self.players.iter().filter(|p| p.pick.is_some());
        let card = Card::new()
            .text(time)
            .people("Answered", answered.map(|p| p.who.id));
        let text = format!("{}: {}", self.which(), question.ask);
        let (round, at) = (self.round, self.at);
        (asked.answers(question).into_iter().enumerate()).fold(
            Message::text(text).card(card),
            |message, (place, answer)| {
                message.button(format!("{}:{round}-{at}-{place}", words::ANSWER), answer)
            },
        )
    }

    fn answer_shown(&self, asked: &Asked, question: &Question) -> Message {
        let text = format!(
            "{}: {}\nIt's **{}**. {}",
            self.which(),
            question.ask,
            question.answers[0],
            question.why
        );
        let answers = asked.answers(question);
        let nobody = self.picked.iter().all(Vec::is_empty);
        let mut card = match nobody {
            true => Card::new().text("Nobody answered this one."),
            false => Card::new(),
        };
        // The right one first.
        let mut places: Vec<usize> = (0..self.picked.len()).collect();
        places.sort_by_key(|place| !asked.is_right(*place));
        for place in places {
            let mark = if asked.is_right(place) { '✓' } else { '✗' };
            let who = self.picked[place].iter().copied();
            card = card.people(format!("{mark} {}", answers[place]), who);
        }
        if let Some((_, first)) = self.standings().first()
            && first.points > 0
        {
            let ahead = self
                .standings()
                .into_iter()
                .filter(|(place, _)| *place == 1);
            card = card.divider().people(
                format!("Ahead with {}", first.points),
                ahead.map(|(_, p)| p.who.id),
            );
        }
        Message::text(text).card(card)
    }

    fn done(&self) -> Message {
        let standings = self.standings();
        let first: Vec<&str> = standings
            .iter()
            .filter(|(place, p)| *place == 1 && p.points > 0)
            .map(|(_, p)| p.who.name.as_str())
            .collect();
        let points = standings.first().map_or(0, |(_, p)| p.points);
        let text = match first[..] {
            [] if standings.is_empty() => "The quiz is over: nobody was playing.".to_owned(),
            [] => "The quiz is over, and nobody got one right.".to_owned(),
            [one] => format!("{one} wins the quiz with {points} points."),
            [one, two] => format!("{one} and {two} share first place with {points} points."),
            _ => format!(
                "{} people share first place with {points} points.",
                first.len()
            ),
        };
        let card = standings
            .iter()
            .take(SHOWN)
            .fold(Card::new(), |card, (place, p)| {
                card.people(format!("{place}. {} points", p.points), [p.who.id])
            });
        let more = standings.len().saturating_sub(SHOWN);
        Message::text(text).card(match more {
            0 => card,
            more => card.text(format!("And {more} more.")),
        })
    }

    /// "Question 2 of 5".
    fn which(&self) -> String {
        format!("Question {} of {}", self.at + 1, self.deck.len())
    }
}

fn player(who: &Person) -> Player {
    Player {
        who: who.clone(),
        points: 0,
        missed: 0,
        played: false,
        pick: None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::game::tests::{NOW, SECOND, buttons, person};
    use super::*;

    const DECK: &[u16] = &[0, 1, 2, 3, 4];

    /// A quiz of Ada's at its first question, which everyone sees since `NOW`.
    fn quiz() -> (Quiz, Person) {
        let ada = person("Ada");
        let mut quiz = Quiz::new(ada.clone(), DECK, NOW);
        assert_eq!(quiz.press(&ada, Press::Start, NOW), Ok(true));
        quiz.clock.seen(NOW);
        (quiz, ada)
    }

    fn right(quiz: &Quiz) -> usize {
        let asked = &quiz.deck[quiz.at];
        (0..ANSWERS).find(|p| asked.is_right(*p)).unwrap_or(ANSWERS)
    }

    fn answer(quiz: &mut Quiz, who: &Person, right_one: bool, now: OffsetDateTime) -> Pressed {
        let place = (right(quiz) + usize::from(!right_one)) % ANSWERS;
        let (round, question) = (quiz.round, quiz.at);
        let press = Press::Answer {
            round,
            question,
            place,
        };
        quiz.press(who, press, now)
    }

    fn points(quiz: &Quiz, who: &Person) -> u32 {
        let found = quiz.players.iter().find(|p| p.who.id == who.id);
        found.map_or(0, |p| p.points)
    }

    /// Let the stage run out, and the next one be seen.
    fn run_out(quiz: &mut Quiz, now: &mut OffsetDateTime) {
        quiz.clock.seen(*now);
        *now = quiz.clock.ends(*now);
        quiz.tick(*now);
        quiz.clock.seen(*now);
    }

    #[test]
    fn right_and_quick_is_worth_more_and_wrong_nothing() {
        let (mut quiz, ada) = quiz();
        let (bo, cy, di) = (person("Bo"), person("Cy"), person("Di"));
        assert_eq!(answer(&mut quiz, &ada, true, NOW), Ok(true));
        assert_eq!(answer(&mut quiz, &bo, true, NOW + 10 * SECOND), Ok(true));
        assert_eq!(answer(&mut quiz, &cy, false, NOW), Ok(true));
        assert_eq!(answer(&mut quiz, &di, true, NOW + 19 * SECOND), Ok(true));
        assert_eq!(points(&quiz, &ada), 0, "not before it's shown");
        quiz.tick(NOW + 19 * SECOND);
        let got = [&ada, &bo, &cy, &di].map(|who| points(&quiz, who));
        assert_eq!(got, [150, 125, 0, 102]);
    }

    #[test]
    fn the_first_answer_counts() {
        let (mut quiz, ada) = quiz();
        answer(&mut quiz, &person("Bo"), true, NOW).ok();
        assert_eq!(answer(&mut quiz, &ada, false, NOW), Ok(true));
        assert_eq!(answer(&mut quiz, &ada, true, NOW), Ok(false));
        quiz.tick(NOW);
        assert_eq!(points(&quiz, &ada), 0);
    }

    /// Nothing on the message, seen or not, says which answer is right or who picked what.
    #[test]
    fn the_answer_stays_secret_until_the_time_is_up() {
        let (mut quiz, ada) = quiz();
        let before = serde_json::to_string(&quiz.message(NOW).components);
        let places = quiz.deck[0].places;
        // The same places filled the other way round look the same but for the labels.
        let ids = |quiz: &Quiz| -> Vec<String> {
            let components = quiz.message(NOW).components.into_iter();
            components
                .filter_map(|c| match c {
                    yapp_bot::types::ComponentDto::Button(b) => Some(b.custom_id),
                    _ => None,
                })
                .collect()
        };
        let shown = ids(&quiz);
        quiz.deck[0].places.reverse();
        assert_eq!(ids(&quiz), shown);
        quiz.deck[0].places = places;

        answer(&mut quiz, &person("Bo"), true, NOW).ok();
        let after = quiz.message(NOW + SECOND);
        let mut other = quiz.clone();
        other.players[1].pick = Some(Pick {
            place: (right(&quiz) + 1) % ANSWERS,
            points: 0,
        });
        assert_eq!(
            other.message(NOW + SECOND),
            after,
            "right or wrong looks the same"
        );
        assert_ne!(serde_json::to_string(&after.components).ok(), before.ok());
        assert!(!after.body.contains(QUESTIONS[0].why));

        answer(&mut quiz, &ada, false, NOW).ok();
        quiz.tick(NOW);
        let shown = quiz.message(NOW);
        assert!(shown.body.contains(QUESTIONS[0].why), "{}", shown.body);
        assert!(buttons(&shown).is_empty());
    }

    #[test]
    fn it_goes_on_once_everyone_answered_or_the_time_is_up() {
        let (mut quiz, ada) = quiz();
        let bo = person("Bo");
        quiz.press(&bo, Press::Join, NOW).ok();
        answer(&mut quiz, &ada, true, NOW).ok();
        quiz.tick(NOW + SECOND);
        assert_eq!(quiz.stage, Stage::Question, "Bo hasn't answered");
        assert_eq!(quiz.next(NOW + SECOND), NOW + QUESTION - HURRY);
        let hurry = NOW + QUESTION - HURRY;
        assert_ne!(quiz.message(hurry), quiz.message(NOW));
        assert_eq!(quiz.next(hurry), NOW + QUESTION);
        quiz.tick(NOW + QUESTION);
        assert_eq!(quiz.stage, Stage::Reveal);
        // A press that was on its way is told so.
        let late = answer(&mut quiz, &bo, true, NOW + QUESTION);
        assert_eq!(late, Err(Refused::Because(words::TOO_LATE)));

        let mut now = NOW + QUESTION;
        run_out(&mut quiz, &mut now);
        assert_eq!((quiz.stage, quiz.at), (Stage::Question, 1));
        answer(&mut quiz, &ada, true, now).ok();
        answer(&mut quiz, &bo, true, now).ok();
        quiz.tick(now);
        assert_eq!(quiz.stage, Stage::Reveal);
    }

    #[test]
    fn who_left_isnt_waited_for_and_when_all_did_it_ends() {
        let (mut quiz, ada) = quiz();
        let bo = person("Bo");
        quiz.press(&bo, Press::Join, NOW).ok();
        let mut now = NOW;
        for _ in 0..2 {
            answer(&mut quiz, &ada, true, now).ok();
            run_out(&mut quiz, &mut now); // the question
            run_out(&mut quiz, &mut now); // its answer
        }
        answer(&mut quiz, &ada, true, now).ok();
        quiz.tick(now);
        assert_eq!(quiz.stage, Stage::Reveal, "Bo missed two");
        // Bo is back, and is waited for again.
        run_out(&mut quiz, &mut now);
        answer(&mut quiz, &bo, true, now).ok();
        quiz.tick(now);
        assert_eq!(quiz.stage, Stage::Question);

        let (mut quiz, _) = self::quiz();
        let mut now = NOW;
        for _ in 0..4 {
            assert!(quiz.is_on());
            run_out(&mut quiz, &mut now);
        }
        assert_eq!((quiz.stage, quiz.at), (Stage::Done, 1));
        assert_eq!(
            quiz.message(now).body,
            "The quiz is over: nobody was playing."
        );
        assert_eq!(quiz.outcome(), None);
    }

    /// Everyone answers all five: `who` right where the pattern says so, all as quickly.
    fn played(who: &[(&Person, [bool; LENGTH])]) -> (Quiz, OffsetDateTime) {
        let mut quiz = Quiz::new(who[0].0.clone(), DECK, NOW);
        let mut now = NOW;
        run_out(&mut quiz, &mut now);
        for n in 0..LENGTH {
            for (person, rights) in who {
                assert_eq!(answer(&mut quiz, person, rights[n], now), Ok(true));
            }
            quiz.tick(now);
            run_out(&mut quiz, &mut now);
        }
        assert_eq!(quiz.stage, Stage::Done);
        (quiz, now)
    }

    #[test]
    fn the_best_three_score_and_a_shared_place_is_shared() {
        let [ada, bo, cy, di, ed] = ["Ada", "Bo", "Cy", "Di", "Ed"].map(person);
        let all = [true; LENGTH];
        let four = [true, true, true, true, false];
        let one = [true, false, false, false, false];
        let none = [false; LENGTH];
        let (quiz, now) = played(&[
            (&di, one),
            (&ada, all),
            (&bo, all),
            (&cy, four),
            (&ed, none),
        ]);
        let outcome = quiz.outcome().map(|o| o.points).unwrap_or_default();
        let of = |who: &Person| {
            let found = outcome.iter().find(|p| p.who == who.id);
            found.map(|p| (p.points, p.won))
        };
        assert_eq!([&ada, &bo].map(of), [Some((3, true)); 2]);
        assert_eq!(of(&cy), Some((1, false)), "third: two are ahead");
        assert_eq!(of(&di), Some((0, false)));
        assert_eq!(of(&ed), None);
        let said = quiz.message(now);
        assert_eq!(said.body, "Ada and Bo share first place with 750 points.");
        assert_eq!(buttons(&said), ["Another quiz"]);

        let (alone, _) = played(&[(&ada, all)]);
        assert_eq!(alone.outcome(), None, "alone it's practice");
    }

    #[test]
    fn another_quiz_starts_afresh_on_the_same_message() {
        let (ada, bo) = (person("Ada"), person("Bo"));
        let (quiz, now) = played(&[(&ada, [true; LENGTH]), (&bo, [true; LENGTH])]);
        let mut next = quiz.another(bo.clone(), &[5, 6, 7, 8, 9], now);
        assert_eq!((next.round, next.players.len()), (2, 1));
        assert_eq!(next.outcome(), None);
        next.press(&bo, Press::Start, now).ok();
        // A press on the quiz before never answers this one.
        let old = Press::Answer {
            round: 1,
            question: 0,
            place: 0,
        };
        assert_eq!(
            next.press(&ada, old, now),
            Err(Refused::Because(words::TOO_LATE))
        );
    }

    #[test]
    fn only_the_host_starts_or_calls_off_and_joining_twice_is_once() {
        let (ada, bo) = (person("Ada"), person("Bo"));
        let mut quiz = Quiz::new(ada.clone(), DECK, NOW);
        for press in [Press::Start, Press::Cancel] {
            let theirs = quiz.press(&bo, press, NOW);
            assert_eq!(theirs, Err(Refused::Because(words::NOT_YOUR_QUIZ)));
        }
        quiz.press(&bo, Press::Join, NOW).ok();
        quiz.press(&bo, Press::Join, NOW).ok();
        assert_eq!(quiz.players.len(), 2);
        for n in 2..MOST {
            assert_eq!(
                quiz.press(&person(&format!("p{n}")), Press::Join, NOW),
                Ok(true)
            );
        }
        let full = quiz.press(&person("Zed"), Press::Join, NOW);
        assert_eq!(full, Err(Refused::Because(words::QUIZ_FULL)));
        assert_eq!(quiz.press(&ada, Press::Cancel, NOW), Ok(true));
        assert!(quiz.is_closed());
        assert_eq!(quiz.message(NOW).body, "Ada's quiz is called off.");
    }

    #[test]
    fn a_restart_asks_the_question_again_with_the_points_from_before() {
        let (mut quiz, ada) = quiz();
        let bo = person("Bo");
        answer(&mut quiz, &bo, true, NOW).ok();
        answer(&mut quiz, &ada, false, NOW).ok();
        quiz.tick(NOW);
        let mut now = NOW;
        run_out(&mut quiz, &mut now);
        answer(&mut quiz, &ada, true, now).ok();
        let kept = serde_json::to_string(&quiz).unwrap_or_default();
        let Ok(mut back) = serde_json::from_str::<Quiz>(&kept) else {
            panic!("{kept}")
        };
        let minute = now + 60 * SECOND;
        back.wake(minute);
        back.tick(minute);
        assert_eq!((back.stage, back.at), (Stage::Question, 1));
        assert_eq!(points(&back, &bo), 150);
        assert_eq!(
            answer(&mut back, &ada, true, minute),
            Ok(true),
            "asked again"
        );

        // Hours later, or with questions this version doesn't have, it ends as it stood.
        let mut late = back.clone();
        late.wake(now + 3600 * SECOND);
        back.deck[3].question = u16::MAX;
        back.wake(minute);
        for quiz in [late, back] {
            assert_eq!(
                quiz.message(minute).body,
                "Bo wins the quiz with 150 points."
            );
        }
    }
}
