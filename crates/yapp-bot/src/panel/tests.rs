//! The keeper against a server in memory, in made-up time.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep};
use yapp_domain::ChannelId;
use yapp_protocol::http::ErrorCode;
use yapp_protocol::panels::{BotPanelDto, PanelState, SetPanelResponse};

use super::keeper::{Keeper, May, Server};
use super::newer::Newer;
use super::{Bell, Panel, PanelPage};
use crate::api::Client;
use crate::error::{Error, Result};
use crate::secret::BotToken;

const SECOND: Duration = Duration::from_secs(1);
const MINUTE: Duration = Duration::from_secs(60);

/// A server with the real one's limits.
#[derive(Clone, Default)]
struct Fake(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    /// The bot may have panels.
    may: bool,
    /// How often it was asked where they are.
    asked: usize,
    there: BTreeMap<ChannelId, (u64, Option<PanelPage>)>,
    /// Every page that came, and when.
    came: Vec<(Instant, ChannelId, Option<PanelPage>)>,
    changes: VecDeque<Instant>,
    /// It was asked more than it allows.
    too_fast: usize,
    /// What it answers next, once each.
    fails: VecDeque<Error>,
    /// It's down: how often it was asked all the same.
    away: bool,
    failed: usize,
    /// It can't take any page there.
    trips_over: Option<ChannelId>,
}

fn refused(status: u16, code: ErrorCode, wait: Option<u64>) -> Error {
    Error::Api {
        status,
        code,
        message: "no".into(),
        retry_after: wait.map(Duration::from_secs),
    }
}

impl Fake {
    fn new(channels: &[ChannelId]) -> Fake {
        let fake = Fake::default();
        fake.state().may = true;
        channels.iter().for_each(|channel| fake.add(*channel));
        fake
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    /// Someone adds the panel to `channel`, again if it was there.
    fn add(&self, channel: ChannelId) {
        let mut state = self.state();
        let rev = state.there.get(&channel).map_or(1, |(rev, _)| rev + 1);
        state.there.insert(channel, (rev, None));
    }

    /// Its new `rev`, and whether it's another page.
    fn take(&self, channel: ChannelId, page: Option<PanelPage>) -> Result<(u64, bool)> {
        let now = Instant::now();
        let mut state = self.state();
        if let Some(e) = state.fails.pop_front() {
            return Err(e);
        }
        if state.away || state.trips_over == Some(channel) {
            state.failed += 1;
            return Err(refused(503, ErrorCode::Unknown, None));
        }
        let last = state.came.iter().rev().find(|(_, c, _)| *c == channel);
        let too_soon = last.is_some_and(|(at, ..)| now - *at < 2 * SECOND);
        let Some((rev, shows)) = state.there.get(&channel).cloned() else {
            return Err(refused(404, ErrorCode::NotFound, None));
        };
        let changed = shows != page;
        state.changes.retain(|at| now - *at < MINUTE);
        if changed && (too_soon || state.changes.len() >= 20) {
            state.too_fast += 1;
            return Err(refused(429, ErrorCode::RateLimited, Some(2)));
        }
        let rev = rev + u64::from(changed);
        if changed {
            state.changes.push_back(now);
        }
        state.there.insert(channel, (rev, page.clone()));
        state.came.push((now, channel, page));
        let minute = state.came.iter().rev();
        if minute.take_while(|(at, ..)| now - *at < MINUTE).count() > 60 {
            state.too_fast += 1;
        }
        Ok((rev, changed))
    }

    fn shows(&self, channel: ChannelId) -> Option<PanelPage> {
        self.state().there[&channel].1.clone()
    }

    fn came(&self) -> usize {
        self.state().came.len()
    }
}

impl Server for Fake {
    async fn takes_panels(&self) -> Result<May> {
        Ok(match self.state().may {
            true => May::Yes(Newer::default()),
            false => May::NoScope,
        })
    }

