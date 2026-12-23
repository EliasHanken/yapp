//! What the duel and the quiz have in common. A game knows no server and no clock: it's
//! told the time, and answers.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_bot::Message;
use yapp_bot::types::{BotMemberDto, UserId};

use super::duel::Duel;
use super::quiz::Quiz;
use super::words;
use crate::kit::plain::plain;

/// The longest a name gets in a message, in characters.
const NAME_CHARS: usize = 32;
/// A game left alone this long (the bot was away) doesn't go on.
const FORGOTTEN: Duration = Duration::from_secs(10 * 60);

/// Someone who plays.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub id: UserId,
    /// What to call them: plain, and never a mention or a link.
    pub name: String,
}

impl From<&BotMemberDto> for Person {
    fn from(user: &BotMemberDto) -> Person {
        let name = plain(&user.display_name);
        let lower = name.to_lowercase();
        let links = lower.contains("://") || lower.contains("mailto:");
        let name = match links || name.is_empty() {
            true => plain(&user.username),
            false => name,
        };
        Person {
            id: user.id,
            name: name.chars().take(NAME_CHARS).collect(),
        }
    }
}

/// How long a stage of a game lasts. It counts from when people can see the stage: a slow
/// server or a restart takes nothing off anyone's time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clock {
    #[serde(with = "time::serde::rfc3339")]
    began: OffsetDateTime,
    seconds: u64,
    /// When the message first showed it. Not kept: a bot that starts can't know.
    #[serde(skip)]
    seen: Option<OffsetDateTime>,
}

impl Clock {
    pub fn new(lasts: Duration, now: OffsetDateTime) -> Clock {
        Clock {
            began: now,
            seconds: lasts.as_secs(),
            seen: None,
        }
    }

    /// People see it since `now`, if they didn't yet.
    pub fn seen(&mut self, now: OffsetDateTime) {
        self.seen.get_or_insert(now);
    }

    /// When it runs out; if nobody sees it yet, when it would if they saw it now.
    pub fn ends(&self, now: OffsetDateTime) -> OffsetDateTime {
        self.seen.unwrap_or(now) + Duration::from_secs(self.seconds)
    }

    /// How much is left.
    pub fn left(&self, now: OffsetDateTime) -> Duration {
        Duration::try_from(self.ends(now) - now).unwrap_or_default()
    }

    /// Whether it ran out.
    pub fn is_out(&self, now: OffsetDateTime) -> bool {
        self.left(now).is_zero()
    }

    /// Whether it began so long ago that nobody waits for it any more.
    pub fn is_forgotten(&self, now: OffsetDateTime) -> bool {
        now - self.began > Duration::from_secs(self.seconds) + FORGOTTEN
    }
}

/// What someone pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// Take on the duel, or join the quiz.
    Join,
    /// Don't wait for more people.
    Start,
    /// Call it off before it starts.
    Cancel,
    /// Drop a disc in `column`, as move `turn`.
    Drop { turn: usize, column: usize },
    /// Pick the answer at `place` to question `question` of quiz `round` on this message.
    Answer {
        round: u32,
        question: usize,
        place: usize,
    },
    /// Play once more.
    Again,
}

/// Why a press didn't count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// It was on its way when the board changed. Nothing to say: the message shows it.
    Stale,
    /// They're told this, privately.
    Because(&'static str),
}

/// What came of a press: whether it changed anything.
pub type Pressed = Result<bool, Refused>;

/// What one game on a message was worth, for the scoreboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// Which game on this message, so each counts once.
    pub round: u32,
    /// Who got how many points; a first place is a win.
    pub points: Vec<Points>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Points {
    pub who: UserId,
    pub points: u32,
    pub won: bool,
}

/// A game on a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "game", rename_all = "snake_case")]
pub enum Game {
    Duel(Duel),
    Quiz(Quiz),
}

/// The same call on whichever game it is.
macro_rules! either {
    ($game:expr, $g:ident => $call:expr) => {
        match $game {
            Game::Duel($g) => $call,
            Game::Quiz($g) => $call,
        }
    };
}

