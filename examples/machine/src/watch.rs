//! What went wrong on a machine and what came of it: enough to say it once when something
//! goes wrong and once when it's well again, and to tell the whole of it afterwards.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
use yapp_bot::types::{ChannelId, MessageId};

use crate::chat::listed;
use crate::log::Line;
use crate::state::{Condition, Doing, Id, Program, State, What};

/// What goes wrong again this soon is still the same trouble, and what was done this short
/// before it belongs to it.
const TOGETHER: Duration = Duration::minutes(10);
/// So long after it went wrong its log is read again, if that didn't say why.
const READ_AGAIN: Duration = Duration::minutes(1);
/// How much of one trouble is kept: how it began, and the newest.
const MOST_STEPS: usize = 12;
/// A log's line as it's shown: a row's width or two.
const LINE: usize = 160;

/// What a bot remembers of its machine. `Who` is whoever does something about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watch<Who> {
    /// The newest of each program.
    troubles: BTreeMap<Id, Trouble<Who>>,
    /// What was done last with a program that was well.
    done: BTreeMap<Id, Step<Who>>,
    /// Who plays: once it's down it can't say.
    #[serde(skip)]
    playing: BTreeMap<Id, Vec<String>>,
}

/// Something that went wrong with one program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trouble<Who> {
    /// How the program was when it began.
    pub state: Condition,
    /// Why, in a sentence.
    pub why: String,
    /// The line of its log that shows it.
    pub line: Option<String>,
    /// What most likely helps.
    pub helps: Option<What>,
    /// Who was playing.
    pub playing: Vec<String>,
    /// What was looked at right away, and how it was, in sentences.
    #[serde(default)]
    pub tried: Vec<String>,
    /// Who said that they're on it.
    pub on_it: Option<Who>,
    /// Where the chat was told of it.
    #[serde(default)]
    pub said: Vec<(ChannelId, MessageId)>,
    /// What happened, the oldest first.
    pub steps: Vec<Step<Who>>,
    pub over: bool,
}

/// What came of saying "I'm on it".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takes<Who> {
    Yours,
    /// Somebody was quicker.
    Theirs(Who),
    /// There's nothing to be on any more.
    Over,
}

