//! One game for one player, both halves here. When several play, the rules run beside the
//! server instead (slice 2 of the plan), and what goes between the halves goes over it.

use std::time::Duration;

use yapp_box_game::link::{
    Draw, End, Happened, MAX_CHANGES, MAX_HAPPENED, MAX_LOG_LINES, Open, Picture, Standing, Table,
};

use crate::guard::within;
use crate::half::{Fault, Rules, Screen, rules, screen};

/// Whoever plays alone.
const SEAT: u8 = 0;

/// To compile both halves and start them.
const TO_OPEN: Duration = Duration::from_secs(10);
/// For one step of the rules, or one picture. Far more than they should take: a computer can
/// be busy with other things.
const AT_ONCE: Duration = Duration::from_millis(250);
/// A game stands still while nobody looks: after a pause it goes on from where it was.
const MAX_PASSED: u64 = 250;

const MAX_TELL: usize = 16 * 1024;
const MAX_SHOW: usize = 4 * 1024;
const MAX_SAY: usize = 1024;
const MAX_SAYS: usize = 16;

pub struct Round {
    rules: Rules,
    screen: Screen,
    ticks: u64,
    /// Milliseconds the game has been running, and the steps its rules took.
    now: u64,
    steps: u64,
    /// For the rules' next step.
    for_rules: Vec<rules::Event>,
    /// For the next picture.
    for_screen: Vec<screen::Event>,
    /// How many messages the screen sent.
    said: u32,
}

impl Round {
    pub fn open(open: Open) -> Result<Round, Fault> {
        let [rules_seed, screen_seed] = open.seeds;
        let (rules, screen) = within(TO_OPEN, End::NotReady, || {
            let rules = Rules::start(&open.rules, rules_seed)?;
            Ok((rules, Screen::start(&open.screen, screen_seed)?))
        })?;
        let me = rules::Player {
            seat: SEAT,
            name: open.table.name.clone(),
        };
        Ok(Round {
            rules,
            screen,
            ticks: u64::from(open.ticks),
            now: 0,
            steps: 0,
            for_rules: vec![rules::Event::Sat(me)],
            for_screen: vec![seen(open.table)],
            said: 0,
        })
    }

    /// Let time go on, and draw.
    pub fn draw(&mut self, draw: Draw) -> Result<Picture, Fault> {
        self.now += u64::from(draw.passed).min(MAX_PASSED);
        let happened = draw.happened.into_iter().take(MAX_HAPPENED);
        self.for_screen.extend(happened.map(|what| match what {
            Happened::Control { number, down } => {
                screen::Event::Control(screen::Control { number, down })
            }
        }));
        let finished = self.decide()?;
        let what = std::mem::take(&mut self.for_screen);
        let picture = within(AT_ONCE, End::Stuck, || self.screen.frame(self.now, &what))?;
        self.say(picture.say)?;
        // The app wouldn't take it, and couldn't say why.
        if picture.changes.len() > MAX_CHANGES {
            let why = format!("a picture of more than {MAX_CHANGES} changes");
            return Err(Fault::new(End::TooMuch, why));
        }

        let mut log = self.rules.log();
        log.extend(self.screen.log());
        log.truncate(MAX_LOG_LINES);
        Ok(Picture {
            changes: picture.changes.into_iter().map(Into::into).collect(),
            aloud: picture.aloud,
            finished,
            log,
        })
    }

    /// Run the rules as often as they should have run by now. How the round ended, if it did.
    fn decide(&mut self) -> Result<Option<Vec<Standing>>, Fault> {
        let mut finished = None;
        // The newest of what the rules show is enough, after all that they tell.
        let mut newest = None;
        while let Some(at) = self.due() {
            self.steps += 1;
            let what = std::mem::take(&mut self.for_rules);
            let orders = within(AT_ONCE, End::TooMuch, || self.rules.step(at, &what))?;
            for order in orders {
                match order {
                    rules::Order::Tell(message) => {
                        let what = fits(message, MAX_TELL)?;
                        self.for_screen.extend(what.map(screen::Event::Told));
                    }
                    rules::Order::Show(message) => {
                        let heard = self.said;
                        if let Some(what) = fits(message, MAX_SHOW)? {
                            newest = Some(screen::Shown { heard, what });
                        }
                    }
                    rules::Order::Finish(all) => finished = Some(standings(all)),
                }
            }
        }
        self.for_screen.extend(newest.map(screen::Event::Shown));
        Ok(finished)
    }

    /// When the rules' next step is, if that has come. Without ticks they run when there is
    /// something for them.
    fn due(&self) -> Option<u64> {
        if self.ticks == 0 {
            return (!self.for_rules.is_empty()).then_some(self.now);
        }
        let at = self.steps * 1000 / self.ticks;
        (at <= self.now).then_some(at)
    }

    /// What the screen says goes to the rules' next step.
    fn say(&mut self, all: Vec<Vec<u8>>) -> Result<(), Fault> {
        if all.len() > MAX_SAYS || all.iter().any(|what| what.len() > MAX_SAY) {
            return Err(Fault::new(End::TooMuch, "the screen said too much at once"));
        }
        for what in all {
            self.said = self.said.wrapping_add(1);
            self.for_rules.push(rules::Event::Said(rules::Said {
                seat: SEAT,
                number: self.said,
                what,
            }));
        }
        Ok(())
    }
}

/// What the rules send, if it's for the one who plays.
fn fits(message: rules::Message, most: usize) -> Result<Option<Vec<u8>>, Fault> {
    if message.what.len() > most {
        return Err(Fault::new(End::TooMuch, "the rules sent too much at once"));
    }
    let mine = match message.to {
        rules::To::Everyone => true,
        rules::To::One(seat) => seat == SEAT,
    };
    Ok(mine.then_some(message.what))
}

fn standings(all: Vec<rules::Standing>) -> Vec<Standing> {
    let each = |s: rules::Standing| Standing {
        seat: s.seat,
        place: s.place,
        points: s.points,
    };
    all.into_iter().map(each).collect()
}

fn seen(table: Table) -> screen::Event {
    let me = screen::Player {
        seat: SEAT,
        name: table.name,
    };
    screen::Event::Table(screen::Table {
        you: SEAT,
        players: vec![me],
        dark: table.dark,
        calm: table.calm,
    })
}