    async fn panels(&self) -> Result<Vec<BotPanelDto>> {
        let mut state = self.state();
        state.asked += 1;
        let places = state.there.iter().map(|(channel, (rev, _))| BotPanelDto {
            channel_id: *channel,
            panel_id: "scores".into(),
            state: PanelState::Shown,
            rev: *rev,
        });
        Ok(places.collect())
    }

    async fn set(&self, channel: ChannelId, _: &str, page: PanelPage) -> Result<SetPanelResponse> {
        sleep(Duration::from_millis(20)).await;
        let problems = page.problems();
        if !problems.is_empty() {
            return Err(Error::Page(problems));
        }
        let (rev, changed) = self.take(channel, Some(page))?;
        Ok(SetPanelResponse {
            rev,
            changed,
            mended: Vec::new(),
        })
    }

    async fn clear(&self, channel: ChannelId, _: &str) -> Result<u64> {
        self.take(channel, None).map(|(rev, _)| rev)
    }
}

/// A bot with one panel, whose page is what [`Self::set`] was given last.
struct Kept {
    panel: Panel,
    page: Arc<Mutex<Option<PanelPage>>>,
    drawn: Arc<AtomicU32>,
    bell: Arc<Bell>,
    task: JoinHandle<()>,
}

impl Drop for Kept {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Kept {
    fn set(&self, page: Option<PanelPage>) {
        *self.page.lock().unwrap() = page;
        self.panel.changed_everywhere();
    }
}

fn says(text: &str) -> PanelPage {
    PanelPage::new().text(text)
}

fn keep(server: &Fake, first: PanelPage) -> Kept {
    let page = Arc::new(Mutex::new(Some(first)));
    let drawn = Arc::new(AtomicU32::new(0));
    let (now, count) = (Arc::clone(&page), Arc::clone(&drawn));
    let panel = Panel::new("scores", move |_, _| {
        count.fetch_add(1, Ordering::Relaxed);
        let page = now.lock().unwrap().clone();
        async { Ok(page) }
    });
    let (bell, task) = run(server, &panel);
    Kept {
        panel,
        page,
        drawn,
        bell,
        task,
    }
}

fn run(server: &Fake, panel: &Panel) -> (Arc<Bell>, JoinHandle<()>) {
    let bell = Arc::<Bell>::default();
    panel.belongs_to(&bell);
    let token = BotToken::new("yapp_b_test-token").unwrap();
    let client = Client::new("http://127.0.0.1:7171", token).unwrap();
    let (server, panels, rung) = (server.clone(), [panel.clone()], Arc::clone(&bell));
    let task =
        tokio::spawn(
            async move { match Keeper::new(&panels, &rung, &client, &server).run().await {} },
        );
    (bell, task)
}

#[tokio::test(start_paused = true)]
async fn a_page_goes_wherever_the_panel_is_and_again_only_when_it_changed() {
    let (here, there) = (ChannelId::new(), ChannelId::new());
    let server = Fake::new(&[here, there]);
    let kept = keep(&server, says("one"));
    sleep(SECOND).await;
    assert_eq!(server.shows(here), Some(says("one")));
    assert_eq!(server.shows(there), Some(says("one")));

    kept.panel.changed(here);
    sleep(MINUTE).await;
    assert_eq!(server.came(), 2, "the same page isn't sent again");

    *kept.page.lock().unwrap() = Some(says("two"));
    kept.panel.changed(here);
    sleep(3 * SECOND).await;
    assert_eq!(server.shows(here), Some(says("two")));
    assert_eq!(server.shows(there), Some(says("one")), "nobody said so");

    kept.set(None);
    sleep(3 * SECOND).await;
    assert_eq!(server.shows(here), None, "taken back");
}

#[tokio::test(start_paused = true)]
async fn however_often_it_changes_its_never_too_fast_and_the_last_page_arrives() {
    let channels: Vec<ChannelId> = (0..8).map(|_| ChannelId::new()).collect();
    let server = Fake::new(&channels);
    let kept = keep(&server, says("0"));
    for n in 1..=600 {
        sleep(SECOND / 2).await;
        kept.set(Some(says(&n.to_string())));
    }
    sleep(2 * MINUTE).await;
    assert_eq!(server.state().too_fast, 0);
    assert!(server.came() > 80, "{} came", server.came());
    for channel in channels {
        assert_eq!(server.shows(channel), Some(says("600")));
    }
}

#[tokio::test(start_paused = true)]
async fn a_page_that_holds_for_a_time_is_sent_again_before_its_over() {
    let here = ChannelId::new();
    let server = Fake::new(&[here]);
    let _kept = keep(&server, says("one").fresh_for(10 * MINUTE));
    sleep(30 * MINUTE).await;
    let state = server.state();
    let gaps = state.came.windows(2).map(|two| two[1].0 - two[0].0);
    assert!(gaps.clone().all(|gap| gap <= 6 * MINUTE), "{gaps:?}");
    assert!((5..=8).contains(&state.came.len()));
}

#[tokio::test(start_paused = true)]
async fn a_page_with_problems_stays_here_and_the_last_good_one_there() {
    let here = ChannelId::new();
    let server = Fake::new(&[here]);
    let kept = keep(&server, says("good").fresh_for(MINUTE));
    sleep(SECOND).await;
    kept.set(Some(says("")));
    sleep(10 * MINUTE).await;
    kept.panel.changed(here);
    sleep(10 * MINUTE).await;
    assert_eq!(kept.drawn.load(Ordering::Relaxed), 3, "when it's told to");
    assert_eq!(server.shows(here), Some(says("good").fresh_for(MINUTE)));
    kept.set(Some(says("better")));
    sleep(3 * SECOND).await;
    assert_eq!(server.shows(here), Some(says("better")));
}

#[tokio::test(start_paused = true)]
async fn a_panel_added_later_or_again_gets_its_page() {
    let (here, later) = (ChannelId::new(), ChannelId::new());
    let server = Fake::new(&[here]);
    let kept = keep(&server, says("one"));
    sleep(5 * SECOND).await;
    server.add(here);
    server.add(later);
    assert_eq!(server.shows(here), None);
    kept.bell.moved();
    sleep(5 * SECOND).await;
    assert_eq!(server.shows(here), Some(says("one")));
    assert_eq!(server.shows(later), Some(says("one")));

    // The event is lost: it's found out all the same.
    server.add(here);
    sleep(11 * MINUTE).await;
    assert_eq!(server.shows(here), Some(says("one")));
}

#[tokio::test(start_paused = true)]
async fn a_bot_that_may_have_no_panels_goes_on_without() {
    let here = ChannelId::new();
    let server = Fake::new(&[here]);
    server.state().may = false;
    let kept = keep(&server, says("one"));
    sleep(5 * MINUTE).await;
    assert_eq!(server.state().asked, 0);
    assert_eq!(server.came(), 0);
    // An admin says yes, and someone adds the panel.
    server.state().may = true;
    kept.bell.moved();
    sleep(SECOND).await;
    assert_eq!(server.shows(here), Some(says("one")));
}

#[tokio::test(start_paused = true)]
async fn what_goes_wrong_is_tried_again() {
    let here = ChannelId::new();
    let server = Fake::new(&[here]);
    server.state().fails = VecDeque::from([
        Error::Network("nobody there".into()),
        refused(429, ErrorCode::RateLimited, Some(40)),
        refused(500, ErrorCode::Internal, None),
    ]);
    let _kept = keep(&server, says("one"));
    sleep(65 * SECOND).await;
    assert_eq!(server.shows(here), None, "it waits as long as it's told");
    sleep(2 * MINUTE).await;
    assert_eq!(server.shows(here), Some(says("one")));
}

#[tokio::test(start_paused = true)]
async fn a_page_that_panics_or_never_ends_stops_no_other() {
    let (panics, hangs, fine) = (ChannelId::new(), ChannelId::new(), ChannelId::new());
    let server = Fake::new(&[panics, hangs, fine]);
    let tries = Arc::new(AtomicU32::new(0));
    let tried = Arc::clone(&tries);
    let panel = Panel::new("scores", move |_, channel| {
        let tries = Arc::clone(&tried);
        async move {
            if channel == hangs {
                std::future::pending::<()>().await;
            }
            assert!(
                channel != panics || tries.fetch_add(1, Ordering::Relaxed) > 0,
                "the first time, it panics"
            );
            Ok(says("one"))
        }
    });
    let (_bell, task) = run(&server, &panel);
    sleep(2 * MINUTE).await;
    assert_eq!(server.shows(fine), Some(says("one")));
    assert_eq!(server.shows(panics), Some(says("one")));
    assert_eq!(server.shows(hangs), None);
    task.abort();
}

#[tokio::test(start_paused = true)]
async fn a_panel_can_be_drawn_every_so_often() {
    let here = ChannelId::new();
    let server = Fake::new(&[here]);
    let drawn = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&drawn);
    let panel = Panel::new("scores", move |_, _| {
        let n = count.fetch_add(1, Ordering::Relaxed);
        async move { Ok(says(&(n / 2).to_string())) }
    });
    let panel = panel.every(MINUTE);
    let (_bell, task) = run(&server, &panel);
    sleep(9 * MINUTE + 30 * SECOND).await;
    task.abort();
    assert_eq!(drawn.load(Ordering::Relaxed), 10);
    assert_eq!(server.came(), 5, "only what's new");
}

/// Whoever waited longest is next, and nothing is drawn that couldn't be sent.
#[tokio::test(start_paused = true)]
async fn a_busy_channel_leaves_the_others_their_turn() {
    let mut channels: Vec<ChannelId> = (0..30).map(|_| ChannelId::new()).collect();
    channels.sort_unstable();
    let busy = channels[0];
    let server = Fake::new(&channels);
    let drawn = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&drawn);
    let start = Instant::now();
    let panel = Panel::new("scores", move |_, channel| {
        count.fetch_add(1, Ordering::Relaxed);
        let second = start.elapsed().as_secs();
        // Always another page in one, and in the others once a minute.
        let page = if channel == busy { second } else { second / 60 };
        async move { Ok(says(&page.to_string())) }
    });
    let panel = panel.every(3 * SECOND);
    let (_bell, task) = run(&server, &panel);
    sleep(10 * MINUTE).await;
    task.abort();
    let state = server.state();
    assert_eq!(state.too_fast, 0);
    let last = |of: ChannelId| {
        state
            .came
            .iter()
            .rev()
            .find(|(_, c, _)| *c == of)
            .unwrap()
            .0
    };
    let oldest = channels.iter().map(|c| last(*c)).min().unwrap();
    let waited = Instant::now() - oldest;
    assert!(waited < 4 * MINUTE, "one waits for {waited:?}");
    let drawn = usize::try_from(drawn.load(Ordering::Relaxed)).unwrap();
    assert!(
        drawn < 60 * 30 + state.came.len(),
        "{drawn} drawn for {}",
        state.came.len()
    );
}

