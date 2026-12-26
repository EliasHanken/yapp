//! Live lines against a server in memory, in made-up time.
#![allow(clippy::unwrap_used)]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep};
use yapp_domain::ChannelId;
use yapp_protocol::http::ErrorCode;
use yapp_protocol::live_lines::{LINES_SENT_BYTES, SendLinesRequest};

use super::feed::{Server, keep};
use super::{LinesWriter, LiveLines};
use crate::error::{Error, Result};

const MOMENT: Duration = Duration::from_millis(10);
const SECOND: Duration = Duration::from_secs(1);

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    /// Every post that got through, and when it came.
    came: Vec<(Instant, ChannelId, SendLinesRequest)>,
    /// What it answers next, once each.
    fails: VecDeque<Error>,
    /// How long it takes to answer.
    slow: Duration,
    /// How many posts it's answering now, and the most there ever were.
    at_once: usize,
    most_at_once: usize,
    /// Two for a sheet within less than the server allows.
    too_fast: usize,
}

fn refused(status: u16, wait: Option<u64>) -> Error {
    Error::Api {
        status,
        code: ErrorCode::Unknown,
        message: "no".into(),
        retry_after: wait.map(Duration::from_secs),
    }
}

impl Fake {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    fn fails_with(&self, e: Error) {
        self.state().fails.push_back(e);
    }

    /// The posts that got through: when, and what was in them.
    fn came(&self) -> Vec<(Duration, SendLinesRequest)> {
        let state = self.state();
        let posts = state.came.iter();
        posts
            .map(|(at, _, sent)| (*at - START.with(|s| *s), sent.clone()))
            .collect()
    }

    /// The same as words: `!` before a beginning, `+n` for what was left out.
    fn said(&self) -> Vec<String> {
        let posts = self.came().into_iter();
        posts
            .map(|(_, sent)| {
                let start = if sent.start { "!" } else { "" };
                let skipped = match sent.skipped {
                    0 => String::new(),
                    n => format!("+{n} "),
                };
                let words: Vec<String> = sent.lines.iter().map(|line| line.words()).collect();
                format!("{start}{skipped}{}", words.join(","))
            })
            .collect()
    }
}

thread_local! {
    /// When the test began: made-up time has no other beginning.
    static START: Instant = Instant::now();
}

impl Server for Fake {
    async fn send_lines(
        &self,
        channel: ChannelId,
        _panel: &str,
        _sheet: &str,
        lines: &SendLinesRequest,
    ) -> Result<()> {
        let now = Instant::now();
        let slow = {
            let mut state = self.state();
            state.at_once += 1;
            state.most_at_once = state.most_at_once.max(state.at_once);
            let last = state.came.iter().rev().find(|(_, c, _)| *c == channel);
            if last.is_some_and(|(at, ..)| now - *at < SECOND / 2) {
                state.too_fast += 1;
            }
            state.slow
        };
        sleep(slow).await;
        let mut state = self.state();
        state.at_once -= 1;
        if let Some(e) = state.fails.pop_front() {
            return Err(e);
        }
        let weight = serde_json::to_vec(lines).unwrap().len();
        assert!(weight <= LINES_SENT_BYTES, "{weight} bytes in one post");
        state.came.push((now, channel, lines.clone()));
        Ok(())
    }
}

/// A bot's live lines being sent to `fake`.
fn kept(lines: &LiveLines, fake: &Fake) -> JoinHandle<()> {
    START.with(|_| ());
    let bell = Arc::new(Notify::new());
    lines.belongs_to(&bell);
    let (all, fake) = (vec![lines.clone()], fake.clone());
    tokio::spawn(async move { match keep(&all, &fake, &bell).await {} })
}

fn log() -> LiveLines {
    LiveLines::new("server", "log")
}