impl Game {
    /// `who` pressed a button. Playing again is the desk's to allow.
    pub fn press(&mut self, who: &Person, press: Press, now: OffsetDateTime) -> Pressed {
        if self.is_closed() {
            return Err(Refused::Because(words::OVER));
        }
        either!(self, g => g.press(who, press, now))
    }

    /// Time passed: do what happens by itself, at most one stage further.
    pub fn tick(&mut self, now: OffsetDateTime) {
        either!(self, g => g.tick(now));
    }

    /// The message shows this stage since `now`.
    pub fn seen(&mut self, now: OffsetDateTime) {
        either!(self, g => g.clock.seen(now));
    }

    /// The bot was away and is back.
    pub fn wake(&mut self, now: OffsetDateTime) {
        either!(self, g => g.wake(now));
    }

    /// When its message or its stage next changes by itself.
    pub fn next(&self, now: OffsetDateTime) -> OffsetDateTime {
        either!(self, g => g.next(now))
    }

    /// Its message at `now`: text, card and buttons.
    pub fn message(&self, now: OffsetDateTime) -> Message {
        either!(self, g => g.message(now))
    }

    /// What it was worth, once it's over.
    pub fn outcome(&self) -> Option<Outcome> {
        either!(self, g => g.outcome())
    }

    /// Whether people wait for its message to change: a move, the next question. What
    /// isn't pressing may be a few seconds late. Two of these differ if so.
    pub fn stage(&self) -> (u32, usize, u8) {
        either!(self, g => g.stage_number())
    }

    /// Whether it's still to be played, or being played.
    pub fn is_on(&self) -> bool {
        either!(self, g => g.is_on())
    }

    /// Whether nothing can happen any more.
    pub fn is_closed(&self) -> bool {
        either!(self, g => g.is_closed())
    }

    /// Who started it.
    pub fn host(&self) -> UserId {
        either!(self, g => g.host())
    }
}

#[cfg(test)]
pub mod tests {
    use time::macros::datetime;

    use super::*;

    pub const NOW: OffsetDateTime = datetime!(2026-12-22 18:00 UTC);
    pub const SECOND: Duration = Duration::from_secs(1);

    pub fn person(name: &str) -> Person {
        Person {
            id: UserId::new(),
            name: name.into(),
        }
    }

    /// The labels of a message's buttons.
    pub fn buttons(message: &Message) -> Vec<&str> {
        use yapp_bot::types::ComponentDto;
        let components = message.components.iter();
        components
            .filter_map(|c| match c {
                ComponentDto::Button(b) => Some(b.label.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_name_never_mentions_links_or_formats() {
        let named = |display: &str| {
            let user = BotMemberDto {
                id: UserId::new(),
                username: "ada_".into(),
                display_name: display.into(),
                avatar: None,
                bot: false,
            };
            Person::from(&user).name
        };
        assert_eq!(named("Ada  L"), "Ada L");
        assert_eq!(named("@everyone **hi**"), "＠everyone ＊＊hi＊＊");
        assert_eq!(named("[x](HTTPS://x.example)"), "ada＿");
        assert_eq!(named(""), "ada＿");
        assert_eq!(named(&"x".repeat(90)).len(), NAME_CHARS);
    }

    #[test]
    fn a_clock_counts_from_when_its_seen_and_starts_over_after_a_restart() {
        let mut clock = Clock::new(20 * SECOND, NOW);
        let later = NOW + 60 * SECOND;
        assert!(!clock.is_out(later), "nobody saw it yet");
        clock.seen(later);
        clock.seen(later + 5 * SECOND);
        assert_eq!(clock.left(later + 5 * SECOND), 15 * SECOND);
        assert!(clock.is_out(later + 20 * SECOND));
        let kept = serde_json::to_string(&clock).unwrap_or_default();
        let clock: Clock = serde_json::from_str(&kept).unwrap_or(clock);
        assert!(!clock.is_out(later + 60 * SECOND));
        assert!(!clock.is_forgotten(NOW + 600 * SECOND));
        assert!(clock.is_forgotten(NOW + 621 * SECOND));
    }
}