/// What the server has from before the bot started again isn't new to it.
#[tokio::test(start_paused = true)]
async fn after_a_restart_many_channels_are_soon_looked_through() {
    let channels: Vec<ChannelId> = (0..200).map(|_| ChannelId::new()).collect();
    let server = Fake::new(&channels);
    for (rev, page) in server.state().there.values_mut() {
        (*rev, *page) = (7, Some(says("one")));
    }
    let _kept = keep(&server, says("one"));
    sleep(5 * MINUTE).await;
    assert_eq!(server.came(), 200);
    assert_eq!(server.state().too_fast, 0);
}

#[tokio::test(start_paused = true)]
async fn one_that_hangs_holds_up_nobody_and_is_tried_less_and_less() {
    let mut channels = [ChannelId::new(), ChannelId::new()];
    channels.sort_unstable();
    let [hangs, _] = channels;
    let server = Fake::new(&channels);
    let tries = Arc::new(AtomicU32::new(0));
    let (tried, second) = (Arc::clone(&tries), Instant::now());
    let panel = Panel::new("scores", move |_, channel| {
        let tries = Arc::clone(&tried);
        async move {
            if channel == hangs {
                tries.fetch_add(1, Ordering::Relaxed);
                std::future::pending::<()>().await;
            }
            Ok(says(&second.elapsed().as_secs().to_string()))
        }
    });
    let (_bell, task) = run(&server, &panel);
    for _ in 0..60 {
        panel.changed_everywhere();
        sleep(MINUTE).await;
    }
    task.abort();
    let came = &server.state().came;
    let first = came[0].0 - second;
    assert!(first < SECOND, "{first:?}");
    let gaps = came.windows(2).map(|two| two[1].0 - two[0].0);
    assert!(gaps.max().unwrap() < MINUTE + 5 * SECOND);
    let tries = tries.load(Ordering::Relaxed);
    assert!((8..=13).contains(&tries), "{tries}");
}