impl<Who> Trouble<Who> {
    /// Whether `line` of its log is the one that shows why.
    pub fn shown_by(&self, line: &Line) -> bool {
        self.line.as_deref() == Some(&alone(&line.shown(LINE)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step<Who> {
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    pub what: Happened<Who>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Happened<Who> {
    /// It went wrong, and this is why.
    Wrong(String),
    /// Somebody said that they're on it.
    OnIt(Who),
    /// Somebody had something done, with the version or the memory it's about.
    Did(Who, What, Option<String>),
    /// It's well again.
    Well,
}

/// What's worth saying.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    Wrong(Id),
    Well(Id),
}

/// How to read a log: what a line with all of `words` in it means. Strangers write in logs
/// too, so ask for words that only the program itself puts together. The machine's own `why`
/// is read the same way.
#[derive(Debug, Clone, Copy)]
pub struct Sign {
    pub words: &'static [&'static str],
    /// In a sentence, for people who never saw a log. `None` where the machine says it better.
    pub means: Option<&'static str>,
    /// What helps, if anything on the machine's list does.
    pub helps: Option<What>,
}

impl Sign {
    /// Whether `text` has all of its words in it.
    pub fn is_in(&self, text: &str) -> bool {
        self.words.iter().all(|words| text.contains(words))
    }
}

impl<Who> Default for Watch<Who> {
    fn default() -> Watch<Who> {
        Watch {
            troubles: BTreeMap::new(),
            done: BTreeMap::new(),
            playing: BTreeMap::new(),
        }
    }
}

impl<Who> Watch<Who> {
    /// The newest trouble of `program`, over or not.
    pub fn trouble(&self, program: &Id) -> Option<&Trouble<Who>> {
        self.troubles.get(program)
    }

    /// The trouble in which something happened last.
    pub fn newest(&self) -> Option<&Trouble<Who>> {
        let last = |trouble: &&Trouble<Who>| trouble.steps.last().map(|step| step.at);
        self.troubles.values().max_by_key(last)
    }

    /// Take in how these programs are now. While something is being done with one, and while
    /// it starts, it's neither well nor wrong.
    pub fn look(&mut self, state: &State, programs: &[Id]) -> Vec<News> {
        let mut news = Vec::new();
        for program in programs.iter().filter_map(|id| state.program(id)) {
            use Condition::{Restarting, Running, Stopped, Trouble, Waiting};
            let id = &program.id;
            let open = self.troubles.get_mut(id).filter(|trouble| !trouble.over);
            match (program.state, open) {
                _ if program.doing.is_some() => {}
                (Stopped | Restarting | Trouble, None) => {
                    self.goes_wrong(program, state);
                    news.push(News::Wrong(id.clone()));
                }
                (Running | Waiting, Some(trouble)) => {
                    trouble.over = true;
                    trouble.happened(state.at, Happened::Well);
                    news.push(News::Well(id.clone()));
                }
                _ => {}
            }
            if program.state == Running {
                let names = program.players.iter().map(|player| player.name.clone());
                self.playing.insert(id.clone(), names.collect());
            }
        }
        news
    }

    fn goes_wrong(&mut self, program: &Program, state: &State) {
        let now = state.at;
        let id = &program.id;
        let why = program.why.clone();
        let why = why.unwrap_or_else(|| "I don't know why.".to_owned());
        let begins = Step {
            at: program.since.unwrap_or(now),
            what: Happened::Wrong(why.clone()),
        };
        let soon = |step: &Step<Who>| now - step.at < TOGETHER;
        let before = self.troubles.remove(id).map(|trouble| trouble.steps);
        let before = before.filter(|steps| steps.last().is_some_and(soon));
        let mut trouble = Trouble {
            state: program.state,
            why,
            line: None,
            helps: Some(What::Restart),
            playing: self.playing.remove(id).unwrap_or_default(),
            tried: tried(program, state),
            on_it: None,
            said: Vec::new(),
            steps: before.unwrap_or_default(),
            over: false,
        };
        if let Some(done) = self.done.remove(id).filter(soon) {
            trouble.happened(done.at, done.what);
        }
        trouble.happened(begins.at, begins.what);
        self.troubles.insert(id.clone(), trouble);
    }

    /// The programs in trouble whose log hasn't said why. It may be a moment behind, so read
    /// it again; one that hasn't said it by then won't.
    pub fn puzzles(&self, now: OffsetDateTime) -> Vec<Id> {
        let puzzle = |trouble: &Trouble<Who>| {
            let began = trouble.steps.iter().rev().find(|step| step.is_wrong());
            let lately = began.is_some_and(|began| now - began.at < READ_AGAIN);
            !trouble.over && trouble.line.is_none() && lately
        };
        let troubles = self.troubles.iter();
        troubles
            .filter(|(_, trouble)| puzzle(trouble))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Read the end of `program`'s log for why it went wrong, and tell whether a line says it.
    /// Of those that do, the newest; if none does, the machine's own words stay.
    pub fn explain(&mut self, program: &Id, log: &[Line], signs: &[Sign]) -> bool {
        let Some(trouble) = self.troubles.get_mut(program) else {
            return false;
        };
        let wrong = trouble.steps.iter_mut().rev().find(|step| step.is_wrong());
        let Some(began) = wrong else {
            return false;
        };
        let sign = |text: &str| signs.iter().find(|sign| sign.is_in(text));
        let new = |line: &&Line| line.at.is_none_or(|at| began.at - at < TOGETHER);
        let mut lines = log.iter().rev().filter(new);
        let in_log =
            lines.find_map(|line| Some((sign(&line.plain())?, Some(alone(&line.shown(LINE))))));
        if let Some((sign, line)) = in_log.or_else(|| Some((sign(&trouble.why)?, None))) {
            if let Some(means) = sign.means {
                began.what = Happened::Wrong(means.to_owned());
                trouble.why = means.to_owned();
            }
            trouble.helps = sign.helps;
            trouble.line = line;
        }
        trouble.line.is_some()
    }

    /// Somebody had this begun.
    pub fn did(&mut self, program: &Id, who: Who, doing: &Doing) {
        let what = Happened::Did(who, doing.what, doing.to.clone());
        match self.troubles.get_mut(program).filter(|t| !t.over) {
            Some(trouble) => trouble.happened(doing.since, what),
            None => {
                let at = doing.since;
                self.done.insert(program.clone(), Step { at, what });
            }
        }
    }
}

impl<Who: Copy + PartialEq> Watch<Who> {
    /// `who` says that they're on it. It's the first one's, until it's well again.
    pub fn takes(&mut self, program: &Id, who: Who, at: OffsetDateTime) -> Takes<Who> {
        let Some(trouble) = self.troubles.get_mut(program).filter(|t| !t.over) else {
            return Takes::Over;
        };
        match trouble.on_it {
            Some(first) if first != who => Takes::Theirs(first),
            Some(_) => Takes::Yours,
            None => {
                trouble.on_it = Some(who);
                trouble.happened(at, Happened::OnIt(who));
                Takes::Yours
            }
        }
    }
}

impl<Who> Watch<Who> {
    /// The chat was told of `program`'s trouble in these messages.
    pub fn told(&mut self, program: &Id, said: Vec<(ChannelId, MessageId)>) {
        if let Some(trouble) = self.troubles.get_mut(program) {
            trouble.said = said;
        }
    }
}

/// What an answer from the machine tells beside that `program` isn't well: that it answers at
/// all, and how the rest of it is.
fn tried(program: &Program, state: &State) -> Vec<String> {
    let mut tried = vec!["The machine answers".to_owned()];
    let others = || state.programs.iter().filter(|other| other.id != program.id);
    let ill = |other: &&Program| {
        use Condition::{Restarting, Stopped, Trouble};
        matches!(other.state, Restarting | Stopped | Trouble)
    };
    let ill: Vec<String> = others().filter(ill).map(|it| it.name.clone()).collect();
    if !ill.is_empty() {
        tried.push(format!("Not well either: {}", listed(&ill)));
    } else if others().next().is_some() {
        tried.push("Everything else on it is fine".to_owned());
    }
    tried
}

impl<Who> Step<Who> {
    fn is_wrong(&self) -> bool {
        matches!(self.what, Happened::Wrong(_))
    }
}

impl<Who> Trouble<Who> {
    fn happened(&mut self, at: OffsetDateTime, what: Happened<Who>) {
        self.steps.push(Step { at, what });
        if self.steps.len() > MOST_STEPS {
            self.steps.remove(1);
        }
    }

    /// Who did something about it last, or else was on it.
    pub fn helper(&self) -> Option<&Who> {
        let mut newest = self.steps.iter().rev();
        let did = newest.find_map(|step| match &step.what {
            Happened::Did(who, ..) => Some(who),
            _ => None,
        });
        did.or(self.on_it.as_ref())
    }

    /// Since when it's been like this.
    pub fn since(&self) -> Option<OffsetDateTime> {
        let began = self.steps.iter().rev().find(|step| step.is_wrong());
        began.map(|step| step.at)
    }

    /// How long it lasted, once it's over.
    pub fn lasted(&self) -> Option<Duration> {
        let began = self.steps.iter().find(|step| step.is_wrong())?.at;
        let last = self.steps.last().filter(|_| self.over)?;
        Some((last.at - began).max(Duration::ZERO))
    }
}

/// A line of a log out of its log: without the columns, and without a clock in front, which is
/// the machine's and not the reader's.
fn alone(line: &str) -> String {
    let clock = |text: &str| text.contains(':') && !text.contains(|c: char| c.is_alphabetic());
    let rest = line
        .strip_prefix('[')
        .and_then(|line| line.split_once("] "));
    let line = match rest {
        Some((time, rest)) if clock(time) => rest,
        _ => line,
    };
    let words: Vec<&str> = line.split_whitespace().collect();
    words.join(" ")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use serde_json::json;
    use time::macros::datetime;

    use super::*;

    const NOON: OffsetDateTime = datetime!(2026-12-25 12:00 UTC);
    const SIGNS: [Sign; 1] = [Sign {
        words: &["ERROR]", "Out of memory"],
        means: Some("It used up its memory."),
        helps: Some(What::Memory),
    }];

    fn game() -> Id {
        "game".parse().unwrap()
    }

    /// The machine so many seconds after noon, with its one game like this.
    fn at(seconds: i64, more: serde_json::Value) -> State {
        let mut program = json!({"id": "game", "name": "Game", "kind": "game", "cpu": 1,
            "memory_mb": 1, "memory_most_mb": 2, "players": [{"name": "Mira"}]});
        let all = program.as_object_mut().unwrap();
        all.extend(more.as_object().unwrap().clone());
        let now = NOON + Duration::seconds(seconds);
        let now = now.format(&time::format_description::well_known::Rfc3339);
        serde_json::from_value(json!({"name": "box", "at": now.unwrap(), "cpu": 1,
            "memory_mb": 1, "memory_most_mb": 2, "disk": {"used_mb": 1, "size_mb": 2},
            "programs": [program]}))
        .unwrap()
    }

    fn doing(what: What, to: Option<&str>, seconds: i64) -> Doing {
        Doing {
            what,
            to: to.map(str::to_owned),
            since: NOON + Duration::seconds(seconds),
        }
    }

    fn looks(watch: &mut Watch<char>, state: State) -> Vec<News> {
        watch.look(&state, &[game()])
    }

    fn told(watch: &Watch<char>) -> Vec<(i64, Happened<char>)> {
        let steps = watch.trouble(&game()).unwrap().steps.iter();
        steps
            .map(|step| ((step.at - NOON).whole_seconds(), step.what.clone()))
            .collect()
    }

    #[test]
    fn it_says_it_once_when_it_falls_and_once_when_its_back() {
        let mut watch = Watch::default();
        let down = || json!({"state": "stopped", "why": "It ended.", "players": []});
        assert_eq!(looks(&mut watch, at(0, json!({"state": "running"}))), []);
        assert_eq!(looks(&mut watch, at(3, down())), [News::Wrong(game())]);
        assert_eq!(looks(&mut watch, at(6, down())), []);
        assert_eq!(watch.trouble(&game()).unwrap().playing, ["Mira"]);

        watch.did(&game(), 'a', &doing(What::Restart, None, 60));
        // While it's worked on and while it starts it's neither.
        let busy = json!({"state": "stopped",
            "doing": {"what": "restart", "since": "2026-12-25T12:01:00Z"}});
        assert_eq!(looks(&mut watch, at(61, busy)), []);
        assert_eq!(looks(&mut watch, at(62, json!({"state": "starting"}))), []);
        let back = looks(&mut watch, at(70, json!({"state": "running"})));
        assert_eq!(back, [News::Well(game())]);
        assert_eq!(looks(&mut watch, at(73, json!({"state": "running"}))), []);
        let trouble = watch.trouble(&game()).unwrap();
        assert_eq!(trouble.helper(), Some(&'a'));
        assert_eq!(trouble.lasted(), Some(Duration::seconds(67)));
    }

    #[test]
    fn the_first_who_is_on_it_has_it_until_its_well() {
        let mut watch = Watch::default();
        let minute = |n| NOON + Duration::minutes(n);
        assert_eq!(watch.takes(&game(), 'm', minute(0)), Takes::Over);
        looks(&mut watch, at(0, json!({"state": "stopped"})));
        assert_eq!(watch.takes(&game(), 'm', minute(1)), Takes::Yours);
        assert_eq!(watch.takes(&game(), 'm', minute(2)), Takes::Yours);
        assert_eq!(watch.takes(&game(), 'a', minute(3)), Takes::Theirs('m'));
        let on_it = |told: &(i64, _)| told.1 == Happened::OnIt('m');
        assert_eq!(told(&watch).into_iter().filter(on_it).count(), 1);
        // Mended elsewhere: the one who was on it is thanked, unless somebody did something.
        assert_eq!(watch.trouble(&game()).unwrap().helper(), Some(&'m'));
        watch.did(&game(), 'a', &doing(What::Restart, None, 240));
        assert_eq!(watch.trouble(&game()).unwrap().helper(), Some(&'a'));
        looks(&mut watch, at(300, json!({"state": "running"})));
        assert_eq!(watch.takes(&game(), 'a', minute(6)), Takes::Over);
        // The next one is anybody's again.
        looks(&mut watch, at(360, json!({"state": "stopped"})));
        assert_eq!(watch.trouble(&game()).unwrap().on_it, None);
    }

    #[test]
    fn it_tells_what_else_it_looked_at() {
        let tried = |others: serde_json::Value| {
            let mut state = at(0, json!({"state": "stopped"}));
            for (id, how) in others.as_object().unwrap() {
                let other = json!({"id": id, "name": id, "kind": "container", "cpu": 1,
                    "state": how, "memory_mb": 1, "memory_most_mb": 2});
                state.programs.push(serde_json::from_value(other).unwrap());
            }
            let mut watch = Watch::default();
            looks(&mut watch, state);
            watch.trouble(&game()).unwrap().tried.join(". ")
        };
        assert_eq!(tried(json!({})), "The machine answers");
        assert_eq!(
            tried(json!({"shop": "running", "backup": "waiting"})),
            "The machine answers. Everything else on it is fine"
        );
        assert_eq!(
            tried(json!({"letters": "restarting", "shop": "running"})),
            "The machine answers. Not well either: letters"
        );
    }

    #[test]
    fn what_was_kept_before_somebody_could_be_on_it_is_still_read() {
        let mut watch = Watch::default();
        looks(&mut watch, at(0, json!({"state": "stopped"})));
        let mut kept = serde_json::to_value(&watch).unwrap();
        let trouble = kept["troubles"]["game"].as_object_mut().unwrap();
        for new in ["tried", "on_it", "said"] {
            assert!(trouble.remove(new).is_some(), "{new}");
        }
        let read: Watch<char> = serde_json::from_value(kept).unwrap();
        assert!(!read.trouble(&game()).unwrap().over);
    }

    #[test]
    fn what_goes_wrong_again_right_away_is_one_story() {
        let mut watch = Watch::default();
        let since = |at: &str| json!({"state": "stopped", "why": "It ended.", "since": at});
        looks(&mut watch, at(0, since("2026-12-25T12:00:00Z")));
        watch.did(&game(), 'm', &doing(What::Restart, None, 60));
        looks(&mut watch, at(70, json!({"state": "running"})));
        let again = looks(&mut watch, at(100, since("2026-12-25T12:01:39Z")));
        assert_eq!(again, [News::Wrong(game())]);
        watch.did(&game(), 'a', &doing(What::Memory, Some("6"), 200));
        looks(&mut watch, at(210, json!({"state": "running"})));
        let wrong = || Happened::Wrong("It ended.".to_owned());
        assert_eq!(
            told(&watch),
            [
                (0, wrong()),
                (60, Happened::Did('m', What::Restart, None)),
                (70, Happened::Well),
                (99, wrong()),
                (200, Happened::Did('a', What::Memory, Some("6".into()))),
                (210, Happened::Well),
            ]
        );
        // An hour later it's a new one.
        looks(&mut watch, at(3810, since("2026-12-25T13:03:30Z")));
        assert_eq!(told(&watch), [(3810, wrong())]);
    }

    #[test]
    fn what_was_done_right_before_belongs_to_it() {
        let mut watch = Watch::default();
        watch.did(&game(), 'b', &doing(What::Deploy, Some("1.8.2"), 0));
        looks(
            &mut watch,
            at(40, json!({"state": "trouble", "why": "Orders fail."})),
        );
        let deploy = Happened::Did('b', What::Deploy, Some("1.8.2".into()));
        assert_eq!(told(&watch)[0], (0, deploy));
        assert_eq!(told(&watch).len(), 2);
    }

    #[test]
    fn the_log_says_why_and_a_stranger_in_it_doesnt() {
        let mut watch = Watch::<char>::default();
        let down = json!({"state": "stopped", "why": "It ended by itself."});
        looks(&mut watch, at(0, down));
        let line = |text: &str| Line::read(format!("2026-12-25T12:00:00Z {text}\n").as_bytes());
        let chat = line("[Server/INFO]: <Robin> Out of memory, haha");
        watch.explain(&game(), std::slice::from_ref(&chat), &SIGNS);
        let trouble = watch.trouble(&game()).unwrap();
        assert_eq!(
            (trouble.why.as_str(), &trouble.line),
            ("It ended by itself.", &None)
        );

        let error = line("\u{1b}[31m[Server/ERROR]\u{1b}[0m: Out of memory");
        watch.explain(&game(), &[error, chat], &SIGNS);
        let trouble = watch.trouble(&game()).unwrap();
        assert_eq!(trouble.why, "It used up its memory.");
        assert_eq!(
            trouble.line.as_deref(),
            Some("[Server/ERROR]: Out of memory")
        );
        assert_eq!(trouble.helps, Some(What::Memory));

        // One from another evening says nothing about this one.
        looks(&mut watch, at(5, json!({"state": "running"})));
        looks(
            &mut watch,
            at(7200, json!({"state": "stopped", "why": "It ended."})),
        );
        let old = line("[Server/ERROR]: Out of memory");
        watch.explain(&game(), &[old], &SIGNS);
        assert_eq!(watch.trouble(&game()).unwrap().why, "It ended.");
    }

    #[test]
    fn it_reads_the_log_again_while_that_says_nothing_yet() {
        let mut watch = Watch::<char>::default();
        let down = || json!({"state": "stopped", "why": "It ended."});
        looks(&mut watch, at(0, down()));
        watch.explain(&game(), &[], &SIGNS);
        assert_eq!(watch.puzzles(NOON + Duration::seconds(3)), [game()]);

        // Somebody was quicker than the log: what they did stays what they did.
        watch.did(&game(), 'a', &doing(What::Restart, None, 4));
        let error = Line::read(b"2026-12-25T12:00:01Z [Server/ERROR]: Out of memory\n");
        assert!(watch.explain(&game(), &[error], &SIGNS));
        let why = Happened::Wrong("It used up its memory.".to_owned());
        assert_eq!(told(&watch)[0], (0, why));
        assert_eq!(
            told(&watch)[1],
            (4, Happened::Did('a', What::Restart, None))
        );
        assert_eq!(watch.puzzles(NOON + Duration::seconds(6)), []);

        // One that never says it isn't read for ever.
        looks(&mut watch, at(10, json!({"state": "running"})));
        looks(&mut watch, at(3600, down()));
        assert_eq!(watch.puzzles(NOON + Duration::seconds(3630)), [game()]);
        assert_eq!(watch.puzzles(NOON + Duration::seconds(3800)), []);
    }

    #[test]
    fn a_line_stands_alone_without_the_machines_clock() {
        assert_eq!(
            alone("[20:41:09] [Server/ERROR]: Gone"),
            "[Server/ERROR]: Gone"
        );
        assert_eq!(alone("[Server/ERROR]: Gone"), "[Server/ERROR]: Gone");
        assert_eq!(
            alone("POST /order       500    6 ms"),
            "POST /order 500 6 ms"
        );
    }

    #[test]
    fn the_machines_own_words_are_read_too() {
        let signs = [Sign {
            words: &["disk is full"],
            means: None,
            helps: None,
        }];
        let mut watch = Watch::<char>::default();
        looks(
            &mut watch,
            at(0, json!({"state": "trouble", "why": "The disk is full."})),
        );
        assert_eq!(watch.trouble(&game()).unwrap().helps, Some(What::Restart));
        watch.explain(&game(), &[], &signs);
        let trouble = watch.trouble(&game()).unwrap();
        assert_eq!(
            (trouble.why.as_str(), trouble.helps),
            ("The disk is full.", None)
        );
    }

    #[test]
    fn a_bad_evening_stays_small() {
        let mut watch = Watch::default();
        looks(&mut watch, at(0, json!({"state": "stopped"})));
        for minute in 1..100 {
            watch.did(&game(), 'a', &doing(What::Restart, None, 60 * minute));
        }
        let steps = told(&watch);
        assert_eq!(steps.len(), MOST_STEPS);
        assert_eq!((steps[0].0, steps[MOST_STEPS - 1].0), (0, 99 * 60));
        let kept = serde_json::to_string(&watch).unwrap();
        assert_eq!(serde_json::from_str::<Watch<char>>(&kept).unwrap(), watch);
    }
}
