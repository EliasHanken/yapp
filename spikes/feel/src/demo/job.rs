//! A made-up job on a timetable. Nothing runs: no program, no network, no AI. What it gives are
//! the same words that a real agent would send, one after the other, and the rest of the demo
//! knows nothing else. So this file is the one that a real agent replaces.

use std::collections::VecDeque;

use crate::dots::State;

use super::world::{COMPUTERS, Mode, ROBIN};

/// Who does a step: the one that was asked, or its helper.
pub const LEAD: usize = 0;
pub const HELPER: usize = 1;

/// What an agent tells.
#[derive(Clone, Debug)]
pub enum Tell {
    Step(Step),
    /// How far a step is. `of` only if it's known.
    Count(Count),
    /// What a step is at right now.
    At(&'static str, &'static str),
    /// A step has another name now.
    Says(&'static str, &'static str),
    Done(&'static str),
    Failed(&'static str),
    /// The line on top, without a count.
    Head(&'static str),
    /// The helper comes, and what stands beside it.
    Helper(String),
    /// A step made a part of the result.
    Made(&'static str, Part, &'static str),
    /// It needs a yes before it goes on.
    Asks,
    /// It's over. With the name of what was made, or an answer in words and maybe a list.
    Over(Result),
}

#[derive(Clone, Debug)]
pub struct Step {
    pub key: &'static str,
    pub lane: usize,
    pub doing: State,
    pub icon: &'static str,
    pub name: &'static str,
    /// What it did exactly, for who presses it.
    pub detail: String,
    /// The steps it goes on from. Nothing means the last one of the same agent.
    pub after: &'static [&'static str],
    /// It goes round the step before it.
    pub round: bool,
    /// It doesn't change the line on top.
    pub quiet: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Count {
    pub key: &'static str,
    pub n: u32,
    pub of: Option<u32>,
    pub what: &'static str,
    /// Whether the line on top says it too.
    pub head: bool,
    pub item: &'static str,
}

/// A part of what is made, which appears in the small picture.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Title,
    Lifts,
    Weeks,
    Server,
}

#[derive(Clone, Debug)]
pub enum Result {
    Made(&'static str),
    Answer(String, &'static [&'static str]),
}

/// A job that is going on.
pub struct Job {
    coming: VecDeque<(f64, Tell)>,
    at: f64,
    mode: Mode,
    on: Vec<usize>,
    pub waits: bool,
}

impl Job {
    /// `words` is what was asked; `on` are the computers it works on.
    pub fn new(mode: Mode, words: &str, on: &[usize]) -> Job {
        let mut s = Script::default();
        s.wait(360.0);
        if on.contains(&ROBIN) {
            s.step(Step {
                detail: "Robin's PC is asleep, and only Robin can lend it".into(),
                ..step("robin", State::YourYes, "people", "Asking Robin for the PC")
            });
            s.wait(1700.0);
            s.tell(Tell::Says("robin", "Robin said yes"));
            s.done("robin", 300.0);
        }
        match mode {
            Mode::Ask => asked(&mut s, words),
            Mode::Plan => planned(&mut s, words),
            Mode::Build => first_half(&mut s, on),
        }
        Job {
            coming: s.in_order(),
            at: 0.0,
            mode,
            on: on.to_owned(),
            waits: false,
        }
    }

    /// Lets `time` seconds pass, and gives what was told in them.
    pub fn tick(&mut self, time: f32) -> Vec<Tell> {
        if self.waits {
            return vec![];
        }
        self.at += time as f64 * 1000.0;
        let mut told = vec![];
        while let Some((when, _)) = self.coming.front()
            && *when <= self.at
            && !self.waits
        {
            let Some((_, tell)) = self.coming.pop_front() else {
                break;
            };
            self.waits = matches!(tell, Tell::Asks);
            told.push(tell);
        }
        told
    }

    pub fn answer(&mut self, yes: bool) {
        if self.waits && self.mode == Mode::Build {
            let mut s = Script::default();
            second_half(&mut s, &self.on, yes);
            (self.coming, self.at, self.waits) = (s.in_order(), 0.0, false);
        }
    }
}

/// A timetable being written: each line comes at the time it has got to.
#[derive(Default, Clone)]
struct Script {
    at: f64,
    lines: Vec<(f64, Tell)>,
}

fn step(key: &'static str, doing: State, icon: &'static str, name: &'static str) -> Step {
    Step {
        key,
        lane: LEAD,
        doing,
        icon,
        name,
        detail: String::new(),
        after: &[],
        round: false,
        quiet: false,
    }
}

impl Script {
    fn wait(&mut self, ms: f64) {
        self.at += ms;
    }

    fn tell(&mut self, tell: Tell) {
        self.lines.push((self.at, tell));
    }

    fn step(&mut self, step: Step) {
        self.tell(Tell::Step(step));
    }

    fn done(&mut self, key: &'static str, then: f64) {
        self.tell(Tell::Done(key));
        self.wait(then);
    }

    /// Two at the same time; it goes on when both are done.
    fn both(&mut self, one: impl FnOnce(&mut Script), two: impl FnOnce(&mut Script)) {
        let new = || Script {
            at: self.at,
            lines: vec![],
        };
        let (mut a, mut b) = (new(), new());
        one(&mut a);
        two(&mut b);
        self.at = a.at.max(b.at);
        self.lines.extend(a.lines);
        self.lines.extend(b.lines);
    }

    fn in_order(mut self) -> VecDeque<(f64, Tell)> {
        self.lines.sort_by(|a, b| a.0.total_cmp(&b.0));
        self.lines.into()
    }

    fn thinks(&mut self, key: &'static str, name: &'static str, detail: &str, long: f64) {
        self.step(Step {
            detail: detail.into(),
            ..step(key, State::Reasoning, "auto", name)
        });
        self.wait(long);
        self.done(key, 120.0);
    }

    fn counts(&mut self, every: f64, count: Count, to: u32, items: &[&'static str]) {
        for n in 1..=to {
            self.wait(every);
            let item = items.get(n as usize - 1).copied().unwrap_or("");
            self.tell(Tell::Count(Count { n, item, ..count }));
        }
        self.wait(160.0);
    }

    fn looks(&mut self, n: u32) {
        self.step(Step {
            detail: "Searched the project by name and by content".into(),
            ..step(
                "look",
                State::Searching,
                "search",
                "Searching what we already have",
            )
        });
        let count = Count {
            key: "look",
            n: 0,
            of: None,
            what: "files fit",
            head: true,
            item: "",
        };
        self.counts(1100.0 / n as f64, count, n, &FILES);
        self.done("look", 0.0);
    }

    fn reads(&mut self, n: u32, name: &'static str) {
        self.step(Step {
            detail: FILES[..n as usize].join(", "),
            ..step("read", State::Reading, "doc", name)
        });
        let count = Count {
            key: "read",
            n: 0,
            of: Some(n),
            what: "files read",
            head: true,
            item: "",
        };
        self.counts(1000.0 / n as f64, count, n, &FILES);
        self.done("read", 0.0);
    }
}

const FILES: [&str; 8] = [
    "today.swift",
    "backup.rs",
    "sign-in.rs",
    "people.sql",
    "colours.json",
    "readme.md",
    "server.toml",
    "lift-list.swift",
];

/// What stands there when somebody asks something of their own.
fn acted(words: &str) -> String {
    let short: String = words.chars().take(48).collect();
    let more = if short.len() < words.len() { "…" } else { "" };
    format!(
        "In the app, the answer to \"{short}{more}\" would come here, word by word. This demo only acts it out."
    )
}

fn asked(s: &mut Script, words: &str) {
    s.thinks(
        "think",
        "Working out where to look",
        "Read your question and this channel",
        900.0,
    );
    s.looks(5);
    s.reads(5, "Reading those 5");
    s.thinks(
        "compare",
        "Comparing the last two nights",
        "backup.log, lines 1180 to 1214",
        1100.0,
    );
    let answer = match words.to_lowercase().contains("backup") {
        true => "The disk was full at 02:14. Copies from March were never deleted, and they take up 61 GB. I can delete those and run it again, if you say so.".to_owned(),
        false => acted(words),
    };
    s.tell(Tell::Over(Result::Answer(answer, &[])));
}

fn planned(s: &mut Script, words: &str) {
    s.thinks(
        "think",
        "Working out what to ask",
        "What two data centres need from us",
        900.0,
    );
    s.step(Step {
        detail: "Price pages, read today, in the browser".into(),
        ..step("cost", State::Using, "screen", "Looking up what they cost")
    });
    let count = Count {
        key: "cost",
        n: 0,
        of: None,
        what: "pages read",
        head: true,
        item: "",
    };
    let pages = ["Falkenstein", "Helsinki", "backup storage", "traffic"];
    s.counts(420.0, count, 4, &pages);
    s.done("cost", 0.0);
    s.looks(7);
    s.thinks(
        "order",
        "Putting it in order",
        "What has to come first, and what can wait",
        900.0,
    );
    let answer = match words == Mode::Plan.sample() {
        true => Result::Answer(
            "Four steps, about 38 euro more a month".into(),
            &[
                "Copy everything to the second place, and check the copy",
                "Let both run side by side for a week",
                "Send people to the nearer one",
                "Practise losing one of them, on a quiet morning",
            ],
        ),
        false => Result::Answer(acted(words), &[]),
    };
    s.tell(Tell::Over(answer));
}

/// Up to the question.
fn first_half(s: &mut Script, on: &[usize]) {
    s.thinks(
        "think",
        "Thinking about what you need",
        "Three screens, one server, works without internet too",
        900.0,
    );
    s.looks(6);
    s.reads(6, "Reading those 6");
    s.step(Step {
        detail: "The app here, its server with the helper".into(),
        ..step(
            "split",
            State::Helpers,
            "split",
            "Splitting the work in two",
        )
    });
    s.wait(550.0);
    let other = match on {
        [_, second, ..] => format!("on {}", COMPUTERS[*second].the),
        [one] => format!("beside it on {}", COMPUTERS[*one].the),
        [] => String::new(),
    };
    s.tell(Tell::Helper(other));
    s.wait(650.0);
    s.done("split", 0.0);
    s.both(
        |s| {
            s.step(Step {
                detail: "SwiftUI: Today, Lift, Weeks".into(),
                after: &["split"],
                ..step(
                    "screens",
                    State::Editing,
                    "pen",
                    "Writing the three screens",
                )
            });
            let parts = [
                (Part::Title, "Today"),
                (Part::Lifts, "Lifts"),
                (Part::Weeks, "Weeks"),
            ];
            for (i, (part, name)) in parts.into_iter().enumerate() {
                s.wait(760.0);
                s.tell(Tell::Made("screens", part, name));
                s.tell(Tell::Count(Count {
                    key: "screens",
                    n: i as u32 + 1,
                    of: Some(3),
                    what: "screens",
                    head: true,
                    item: "",
                }));
            }
            s.wait(300.0);
            s.done("screens", 0.0);
            s.step(Step {
                detail: "lift-list.swift, 84 new lines".into(),
                ..step("buttons", State::Working, "play", "Making the buttons work")
            });
            for file in ["lift-list.swift", "week.swift", "today.swift"] {
                s.wait(360.0);
                s.tell(Tell::At("buttons", file));
            }
            s.wait(200.0);
            s.done("buttons", 0.0);
        },
        |s| {
            s.wait(420.0);
            s.step(Step {
                lane: HELPER,
                quiet: true,
                detail: "Postgres: people, lifts, sets, weeks".into(),
                after: &["split"],
                ..step(
                    "tables",
                    State::Editing,
                    "server",
                    "Making a place for the lifts",
                )
            });
            let count = Count {
                key: "tables",
                n: 0,
                of: Some(4),
                what: "tables",
                head: false,
                item: "",
            };
            s.counts(480.0, count, 4, &[]);
            s.done("tables", 0.0);
        },
    );
    s.wait(200.0);
    s.step(Step {
        lane: HELPER,
        quiet: true,
        detail: "Opens port 443 on the server, for this app only".into(),
        ..step(
            "ask",
            State::YourYes,
            "lock",
            "May I open it to the internet?",
        )
    });
    s.tell(Tell::Asks);
}

/// From the answer on.
fn second_half(s: &mut Script, on: &[usize], yes: bool) {
    s.done("ask", 200.0);
    let (name, detail) = match yes {
        true => ("Opening it for phones", "Address and certificate are ready"),
        false => ("Keeping it on our own network", "Works at home only"),
    };
    s.step(Step {
        lane: HELPER,
        quiet: true,
        detail: detail.into(),
        ..step("open", State::Working, "key", name)
    });
    s.tell(Tell::Head("Working"));
    s.wait(800.0);
    s.tell(Tell::Made("open", Part::Server, "Our server"));
    s.wait(250.0);
    s.done("open", 0.0);
    s.step(Step {
        detail: "The sign-in page answered: 401, wrong address".into(),
        after: &["buttons", "open"],
        ..step(
            "sign",
            State::Working,
            "play",
            "Signing in for the first time",
        )
    });
    s.wait(900.0);
    s.tell(Tell::Failed("sign"));
    s.tell(Tell::Head("That didn't work"));
    s.wait(950.0);
    s.step(Step {
        detail: "Asked the server for its real address first".into(),
        after: &["buttons"],
        round: true,
        ..step("again", State::Retrying, "play", "Signing in another way")
    });
    s.wait(1400.0);
    s.done("again", 0.0);
    let tests = match on {
        [_, second, ..] => format!("40 tests, on {}", COMPUTERS[*second].the),
        _ => "40 tests, on the same computer".into(),
    };
    s.both(
        |s| {
            s.step(Step {
                lane: HELPER,
                detail: tests,
                ..step("tests", State::Working, "check", "Testing the server")
            });
            let count = Count {
                key: "tests",
                n: 0,
                of: Some(40),
                what: "tests passed",
                head: true,
                item: "",
            };
            // Two at a time: faster than that, no count can be read.
            for n in (2..=40).step_by(2) {
                s.wait(152.0);
                s.tell(Tell::Count(Count { n, ..count }));
            }
            s.wait(160.0);
            s.done("tests", 0.0);
        },
        |s| {
            s.wait(160.0);
            s.step(Step {
                quiet: true,
                detail: "Xcode, 96 files".into(),
                ..step(
                    "build",
                    State::Background,
                    "phone",
                    "Building it, in the background",
                )
            });
            s.both(
                |s| {
                    for i in 1..=32 {
                        s.wait(94.0);
                        s.tell(Tell::Count(Count {
                            key: "build",
                            n: i * 3,
                            of: Some(96),
                            what: "files",
                            head: false,
                            item: "",
                        }));
                    }
                    s.wait(120.0);
                    s.done("build", 0.0);
                },
                |s| {
                    s.wait(1300.0);
                    s.step(Step {
                        quiet: true,
                        detail: "A long job, so it keeps what matters and drops the rest".into(),
                        after: &["again"],
                        ..step("tidy", State::Compacting, "stack", "Tidying up its memory")
                    });
                    s.wait(1500.0);
                    s.done("tidy", 0.0);
                },
            );
        },
    );
    s.step(Step {
        detail: "Opened it on a test iPhone, added a lift, closed it, looked again".into(),
        after: &["tests", "build", "tidy"],
        ..step(
            "try",
            State::Using,
            "screen",
            "Trying it like a person would",
        )
    });
    let count = Count {
        key: "try",
        n: 0,
        of: Some(6),
        what: "things work",
        head: true,
        item: "",
    };
    s.counts(430.0, count, 6, &[]);
    s.done("try", 420.0);
    s.tell(Tell::Over(Result::Made("Liftbook")));
}