#[tokio::test(start_paused = true)]
async fn a_panel_taken_away_and_added_again_is_back_in_a_minute() {
    let here = ChannelId::new();
    let server = Fake::new(&[here]);
    let kept = keep(&server, says("one"));
    sleep(5 * SECOND).await;
    // Both events are lost.
    let (rev, _) = server.state().there.remove(&here).unwrap();
    kept.set(Some(says("two")));
    sleep(5 * SECOND).await;
    server.state().there.insert(here, (rev + 1, None));
    sleep(65 * SECOND).await;
    assert_eq!(server.shows(here), Some(says("two")));
}

/// With a clock that goes on by itself, unlike in the others here.
#[tokio::test]
async fn in_real_time_a_page_is_there_at_once() {
    let channels: Vec<ChannelId> = (0..10).map(|_| ChannelId::new()).collect();
    let server = Fake::new(&channels);
    let _kept = keep(&server, says("one"));
    sleep(SECOND).await;
    assert_eq!(server.came(), 10);
}

/// Which page `draw` makes, and how long it takes: asked for by how many were begun before.
fn drawn_in_turn(
    id: &str,
    draw: impl Fn(u32) -> (Duration, PanelPage) + Send + Sync + 'static,
) -> Panel {
    let begun = AtomicU32::new(0);
    Panel::new(id, move |_, _| {
        let (takes, page) = draw(begun.fetch_add(1, Ordering::Relaxed));
        async move {
            sleep(takes).await;
            Ok(page)
        }
    })
}

