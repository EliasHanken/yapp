//! What a game's page says and hears through `yapp`
//! (docs/plans/2026-12-25-networked-games.md). The page is a stranger's program, so its words
//! are read strictly, are only so long and so many a second, and are counted: in the window,
//! and with the same [`Door`] again in the app, which doesn't take the window's word for it.
//!
//! What a game says is its own and its players'. Nothing here prints it: a [`Message`] has no
//! `Display`, and its `Debug` tells the size alone.

use std::fmt;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

/// The longest message a page says with `say`, and with `now`, in bytes.
pub const LONGEST_SAY: usize = 16 * 1024;
pub const LONGEST_NOW: usize = 1024;
/// The longest thing a page says about how it goes, in bytes: room for 40 characters of any
/// kind, which is what the app counts.
pub const LONGEST_SCORE: usize = 256;
/// The longest message a page hears: a game's program may say more at once than a page.
pub const LONGEST_HEARD: usize = 64 * 1024;
/// What a page may say in a second, `say` and `now` together.
pub const MESSAGES_A_SECOND: u32 = 30;
pub const BYTES_A_SECOND: usize = 32 * 1024;
/// How many of YAPP's own words (it begins, it listens, afresh) pass in a second.
pub const OWN_WORDS_A_SECOND: u32 = 4;
/// How much may wait for a page that doesn't listen yet, or doesn't keep up.
pub const MAY_WAIT: usize = 1 << 20;

/// What stands round a message on its line: the word, who it's for or from.
const ROUND_IT: usize = 64;
/// The longest line a page's word makes, and the longest one that it hears.
pub const LONGEST_SAID: usize = LONGEST_SAY + ROUND_IT;
pub const LONGEST_HEARD_LINE: usize = LONGEST_HEARD + ROUND_IT;

/// What a game says: JSON, as the game wrote it, on one line. There is none that is more
/// than one line, wherever it was read from.
#[derive(Clone, Deserialize)]
#[serde(try_from = "Box<RawValue>")]
pub struct Message(Box<RawValue>);

impl Message {
    /// `None` for what isn't JSON on one line.
    pub fn new(json: &str) -> Option<Message> {
        let read = RawValue::from_string(json.to_owned()).ok()?;
        Message::try_from(read).ok()
    }

    /// The message itself: for the pipe and for the page. Never for a log.
    pub fn text(&self) -> &str {
        self.0.get()
    }

    fn fits(&self, longest: usize) -> bool {
        self.text().len() <= longest
    }
}

impl TryFrom<Box<RawValue>> for Message {
    type Error = &'static str;

    fn try_from(json: Box<RawValue>) -> Result<Message, Self::Error> {
        match json.get().chars().any(char::is_control) {
            true => Err("a message is one line"),
            false => Ok(Message(json)),
        }
    }
}

impl Serialize for Message {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(to)
    }
}

impl PartialEq for Message {
    fn eq(&self, other: &Message) -> bool {
        self.text() == other.text()
    }
}

impl fmt::Debug for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Message({} bytes)", self.text().len())
    }
}

/// What a page says about how it goes for whoever plays. Empty: nothing any more.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Score(String);

impl Score {
    /// The words themselves, as the game wrote them. Never for a log.
    pub fn text(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Score {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Score({} bytes)", self.0.len())
    }
}

/// Who a page says something to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum To {
    /// Everybody at the table.
    All,
    /// The game's own program, on its host's computer.
    Program,
    /// The player whose page leads, where no program does.
    Lead,
    /// One seat. Which seats there are is the table's to say.
    Seat(u8),
}

/// Who a page hears something from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Who {
    Seat(u8),
    Program,
}

/// What a page says through `yapp`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Said {
    /// Arrives, in order.
    Say { to: To, m: Message },
    /// Only the newest counts: where I stand now.
    Now { m: Message },
    /// How it goes, in a few words, for the player's line in the channel. Nobody at the table
    /// hears it: it goes to the app, and only the newest counts.
    Score { text: Score },
    /// YAPP's part of the page missed something ([`Heard::Missed`]) and asks to come in afresh.
    Afresh,
    /// The page listens from now on: somebody there wants to hear a table.
    Listens,
}