#[tokio::test(start_paused = true)]
async fn nothing_is_sent_until_somebody_looks_and_then_the_last_lines_first() {
    let (fake, lines, channel) = (Fake::default(), log(), ChannelId::new());
    let _kept = kept(&lines, &fake);
    for n in 1..=250 {
        lines.write(channel, format!("{n}"));
    }
    sleep(5 * SECOND).await;
    assert_eq!(fake.came(), []);
    assert!(!lines.watched(channel));

    lines.heard(channel, true);
    sleep(MOMENT).await;
    assert!(lines.watched(channel));
    let came = fake.came();
    let [(at, first)] = &came[..] else {
        panic!("{came:?}")
    };
    assert!(*at < 6 * SECOND, "at once, not after a wait");
    assert!(first.start);
    assert_eq!(first.skipped, 0, "older ones aren't left out, only older");
    let words: Vec<String> = first.lines.iter().map(|line| line.words()).collect();
    assert_eq!(words.len(), 200);
    assert_eq!((words[0].as_str(), words[199].as_str()), ("51", "250"));

    lines.write(channel, "251");
    sleep(SECOND).await;
    assert_eq!(fake.said()[1..], ["251"]);
    // Elsewhere nobody looks.
    lines.write(ChannelId::new(), "there");
    sleep(SECOND).await;
    assert_eq!(fake.came().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn lines_are_gathered_for_half_a_second() {
    let (fake, lines, channel) = (Fake::default(), log(), ChannelId::new());
    let _kept = kept(&lines, &fake);
    lines.heard(channel, true);
    sleep(SECOND).await;
    assert_eq!(fake.came(), [], "nothing to begin with");
    let began = Instant::now();
    lines.write(channel, "a");
    sleep(SECOND / 5).await;
    lines.write(channel, "b");
    sleep(SECOND).await;
    lines.write(channel, "c");
    sleep(SECOND).await;
    // The first that goes is the beginning, whenever that is.
    assert_eq!(fake.said(), ["!a,b", "c"]);
    let at = fake.state().came[0].0 - began;
    assert!(at >= SECOND / 2 && at < SECOND / 2 + MOMENT, "{at:?}");
}

#[tokio::test(start_paused = true)]
async fn a_flood_loses_its_oldest_lines_and_says_how_many() {
    let (fake, lines, channel) = (Fake::default(), log(), ChannelId::new());
    let _kept = kept(&lines, &fake);
    lines.write(channel, "before");
    lines.heard(channel, true);
    sleep(SECOND).await;
    for n in 0..1000 {
        lines.write(channel, format!("{n:0100}"));
    }
    sleep(SECOND).await;
    // And a minute of a log that never rests.
    for n in 0..600 {
        sleep(SECOND / 10).await;
        lines.write(channel, format!("more {n}"));
    }
    sleep(SECOND).await;
    let came = fake.came();
    let (_, flood) = &came[1];
    assert!(!flood.start);
    let sent = flood.lines.len();
    assert!(sent > 100, "as many as a post takes: {sent}");
    assert_eq!(flood.skipped as usize, 1000 - sent, "the oldest are gone");
    let last = flood.lines.last().unwrap().words();
    assert_eq!(last, format!("{:0100}", 999));
    assert_eq!(fake.state().too_fast, 0, "never more than two a second");
    assert_eq!(
        came.last().unwrap().1.lines.last().unwrap().words(),
        "more 599"
    );
}

#[tokio::test(start_paused = true)]
async fn one_post_at_a_time_and_what_came_meanwhile_goes_in_the_next() {
    let (fake, lines, channel) = (Fake::default(), log(), ChannelId::new());
    fake.state().slow = 3 * SECOND;
    let _kept = kept(&lines, &fake);
    lines.write(channel, "a");
    lines.heard(channel, true);
    for word in ["b", "c", "d", "e"] {
        sleep(SECOND).await;
        lines.write(channel, word);
    }
    sleep(10 * SECOND).await;
    assert_eq!(fake.state().most_at_once, 1);
    // The first took until "d" was written; half a second later the next one went.
    assert_eq!(fake.said(), ["!a", "b,c,d", "e"]);
}

#[tokio::test(start_paused = true)]
async fn it_stops_when_nobody_looks_any_more() {
    let (fake, lines, channel) = (Fake::default(), log(), ChannelId::new());
    let _kept = kept(&lines, &fake);
    lines.write(channel, "a");
    lines.heard(channel, true);
    sleep(SECOND).await;
    // The server says so on the gateway.
    lines.heard(channel, false);
    lines.write(channel, "b");
    sleep(5 * SECOND).await;
    assert_eq!(fake.said(), ["!a"]);

    // Or to what's sent, if the bot didn't hear.
    lines.heard(channel, true);
    sleep(SECOND).await;
    assert_eq!(fake.said(), ["!a", "!a,b"]);
    fake.fails_with(refused(409, None));
    lines.write(channel, "c");
    sleep(SECOND).await;
    assert!(!lines.watched(channel));
    lines.write(channel, "d");
    sleep(5 * SECOND).await;
    assert_eq!(fake.came().len(), 2, "nothing after the 409");

    // Whoever comes then gets all of it.
    lines.heard(channel, true);
    sleep(SECOND).await;
    assert_eq!(fake.said()[2..], ["!a,b,c,d"]);
}

#[tokio::test(start_paused = true)]
async fn told_to_wait_it_waits_and_counts_what_it_lost() {
    let (fake, lines, channel) = (Fake::default(), log(), ChannelId::new());
    let _kept = kept(&lines, &fake);
    lines.write(channel, "a");
    lines.heard(channel, true);
    sleep(SECOND).await;
    fake.fails_with(refused(429, Some(4)));
    let began = Instant::now();
    lines.write(channel, "b");
    lines.write(channel, "c");
    sleep(2 * SECOND).await;
    lines.write(channel, "d");
    sleep(10 * SECOND).await;
    assert_eq!(fake.said(), ["!a", "+2 d"]);
    let at = fake.state().came[1].0 - began;
    assert!(at >= 4 * SECOND, "not before it may: {at:?}");
}

#[tokio::test(start_paused = true)]
async fn a_beginning_that_didnt_get_through_goes_again() {
    let (fake, lines, channel) = (Fake::default(), log(), ChannelId::new());
    let _kept = kept(&lines, &fake);
    fake.fails_with(Error::Network("away".into()));
    fake.fails_with(refused(503, None));
    lines.write(channel, "a");
    lines.heard(channel, true);
    sleep(SECOND).await;
    lines.write(channel, "b");
    sleep(10 * SECOND).await;
    assert_eq!(fake.said(), ["!a,b"]);
}

#[tokio::test(start_paused = true)]
async fn lines_the_server_wont_have_are_dropped_and_the_rest_goes_on() {
    let (fake, lines, channel) = (Fake::default(), log(), ChannelId::new());
    let _kept = kept(&lines, &fake);
    lines.heard(channel, true);
    fake.fails_with(refused(400, None));
    lines.write(channel, "a");
    sleep(SECOND).await;
    lines.write(channel, "b");
    sleep(SECOND).await;
    assert_eq!(fake.said(), ["+1 b"]);
    assert!(lines.watched(channel));
}

#[tokio::test(start_paused = true)]
async fn after_a_new_connection_only_what_the_server_names_is_looked_at() {
    let (fake, lines) = (Fake::default(), log());
    let (here, there) = (ChannelId::new(), ChannelId::new());
    let _kept = kept(&lines, &fake);
    for channel in [here, there] {
        lines.write(channel, "a");
        lines.heard(channel, true);
    }
    sleep(SECOND).await;
    assert_eq!(fake.said(), ["!a", "!a"]);
    // Connected anew: somebody still looks here, and the last lines go again as a beginning,
    // so that nothing comes twice.
    lines.heard_nothing();
    lines.heard(here, true);
    for channel in [here, there] {
        lines.write(channel, "b");
    }
    sleep(SECOND).await;
    assert_eq!(fake.said()[2..], ["!a,b"]);
    assert!(lines.watched(here) && !lines.watched(there));
}

#[tokio::test(start_paused = true)]
async fn what_wrote_them_started_again() {
    let (fake, lines, channel) = (Fake::default(), log(), ChannelId::new());
    let _kept = kept(&lines, &fake);
    lines.write(channel, "a");
    lines.heard(channel, true);
    sleep(SECOND).await;
    lines.begin_anew(channel);
    lines.write(channel, "b");
    sleep(SECOND).await;
    assert_eq!(fake.said(), ["!a", "!b"]);
}

/// Counts how often something is followed, and how many of those still run.
#[derive(Clone, Default)]
struct Followed {
    begun: Arc<AtomicUsize>,
    running: Arc<AtomicUsize>,
}

struct Running(Arc<AtomicUsize>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Followed {
    /// A log with two lines to begin with, and one more every second.
    fn log(&self) -> LiveLines {
        let followed = self.clone();
        log().while_watched(move |to: LinesWriter| {
            let n = followed.begun.fetch_add(1, Ordering::Relaxed) + 1;
            followed.running.fetch_add(1, Ordering::Relaxed);
            let running = Running(followed.running.clone());
            async move {
                let _running = running;
                to.write(format!("old {n}"));
                to.write(format!("older {n}"));
                let mut tick = 0;
                loop {
                    sleep(SECOND).await;
                    tick += 1;
                    to.write(format!("tick {tick}"));
                }
            }
        })
    }

    fn now(&self) -> (usize, usize) {
        let get = |n: &AtomicUsize| n.load(Ordering::Relaxed);
        (get(&self.begun), get(&self.running))
    }
}

#[tokio::test(start_paused = true)]
async fn what_is_followed_runs_only_while_somebody_looks() {
    let (fake, followed, channel) = (Fake::default(), Followed::default(), ChannelId::new());
    let lines = followed.log();
    let _kept = kept(&lines, &fake);
    sleep(5 * SECOND).await;
    assert_eq!(followed.now(), (0, 0));

    lines.heard(channel, true);
    sleep(SECOND * 7 / 4).await;
    assert_eq!(followed.now(), (1, 1));
    assert_eq!(fake.said(), ["!old 1,older 1", "tick 1"]);

    lines.heard(channel, false);
    sleep(SECOND).await;
    assert_eq!(
        followed.now(),
        (1, 0),
        "dropped with the last one who looked"
    );
    sleep(5 * SECOND).await;
    assert_eq!(fake.came().len(), 2);

    // The next time it brings the last lines itself: those from before aren't sent as well.
    lines.heard(channel, true);
    sleep(SECOND * 3 / 4).await;
    assert_eq!(followed.now(), (2, 1));
    assert_eq!(fake.said()[2..], ["!old 2,older 2"]);

    // The server answers that nobody looks: the same.
    fake.fails_with(refused(409, None));
    sleep(2 * SECOND).await;
    assert_eq!(followed.now(), (2, 0));
}

#[tokio::test(start_paused = true)]
async fn what_is_followed_may_break_without_harm_to_the_rest() {
    let (fake, channel, other) = (Fake::default(), ChannelId::new(), ChannelId::new());
    let lines = log().while_watched(move |to: LinesWriter| async move {
        to.write("began");
        assert!(to.channel() != channel, "broken on purpose");
        std::future::pending::<()>().await;
    });
    let _kept = kept(&lines, &fake);
    lines.heard(channel, true);
    sleep(SECOND).await;
    assert!(!lines.watched(channel), "not tried over and over");
    lines.heard(other, true);
    sleep(SECOND).await;
    assert_eq!(fake.said(), ["!began"]);
    assert!(lines.watched(other));
    // Whoever looks anew has it tried anew.
    lines.heard(channel, true);
    sleep(SECOND).await;
    assert!(!lines.watched(channel));
}

#[tokio::test(start_paused = true)]
async fn a_log_that_ended_still_sends_what_it_wrote() {
    let (fake, channel) = (Fake::default(), ChannelId::new());
    let lines = log().while_watched(|to: LinesWriter| async move { to.write("the end") });
    let _kept = kept(&lines, &fake);
    lines.heard(channel, true);
    sleep(SECOND).await;
    assert_eq!(fake.said(), ["!the end"]);
    assert!(lines.watched(channel));
}

#[test]
fn a_line_is_sent_as_the_server_keeps_it() {
    let (lines, channel) = (log(), ChannelId::new());
    lines.heard(channel, true);
    lines.write(channel, "a\tb  ");
    lines.write(channel, "x".repeat(5_000));
    let sent = lines.take(channel).unwrap();
    assert_eq!(sent.lines[0].words(), "a   b");
    assert_eq!(sent.lines[1].chars(), 400);
}

#[tokio::test(start_paused = true)]
async fn a_late_no_doesnt_end_it_for_whoever_came_back_meanwhile() {
    let (fake, lines, channel) = (Fake::default(), log(), ChannelId::new());
    let _kept = kept(&lines, &fake);
    lines.write(channel, "a");
    lines.heard(channel, true);
    sleep(SECOND).await;
    assert_eq!(fake.said(), ["!a"]);

    // They turn away while a post is on its way, and are back before its answer is.
    fake.state().slow = SECOND / 5;
    fake.fails_with(refused(409, None));
    lines.write(channel, "b");
    sleep(SECOND / 2 + SECOND / 10).await;
    lines.heard(channel, false);
    lines.heard(channel, true);
    sleep(2 * SECOND).await;
    assert!(lines.watched(channel), "the server said so last");
    assert_eq!(fake.said()[1..], ["!a,b"]);
    lines.write(channel, "c");
    sleep(2 * SECOND).await;
    assert_eq!(fake.said()[2..], ["c"]);
}