/// These are about what happens in the middle of a draw.
#[tokio::test(start_paused = true)]
async fn a_change_while_a_bad_page_is_drawn_isnt_forgotten() {
    let here = ChannelId::new();
    let server = Fake::new(&[here]);
    // Bad by the server's rules alone, which may be stricter.
    server.state().fails.push_back(Error::Page(Vec::new()));
    let panel = drawn_in_turn("scores", |n| (SECOND, says(&format!("page {n}"))));
    let (_bell, task) = run(&server, &panel);
    sleep(SECOND / 2).await;
    panel.changed(here);
    sleep(10 * SECOND).await;
    task.abort();
    assert_eq!(server.shows(here), Some(says("page 1")));
}

#[tokio::test(start_paused = true)]
async fn a_panel_added_again_during_a_draw_ends_with_the_newer_page() {
    let here = ChannelId::new();
    let server = Fake::new(&[here]);
    let panel = drawn_in_turn("scores", |n| match n {
        0 => (10 * SECOND, says("old")),
        _ => (SECOND, says("new")),
    });
    let (bell, task) = run(&server, &panel);
    sleep(SECOND).await;
    let (rev, _) = server.state().there.remove(&here).unwrap();
    bell.moved();
    sleep(SECOND).await;
    server.state().there.insert(here, (rev + 1, None));
    bell.moved();
    sleep(MINUTE).await;
    task.abort();
    let came: Vec<_> = server
        .state()
        .came
        .iter()
        .map(|(.., p)| p.clone())
        .collect();
    assert_eq!(came, [Some(says("new"))]);
}