/// What YAPP's part of the page posts to the window. What's [`Said`] goes on to the app, and
/// that it listens.
#[derive(Debug, Clone, PartialEq)]
pub enum Posted {
    /// A new page begins: nobody listens there yet.
    Begins,
    /// The page listens from now on: what waited for it may come.
    Listens,
    Said(Said),
}

/// What a page hears through `yapp`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Heard {
    Say {
        from: Who,
        m: Message,
    },
    Now {
        from: Who,
        m: Message,
    },
    /// More waited for the page than may wait, or the line to the table was lost for a while:
    /// what was said is gone, and the page has to come in afresh.
    Missed,
    /// Who is at the table now. Not at one, nobody is, and there's no `me`.
    Here {
        me: Option<u8>,
        /// Whose page leads, where no program does.
        lead: Option<u8>,
        /// Whoever has been there the longest first.
        people: Vec<Somebody>,
        /// The game's own program is there. Without a `me`: the app gave the seat up only as
        /// nobody is at this computer, and takes one again once somebody is.
        program: bool,
    },
}

/// Somebody at the table, as a page knows them: there's nothing else it's told.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Somebody {
    pub seat: u8,
    pub name: String,
}

impl fmt::Debug for Somebody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Somebody({})", self.seat)
    }
}

/// Why something a page posted went no further. Never what it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    TooLong,
    TooMany,
    /// Not a word of ours, or not as we write it.
    Unknown,
}

/// How much went through a [`Door`], and how much didn't.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub passed: u64,
    pub too_long: u64,
    pub too_many: u64,
    pub unknown: u64,
}

impl Counts {
    pub fn refused(&self) -> u64 {
        self.too_long + self.too_many + self.unknown
    }

    pub fn count(&mut self, refused: Refused) {
        match refused {
            Refused::TooLong => self.too_long += 1,
            Refused::TooMany => self.too_many += 1,
            Refused::Unknown => self.unknown += 1,
        }
    }
}

impl Said {
    /// A page's word, read strictly.
    pub fn read(text: &str) -> Result<Said, Refused> {
        let said: Said = read(text, LONGEST_SAID)?;
        let fits = match &said {
            Said::Say { m, .. } => m.fits(LONGEST_SAY),
            Said::Now { m } => m.fits(LONGEST_NOW),
            Said::Score { text } => text.text().len() <= LONGEST_SCORE,
            Said::Afresh | Said::Listens => true,
        };
        fits.then_some(said).ok_or(Refused::TooLong)
    }

    /// The line that says it, without its end.
    pub fn to_line(&self) -> String {
        line(self)
    }
}

/// YAPP's own words as its part of the page writes them: it begins, it listens, and it
/// comes in afresh.
const BEGINS: &str = r#""begins""#;
const LISTENS: &str = r#""listens""#;
const AFRESH: &str = r#""afresh""#;

impl Posted {
    /// What YAPP's part of the page posted, read strictly.
    pub fn read(text: &str) -> Result<Posted, Refused> {
        match text {
            BEGINS => Ok(Posted::Begins),
            LISTENS => Ok(Posted::Listens),
            _ => Said::read(text).map(Posted::Said),
        }
    }
}

impl Heard {
    /// What the app says a page hears, read strictly.
    pub fn read(text: &str) -> Option<Heard> {
        let heard: Heard = read(text, LONGEST_HEARD_LINE).ok()?;
        heard.fits().then_some(heard)
    }

    /// Whether it's no longer than a page may hear at once. A longer one is never put on the
    /// pipe: the window takes a line that long for the end of everything.
    pub fn fits(&self) -> bool {
        match self {
            Heard::Say { m, .. } | Heard::Now { m, .. } => m.fits(LONGEST_HEARD),
            Heard::Missed => true,
            Heard::Here { .. } => self.to_line().len() <= LONGEST_HEARD_LINE,
        }
    }

    /// The line that says it, without its end.
    pub fn to_line(&self) -> String {
        line(self)
    }

    /// Who said it, if it's the kind where only the newest counts.
    pub fn now_from(&self) -> Option<Who> {
        match self {
            Heard::Now { from, .. } => Some(*from),
            Heard::Say { .. } | Heard::Missed | Heard::Here { .. } => None,
        }
    }
}

