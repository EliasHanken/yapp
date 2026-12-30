//! The trial for side talk's key on Windows, before any of it is built into the app: can
//! one key be heard in games without a hook, and can its release be trusted?
//!
//! ```text
//! talk-key-spike [--key F8] [--seconds 120] [--note "borderless game"]
//! ```
//!
//! It takes the key from every program, alone and with Shift, Ctrl and Alt, and gives it
//! back when the time is up (30 minutes at most) or the program is closed. While the key is
//! held it asks Windows every 10 ms whether it's still down. Each press and its end go on
//! the screen and into `results/trial.log`, with how late they were noticed, what speaks
//! against the end, and the shape and rights of what was in front: no other key, no title
//! and no program's name.
//!
//! It can't know of a press that Windows never told of. So count your own, and compare with
//! the last line.

mod hold;
mod key;
mod system;

use std::fmt::Display;
use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use hold::{End, Hold, Look, Rights};
use key::Asked;
use system::{Press, Taken, look, shape};

const LOG: &str = "results/trial.log";

fn main() -> Result<()> {
    let asked = Asked::read(std::env::args().skip(1))?;
    system::see_real_pixels();
    let mut log = Log::open()?;
    let (key, seconds) = (asked.key, asked.lasts.as_secs());
    log.line(format_args!("--- {}: {key} for {seconds} s", asked.note))?;
    if system::we_are_administrator() {
        log.line("The trial runs as administrator: start it as an ordinary program instead.")?;
    }
    let taken = match Taken::take(key) {
        Ok(taken) => taken,
        Err(e) => {
            log.line(&e)?;
            return Err(e);
        }
    };
    for (mix, why) in &taken.refused {
        log.line(format_args!("refused {mix}: {why}"))?;
    }
    log.line(format_args!(
        "{key} is taken. Nobody hears you: this is only a trial."
    ))?;
    // What an answer costs, and that the looks work at all.
    let asking = Instant::now();
    let front = look();
    let took = asking.elapsed().as_micros();
    let front = in_front(front);
    log.line(format_args!(
        "in front now: {front} (a look took {took} µs)"
    ))?;

    let mut count = Count::default();
    while let Some(left) = asked.lasts.checked_sub(log.now()) {
        if let Some(press) = taken.next_press(left) {
            let end = follow(&taken, &press, asked.lasts, &mut log)?;
            count.add(&end);
        }
    }
    drop(taken);
    log.line(format_args!("{key} is given back. {count}"))
}

/// From a press to its end.
fn follow(taken: &Taken, press: &Press, lasts: Duration, log: &mut Log) -> Result<End> {
    let heard = log.now();
    let mut hold = Hold::new(heard.saturating_sub(press.waited));
    // Asked before anything is written, which takes time.
    let mut end = ask(taken, &mut hold, log);
    log.line(format_args!(
        "press {}, told {} ms late | in front: {}",
        press.mix,
        press.waited.as_millis(),
        in_front(look())
    ))?;
    let end = loop {
        if let Some(end) = end {
            break end;
        }
        if log.now() >= lasts {
            break hold.cut_short(log.now());
        }
        std::thread::sleep(hold::EVERY);
        end = ask(taken, &mut hold, log);
        // Another mix, or up and down again between two questions. After the end it's the
        // next press.
        if end.is_none()
            && let Some(again) = taken.next_press(Duration::ZERO)
        {
            log.line(format_args!("  told of a press {} while held", again.mix))?;
        }
    };
    log.line(format_args!("  {end} | in front: {}", in_front(look())))?;
    Ok(end)
}

/// Is it still down? With a look at what's in front before and after.
fn ask(taken: &Taken, hold: &mut Hold, log: &Log) -> Option<End> {
    let before = look();
    let down = taken.is_down();
    let now = log.now();
    hold.answer(now, down, [before, look()])
}

fn in_front(look: Look) -> String {
    let rights = match look.rights {
        Rights::NoMoreThanOurs => "ordinary rights",
        Rights::More => "more rights (administrator)",
        Rights::NotTold => "rights not told",
    };
    let elsewhere = match (look.our_desktop, look.away) {
        (true, false) => "",
        (false, false) => ", another desktop",
        (true, true) => ", nobody there",
        (false, true) => ", another desktop, nobody there",
    };
    format!("{}, {rights}{elsewhere}", shape())
}

/// For the last line.
#[derive(Default)]
struct Count {
    presses: usize,
    sure: usize,
}

impl Count {
    fn add(&mut self, end: &End) {
        self.presses += 1;
        self.sure += usize::from(end.doubts.is_empty());
    }
}

impl Display for Count {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Count { presses, sure } = self;
        write!(
            f,
            "Heard {presses} presses: {sure} ended for sure, {} not.",
            presses - sure
        )
    }
}

/// What's written goes to the screen and the file, with the seconds since the start.
struct Log {
    started: Instant,
    file: File,
}

impl Log {
    fn open() -> Result<Log> {
        fs::create_dir_all("results").context("results/ can't be made here")?;
        let file = OpenOptions::new().create(true).append(true).open(LOG);
        Ok(Log {
            started: Instant::now(),
            file: file.with_context(|| format!("{LOG} can't be written"))?,
        })
    }

    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    fn line(&mut self, what: impl Display) -> Result<()> {
        let line = format!("{:8.3} {what}", self.now().as_secs_f64());
        println!("{line}");
        writeln!(self.file, "{line}").with_context(|| format!("{LOG} can't be written"))
    }
}