/// The part of a panel before its `async` runs as much as the rest.
#[tokio::test(start_paused = true)]
async fn a_panel_that_panics_at_once_takes_nothing_with_it() {
    let (bad, fine) = (ChannelId::new(), ChannelId::new());
    let server = Fake::new(&[bad, fine]);
    let panel = Panel::new("scores", move |_, channel| {
        assert!(channel != bad, "this one is broken");
        async { Ok(says("fine")) }
    });
    let (_bell, task) = run(&server, &panel);
    sleep(5 * SECOND).await;
    assert_eq!(server.shows(fine), Some(says("fine")));
    assert!(!task.is_finished());
    task.abort();
}

/// The server is away for five minutes, and everything changes meanwhile.
#[tokio::test(start_paused = true)]
async fn after_an_outage_the_pages_are_there_as_soon_as_the_server_is() {
    for connects in [true, false] {
        let channels: Vec<ChannelId> = (0..8).map(|_| ChannelId::new()).collect();
        let server = Fake::new(&channels);
        let kept = keep(&server, says("before"));
        sleep(5 * SECOND).await;
        server.state().away = true;
        for n in 0..30 {
            kept.set(Some(says(&format!("then {n}"))));
            sleep(10 * SECOND).await;
        }
        let tried = server.state().failed;
        assert!(tried < 60, "it isn't asked all the time: {tried}");
        server.state().away = false;
        let soon = if connects {
            kept.bell.connected();
            3 * SECOND
        } else {
            20 * SECOND
        };
        sleep(soon).await;
        for channel in &channels {
            assert_eq!(server.shows(*channel), Some(says("then 29")), "{connects}");
        }
    }
}

/// The same with pages made from what the bot keeps on the server: then it's the drawing
/// that fails.
#[tokio::test(start_paused = true)]
async fn after_an_outage_pages_drawn_from_the_server_are_there_as_soon() {
    for (connects, soon) in [(true, 3 * SECOND), (false, 32 * SECOND)] {
        let channels: Vec<ChannelId> = (0..8).map(|_| ChannelId::new()).collect();
        let server = Fake::new(&channels);
        let kept = Arc::new(AtomicU32::new(0));
        let (reads, stored) = (server.clone(), Arc::clone(&kept));
        let panel = Panel::new("scores", move |_, _| {
            let page = match reads.state().away {
                true => Err(Error::Network("nobody there".into())),
                false => Ok(says(&stored.load(Ordering::Relaxed).to_string())),
            };
            async move { page }
        });
        let (bell, task) = run(&server, &panel);
        sleep(5 * SECOND).await;
        server.state().away = true;
        for n in 1..=60 {
            kept.store(n, Ordering::Relaxed);
            panel.changed_everywhere();
            sleep(10 * SECOND).await;
        }
        server.state().away = false;
        if connects {
            bell.connected();
        }
        sleep(soon).await;
        for channel in &channels {
            assert_eq!(server.shows(*channel), Some(says("60")), "{connects}");
        }
        task.abort();
    }
}

/// A page that was asking the server for something when the bot was connected again: that
/// it failed is from before.
#[tokio::test(start_paused = true)]
async fn a_draw_that_fails_from_before_the_bot_was_back_is_done_again_at_once() {
    let channel = ChannelId::new();
    let server = Fake::new(&[channel]);
    let reads = server.clone();
    let panel = Panel::new("scores", move |_, _| {
        let away = reads.state().away;
        async move {
            if away {
                sleep(4 * SECOND).await;
                return Err(Error::Network("nobody there".into()));
            }
            Ok(says("Here"))
        }
    });
    server.state().away = true;
    let (bell, task) = run(&server, &panel);
    sleep(2 * SECOND).await;
    server.state().away = false;
    bell.connected();
    sleep(5 * SECOND).await;
    assert_eq!(server.shows(channel), Some(says("Here")));
    task.abort();
}