/// One of our words from a line of at most `longest` bytes, and only exactly as we write it. A
/// line's end, or any other sign that isn't text, is in none of them: the next line could pass
/// for a word of somebody else's.
fn read<'a, T: Deserialize<'a> + Serialize>(text: &'a str, longest: usize) -> Result<T, Refused> {
    if text.len() > longest {
        return Err(Refused::TooLong);
    }
    if text.chars().any(char::is_control) {
        return Err(Refused::Unknown);
    }
    let word: T = serde_json::from_str(text).map_err(|_| Refused::Unknown)?;
    (line(&word) == text)
        .then_some(word)
        .ok_or(Refused::Unknown)
}

fn line(said: &impl Serialize) -> String {
    // Only fails for what can't be written as JSON, and a word of ours always can.
    serde_json::to_string(said).unwrap_or_default()
}

/// So many messages and bytes a second, with room for what gathers in `room`.
#[derive(Debug)]
pub struct Allowance {
    room: f64,
    messages: f64,
    bytes: f64,
    /// How many of each gather in a second.
    a_second: (f64, f64),
    at: Option<Instant>,
}

impl Allowance {
    /// For what a page says.
    pub fn new(room: Duration) -> Allowance {
        let a_second = (f64::from(MESSAGES_A_SECOND), BYTES_A_SECOND as f64);
        Allowance::of(room, a_second)
    }

    /// For YAPP's own words: few, and short.
    fn for_our_words(room: Duration) -> Allowance {
        let words = f64::from(OWN_WORDS_A_SECOND);
        Allowance::of(room, (words, words * ROUND_IT as f64))
    }

    /// So many messages and bytes a second, for anything else.
    pub fn of(room: Duration, a_second: (f64, f64)) -> Allowance {
        let room = room.as_secs_f64();
        Allowance {
            room,
            messages: room * a_second.0,
            bytes: room * a_second.1,
            a_second,
            at: None,
        }
    }

    /// Whether one more of `bytes` may pass at `now`. One that may not takes nothing.
    pub fn take(&mut self, bytes: usize, now: Instant) -> bool {
        self.wait_for(bytes, now).is_none()
    }

    /// As [`Self::take`], for whoever can wait: how long until this one may pass. `None`: it
    /// just did.
    pub fn wait_for(&mut self, bytes: usize, now: Instant) -> Option<Duration> {
        let wait = self.until(bytes, now);
        if wait.is_none() {
            self.messages -= 1.0;
            self.bytes -= bytes as f64;
        }
        wait
    }

    /// As [`Self::wait_for`], and it takes nothing: `None` if one of `bytes` may pass at `now`.
    pub fn until(&mut self, bytes: usize, now: Instant) -> Option<Duration> {
        let since = self
            .at
            .map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
        let (since, bytes) = (since.as_secs_f64(), bytes as f64);
        // Never back: whoever asks about a moment before the last would get that time twice.
        self.at = Some(self.at.map_or(now, |at| at.max(now)));
        let gathered = |had: f64, a_second: f64| (had + since * a_second).min(self.room * a_second);
        self.messages = gathered(self.messages, self.a_second.0);
        self.bytes = gathered(self.bytes, self.a_second.1);
        if self.messages >= 1.0 && self.bytes >= bytes {
            return None;
        }
        // Never for one that is larger than all the room there is: it waits for good, a little
        // at a time.
        let until = |has: f64, needs: f64, a_second: f64| ((needs - has) / a_second).max(0.0);
        let messages = until(self.messages, 1.0, self.a_second.0);
        let bytes = until(self.bytes, bytes, self.a_second.1);
        Some(Duration::from_secs_f64(
            messages.max(bytes).clamp(0.001, 1.0),
        ))
    }
}

/// What a page's words go through, in the window and again in the app: only so long, only so
/// many, read strictly, and counted either way.
#[derive(Debug)]
pub struct Door {
    allowance: Allowance,
    /// YAPP's own words have a few a second of their own: a game that says all it may must
    /// still be heard when it begins to listen.
    for_our_words: Allowance,
    counts: Counts,
}

impl Door {
    /// The window's: what a page may say in a second.
    pub fn of_the_window() -> Door {
        Door::with_room(Duration::from_secs(1))
    }

    /// The app's: the same, with room for what gathers in the pipe while the app is busy.
    pub fn of_the_app() -> Door {
        Door::with_room(Duration::from_secs(2))
    }