/// One page the server trips over each time, at once, beside others that take a moment to
/// draw: they get through, and it's tried less and less.
#[tokio::test(start_paused = true)]
async fn a_page_the_server_fails_at_holds_up_nobody_for_long() {
    let mut channels: Vec<ChannelId> = (0..6).map(|_| ChannelId::new()).collect();
    channels.sort_unstable();
    let bad = channels[0];
    let server = Fake::new(&channels);
    server.state().trips_over = Some(bad);
    let start = Instant::now();
    let panel = Panel::new("scores", move |_, channel| async move {
        if channel != bad {
            sleep(SECOND / 5).await;
        }
        let minutes = start.elapsed().as_secs() / 60;
        Ok(says(&minutes.to_string()))
    });
    let (_bell, task) = run(&server, &panel.every(20 * SECOND));
    sleep(MINUTE + 50 * SECOND).await;
    for channel in &channels[1..] {
        assert_eq!(server.shows(*channel), Some(says("1")));
    }
    sleep(58 * MINUTE).await;
    task.abort();
    let state = server.state();
    assert!(state.failed <= 14, "it failed {} times", state.failed);
    // Whoever changes every minute is never a minute late because of it.
    for channel in &channels[1..] {
        let came = state.came.iter().filter(|(_, c, _)| c == channel);
        assert!(came.count() >= 59);
    }
}

/// The server tripped over a page once, and the bot is busy ever since with pages that stay
/// as they are: it still gets its turn.
#[tokio::test(start_paused = true)]
async fn a_page_the_server_failed_at_once_gets_its_turn_from_a_busy_bot() {
    let mut channels: Vec<ChannelId> = (0..16).map(|_| ChannelId::new()).collect();
    channels.sort_unstable();
    let tripped = channels[0];
    let server = Fake::new(&channels);
    let now = Arc::new(AtomicU32::new(0));
    let version = Arc::clone(&now);
    let panel = Panel::new("scores", move |_, channel| {
        let page = match channel == tripped {
            true => says(&version.load(Ordering::Relaxed).to_string()),
            false => says("As ever"),
        };
        async move {
            sleep(2 * SECOND).await;
            Ok(page)
        }
    });
    let panel = panel.every(5 * SECOND);
    let (_bell, task) = run(&server, &panel);
    sleep(MINUTE).await;
    assert_eq!(server.shows(tripped), Some(says("0")));
    now.store(1, Ordering::Relaxed);
    server.state().trips_over = Some(tripped);
    sleep(20 * SECOND).await;
    server.state().trips_over = None;
    sleep(MINUTE + 10 * SECOND).await;
    assert_eq!(server.shows(tripped), Some(says("1")));
    task.abort();
}

/// Pages up for renewal that are other ones by now need a turn among the new ones, and
/// have the one they had.
#[tokio::test(start_paused = true)]
async fn a_renewed_page_that_changed_keeps_its_turn() {
    let mut channels: Vec<ChannelId> = (0..60).map(|_| ChannelId::new()).collect();
    channels.sort_unstable();
    let renewed = channels[30];
    let server = Fake::new(&channels);
    let start = Instant::now();
    let panel = Panel::new("scores", move |_, channel| {
        let page = says(&start.elapsed().as_secs().to_string());
        let holds = if channel >= renewed { 1 } else { 60 };
        async move { Ok(page.fresh_for(holds * MINUTE)) }
    });
    let (_bell, task) = run(&server, &panel.every(5 * SECOND));
    sleep(60 * MINUTE).await;
    task.abort();
    let state = server.state();
    let waits = channels.iter().map(|of| {
        let came = state.came.iter().filter(|(_, c, _)| c == of);
        let came: Vec<Instant> = came.map(|(at, ..)| *at).collect();
        came.windows(2).map(|two| two[1] - two[0]).max().unwrap()
    });
    let longest = waits.max().unwrap();
    assert!(longest < 5 * MINUTE, "one waited {longest:?} for its turn");
}