    fn with_room(room: Duration) -> Door {
        Door {
            allowance: Allowance::new(room),
            for_our_words: Allowance::for_our_words(room),
            counts: Counts::default(),
        }
    }

    /// What a page posted, in the window.
    pub fn posted(&mut self, text: &str, now: Instant) -> Option<Posted> {
        self.take(text, now, Posted::read)
    }

    /// What the window says a page said, in the app.
    pub fn said(&mut self, text: &str, now: Instant) -> Option<Said> {
        self.take(text, now, Said::read)
    }

    /// Something that never was text, or was far too long to look at.
    pub fn refuse(&mut self, why: Refused) {
        self.counts.count(why);
    }

    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// Too long isn't looked at. The rest takes its turn before it's read, so reading costs
    /// no more than a page may say, whatever it sends.
    fn take<T>(
        &mut self,
        text: &str,
        now: Instant,
        read: impl FnOnce(&str) -> Result<T, Refused>,
    ) -> Option<T> {
        let allowance = match text {
            BEGINS | LISTENS | AFRESH => &mut self.for_our_words,
            _ => &mut self.allowance,
        };
        let taken = if text.len() > LONGEST_SAID {
            Err(Refused::TooLong)
        } else if !allowance.take(text.len(), now) {
            Err(Refused::TooMany)
        } else {
            read(text)
        };
        match taken {
            Ok(word) => {
                self.counts.passed += 1;
                Some(word)
            }
            Err(why) => {
                self.counts.count(why);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(json: &str) -> Message {
        Message::new(json).unwrap()
    }

    fn say(to: To, json: &str) -> Said {
        Said::Say {
            to,
            m: message(json),
        }
    }

    fn somebody(seat: u8, name: &str) -> Somebody {
        let name = name.to_owned();
        Somebody { seat, name }
    }

    /// A message of exactly `size` bytes.
    fn long(size: usize) -> String {
        format!("\"{}\"", "x".repeat(size - 2))
    }

    #[test]
    fn what_a_page_says_is_one_line_and_arrives_as_it_was() {
        let all = [
            say(To::All, r#"{"card":7}"#),
            say(To::Program, r#"[1,2.50,"é \" \\n leave"]"#),
            say(To::Lead, "null"),
            say(To::Seat(15), &long(LONGEST_SAY)),
            Said::Now {
                m: message(&long(LONGEST_NOW)),
            },
            Said::Afresh,
            Said::Listens,
        ];
        for said in all {
            let line = said.to_line();
            assert!(!line.contains('\n') && line.len() <= LONGEST_SAID);
            assert_eq!(Said::read(&line), Ok(said));
        }
        // As YAPP's part of the page writes them.
        let written = Said::read(r#"{"say":{"to":{"seat":3},"m":{"at":[4,12,9]}}}"#);
        assert_eq!(written, Ok(say(To::Seat(3), r#"{"at":[4,12,9]}"#)));
        assert_eq!(Said::read(r#""afresh""#), Ok(Said::Afresh));
    }

    #[test]
    fn how_it_goes_is_a_few_words_and_never_printed() {
        let score = |text: &str| Said::Score {
            text: Score(text.to_owned()),
        };
        for text in [
            "4 of 6 tries",
            "",
            "\u{1f3c6} \"3\" \\",
            &"x".repeat(LONGEST_SCORE),
        ] {
            assert_eq!(Said::read(&score(text).to_line()), Ok(score(text)));
        }
        // As YAPP's part of the page writes it.
        let written = Said::read(r#"{"score":{"text":"4 of 6 tries"}}"#);
        assert_eq!(written, Ok(score("4 of 6 tries")));
        let longer = score(&"x".repeat(LONGEST_SCORE + 1)).to_line();
        assert_eq!(Said::read(&longer), Err(Refused::TooLong));
        for odd in [
            r#"{"score":"4 of 6"}"#,
            r#"{"score":{"text":4}}"#,
            r#"{"score":{"text":null}}"#,
            r#"{"score":{"text":"4","of":"6"}}"#,
            r#"{"score":{"text":"4","to":"all"}}"#,
        ] {
            assert_eq!(Said::read(odd), Err(Refused::Unknown), "{odd}");
        }
        assert!(!format!("{:?}", score("hunter2")).contains("hunter2"));
    }

    #[test]
    fn a_message_stays_as_the_game_wrote_it() {
        // Not read into numbers and written again: 0.1 + 0.2 stays what the game made of it.
        let text = r#"{"x":0.30000000000000004,"big":12345678901234567890123,"a":1,"a":2}"#;
        let said = say(To::All, text);
        let Ok(Said::Say { m, .. }) = Said::read(&said.to_line()) else {
            panic!("not read");
        };
        assert_eq!(m.text(), text);
    }

    #[test]
    fn other_words_are_refused() {
        let good = say(To::All, "1").to_line();
        assert!(Said::read(&good).is_ok(), "{good}");
        for odd in [
            "",
            "leave",
            "ended closed",
            "opened",
            "{}",
            "null",
            r#""begins""#,
            r#"{"say":{"to":"all"}}"#,
            r#"{"say":{"m":1}}"#,
            r#"{"say":{"to":"all","m":1,"more":2}}"#,
            r#"{"say":{"to":"all","m":1},"now":{"m":1}}"#,
            r#"{"say":{"to":"everyone","m":1}}"#,
            r#"{"say":{"to":{"seat":256},"m":1}}"#,
            r#"{"say":{"to":{"seat":-1},"m":1}}"#,
            r#"{"say":{"to":"all","m":1}} {"say":{"to":"all","m":1}}"#,
            r#"{"say":{"to":"all","m":{"half":}}}"#,
            r#"{"shout":{"to":"all","m":1}}"#,
            // Not as YAPP's part of the page writes it.
            r#"{"say":{"m":1,"to":"all"}}"#,
            r#"{"say": {"to":"all","m":1}}"#,
            r#" {"say":{"to":"all","m":1}}"#,
            r#"{"say":{"to":"all","m":1}} "#,
            r#"{"say":{"to":"all","m": 1}}"#,
            r#"{"afresh":null}"#,
            r#"{"now":{"to":"all","m":1}}"#,
            // A line's end inside it, where the next line could pass for a word of the window's.
            "{\"say\":{\"to\":\"all\",\"m\":1}}\nended closed",
            "{\"say\":{\"to\":\"all\",\n\"m\":1}}",
            "{\"say\":{\"to\":\"all\",\"m\":[1,\r2]}}",
            "{\"say\":{\"to\":\"all\",\"m\":\"\u{0}\"}}",
            "{\"say\":{\"to\":\"all\",\"m\":\"\u{7f}\"}}",
            "{\"say\":{\"to\":\"all\",\"m\":\"\u{85}\"}}",
        ] {
            assert_eq!(Said::read(odd), Err(Refused::Unknown), "{odd:?}");
        }
    }

    #[test]
    fn a_message_is_only_so_long() {
        let longer = say(To::All, &long(LONGEST_SAY + 1)).to_line();
        assert_eq!(Said::read(&longer), Err(Refused::TooLong));
        let now = |size| {
            let m = message(&long(size));
            Said::read(&Said::Now { m }.to_line())
        };
        assert!(now(LONGEST_NOW).is_ok());
        assert_eq!(now(LONGEST_NOW + 1), Err(Refused::TooLong));
        // Far too long isn't even looked at.
        let huge = "x".repeat(LONGEST_SAID + 1);
        assert_eq!(Said::read(&huge), Err(Refused::TooLong));
    }

    #[test]
    fn what_a_page_posts_to_the_window_has_two_words_more() {
        assert_eq!(Posted::read(r#""begins""#), Ok(Posted::Begins));
        assert_eq!(Posted::read(r#""listens""#), Ok(Posted::Listens));
        let said = say(To::All, "1");
        assert_eq!(Posted::read(&said.to_line()), Ok(Posted::Said(said)));
        for odd in ["begins", r#""Begins""#, r#"{"listens":null}"#, r#""leave""#] {
            assert_eq!(Posted::read(odd), Err(Refused::Unknown), "{odd}");
        }
    }

    #[test]
    fn what_a_page_hears_is_one_line_and_read_strictly() {
        let m = message(&long(LONGEST_HEARD));
        let all = [
            Heard::Say {
                from: Who::Program,
                m: m.clone(),
            },
            Heard::Now {
                from: Who::Seat(2),
                m: message(r#"{"at":[1,2]}"#),
            },
            Heard::Missed,
            Heard::Here {
                me: Some(2),
                lead: Some(1),
                people: vec![somebody(1, "Åsa \" \\"), somebody(2, "Bo")],
                program: true,
            },
            Heard::Here {
                me: None,
                lead: None,
                people: Vec::new(),
                program: false,
            },
        ];
        for heard in all {
            let line = heard.to_line();
            assert!(!line.contains('\n') && line.len() <= LONGEST_HEARD_LINE);
            assert_eq!(Heard::read(&line), Some(heard));
        }
        let longer = Heard::Say {
            from: Who::Program,
            m: message(&long(LONGEST_HEARD + 1)),
        };
        for odd in [
            longer.to_line().as_str(),
            r#"{"say":{"m":1}}"#,
            r#"{"say":{"from":"all","m":1}}"#,
            r#"{"say":{"from":"program","m":1,"more":1}}"#,
            "{\"say\":{\"from\":\"program\",\n\"m\":1}}",
            r#""afresh""#,
            // What the server tells the app is more than a page may know.
            r#"{"here":{"me":1,"lead":1,"people":[{"seat":1,"user_id":"7","name":"Bo"}],"program":false}}"#,
            r#"{"here":{"lead":1,"people":[],"program":false}}"#,
        ] {
            assert_eq!(Heard::read(odd), None, "{}", odd.len());
        }
    }

    #[test]
    fn of_now_only_the_newest_counts_and_it_says_from_whom() {
        let from = Who::Seat(4);
        let m = message("1");
        let now = Heard::Now { from, m: m.clone() };
        assert_eq!(now.now_from(), Some(from));
        assert_eq!(Heard::Say { from, m }.now_from(), None);
        assert_eq!(Heard::Missed.now_from(), None);
    }

    #[test]
    fn a_message_is_never_printed() {
        let secret = r#"{"password":"hunter2"}"#;
        let said = say(To::Program, secret);
        let heard = Heard::Say {
            from: Who::Seat(1),
            m: message(secret),
        };
        let here = Heard::Here {
            me: Some(1),
            lead: Some(1),
            people: vec![somebody(1, "hunter2")],
            program: true,
        };
        let printed = format!(
            "{said:?} {heard:?} {here:?} {:?}",
            Posted::Said(said.clone())
        );
        assert!(!printed.contains("hunter2"), "{printed}");
        assert!(printed.contains("Message(22 bytes)"), "{printed}");
    }

    #[test]
    fn only_so_many_messages_a_second() {
        let start = Instant::now();
        let mut allowance = Allowance::new(Duration::from_secs(1));
        let passed =
            |allowance: &mut Allowance, at| (0..100).filter(|_| allowance.take(10, at)).count();
        assert_eq!(passed(&mut allowance, start), MESSAGES_A_SECOND as usize);
        // A tenth of a second later, a tenth of them again.
        let later = start + Duration::from_millis(100);
        assert_eq!(passed(&mut allowance, later), 3);
        // However long it was silent, no more than a second's worth has gathered.
        let much_later = later + Duration::from_secs(60);
        assert_eq!(passed(&mut allowance, much_later), 30);
    }

    #[test]
    fn only_so_many_bytes_a_second() {
        let start = Instant::now();
        let mut allowance = Allowance::new(Duration::from_secs(1));
        assert!(allowance.take(LONGEST_SAY - 10, start));
        assert!(allowance.take(LONGEST_SAY - 10, start));
        // The third doesn't fit, and takes nothing: a small one still does.
        assert!(!allowance.take(LONGEST_SAY, start));
        assert!(allowance.take(10, start));
        assert!(!allowance.take(LONGEST_SAY, start + Duration::from_millis(100)));
        assert!(allowance.take(LONGEST_SAY, start + Duration::from_millis(600)));
    }

    #[test]
    fn whoever_can_wait_is_told_how_long() {
        let start = Instant::now();
        let mut allowance = Allowance::of(Duration::from_secs(1), (10.0, 1000.0));
        for _ in 0..10 {
            assert_eq!(allowance.wait_for(10, start), None);
        }
        // The next message in a tenth of a second, and not a moment earlier.
        let wait = allowance.wait_for(10, start).unwrap();
        assert!((99..=101).contains(&wait.as_millis()), "{wait:?}");
        let early = start + wait - Duration::from_millis(5);
        assert!(allowance.wait_for(10, early).is_some());
        assert_eq!(allowance.wait_for(10, start + wait * 2), None);
        // Bytes the same: 800 more than there are.
        let later = start + Duration::from_secs(10);
        assert_eq!(allowance.wait_for(1000, later), None);
        let wait = allowance.wait_for(800, later).unwrap();
        assert!((799..=801).contains(&wait.as_millis()), "{wait:?}");
        assert_eq!(allowance.wait_for(800, later + wait * 2), None);
    }

    #[test]
    fn the_door_counts_what_passes_and_what_doesnt() {
        let now = Instant::now();
        let mut door = Door::of_the_window();
        let line = say(To::All, "1").to_line();
        assert_eq!(door.said(&line, now), Some(say(To::All, "1")));
        assert_eq!(door.posted(r#""listens""#, now), Some(Posted::Listens));
        assert_eq!(door.said("ended closed", now), None);
        assert_eq!(door.said(&"x".repeat(LONGEST_SAID + 1), now), None);
        door.refuse(Refused::TooLong);
        // What isn't a word still used up the page's turn: 28 are left of this second's 30.
        let passed = (0..100).filter(|_| door.said(&line, now).is_some());
        assert_eq!(passed.count(), 28);
        let counts = Counts {
            passed: 30,
            too_long: 2,
            too_many: 72,
            unknown: 1,
        };
        assert_eq!(door.counts(), counts);
        assert_eq!(counts.refused(), 75);
    }

    #[test]
    fn yapps_own_words_get_through_when_the_page_has_said_all_it_may() {
        // A game that says where it stands as often as it can, and then listens.
        let now = Instant::now();
        let mut door = Door::of_the_window();
        let stands = Said::Now {
            m: message("[4,12,9]"),
        }
        .to_line();
        while door.said(&stands, now).is_some() {}
        assert_eq!(door.posted(r#""listens""#, now), Some(Posted::Listens));
        assert_eq!(door.posted(r#""begins""#, now), Some(Posted::Begins));
        assert_eq!(door.said(r#""afresh""#, now), Some(Said::Afresh));
        // They have a few a second of their own, and no more: a page can post them too.
        let more = (0..100).filter(|_| door.posted(r#""listens""#, now).is_some());
        assert_eq!(more.count(), OWN_WORDS_A_SECOND as usize - 3);
        let later = now + Duration::from_secs(1);
        assert_eq!(door.posted(r#""listens""#, later), Some(Posted::Listens));
        // And they take nothing from what the page may say.
        let mut door = Door::of_the_window();
        let ours = (0..100).filter(|_| door.posted(r#""begins""#, now).is_some());
        assert_eq!(ours.count(), OWN_WORDS_A_SECOND as usize);
        let said = (0..100).filter(|_| door.said(&stands, now).is_some());
        assert_eq!(said.count(), MESSAGES_A_SECOND as usize);
    }

    #[test]
    fn no_message_is_ever_more_than_one_line() {
        // Whoever reads one, from wherever: not only a page's line is looked at.
        for odd in ["[1,\n2]", "\"a\u{85}b\"", "{\"a\":\t1}", "[1,\r2]"] {
            assert!(Message::new(odd).is_none(), "{odd:?}");
            assert!(serde_json::from_str::<Message>(odd).is_err(), "{odd:?}");
            let heard = format!(r#"{{"say":{{"from":"program","m":{odd}}}}}"#);
            assert!(serde_json::from_str::<Heard>(&heard).is_err(), "{odd:?}");
        }
        let whole: Message = serde_json::from_str(r#"{"a":[1,2]}"#).unwrap();
        assert_eq!(whole.text(), r#"{"a":[1,2]}"#);
        assert_eq!(serde_json::to_string(&whole).unwrap(), r#"{"a":[1,2]}"#);
    }

    #[test]
    fn the_apps_door_has_room_for_what_gathered_in_the_pipe() {
        let now = Instant::now();
        let line = say(To::All, "1").to_line();
        let mut door = Door::of_the_app();
        let passed = (0..100).filter(|_| door.said(&line, now).is_some());
        assert_eq!(passed.count(), 2 * MESSAGES_A_SECOND as usize);
    }
}
