//! Listening together, through YAPP's server and a real LiveKit
//! (docs/plans/2026-12-26-listen-together.md): alice shares the sound of a drawn program, a
//! tone, without a picture. Bob hears it once he listens and mira, who doesn't, never; also
//! across a restart of our server, and from another program in its place. Neither the server
//! nor the media server takes it for a screen share.
//!
//! Nothing is captured or played. Skipped unless a LiveKit is running; see tests/calls.rs's
//! header.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::panic::Location;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sqlx::PgPool;
use support::{Stack, eventually, livekit, tone::tone_share};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{OnlySound, ProgramSound, ShareStop, ShareVolume};
use yapp_domain::UserId;
use yapp_media_livekit::{Hear, SAMPLE_RATE};

/// The drawn programs' tones (`capture::TestScreens`).
const PLAYER: (u64, f64) = (1, 660.0);
const BROWSER: (u64, f64) = (2, 880.0);

/// What somebody hears of what others share.
#[derive(Default)]
struct Heard {
    last: Option<Instant>,
    /// The last half second.
    recent: Vec<i16>,
    /// All that came in the last [`KEPT`], silence too, and when.
    lately: VecDeque<(Instant, Vec<i16>)>,
}

/// What is kept to say what was heard, and in which pieces that's said.
const KEPT: Duration = Duration::from_secs(4);
const PIECE: Duration = Duration::from_millis(200);

impl Heard {
    fn keep(&mut self, samples: &[i16]) {
        let now = Instant::now();
        self.lately.push_back((now, samples.to_vec()));
        while (self.lately.front()).is_some_and(|(at, _)| now.duration_since(*at) > KEPT) {
            self.lately.pop_front();
        }
    }

    /// What came lately, oldest first: how much, how loud, and how much of it was the tone.
    fn said(&self, hz: f64) -> String {
        let now = Instant::now();
        let silent = self.last.map(|at| now.duration_since(at));
        let share = tone_share(&self.recent, hz);
        let mut said = format!("last sound {silent:?} ago; the last half second {share:.2} tone");
        for n in (1..=KEPT.as_millis() / PIECE.as_millis()).rev() {
            let from = PIECE * u32::try_from(n).unwrap();
            let there = self.lately.iter().filter(|(at, _)| {
                let ago = now.duration_since(*at);
                ago <= from && ago > from.saturating_sub(PIECE)
            });
            let piece: Vec<i16> = there.flat_map(|(_, samples)| samples).copied().collect();
            let loudest = piece.iter().map(|sample| sample.unsigned_abs()).max();
            let quiet = piece.iter().filter(|sample| sample.unsigned_abs() < 2);
            write!(
                said,
                "\n  {from:?} ago: {} ms, loudest {}, {} ms of it nothing, {:.2} tone",
                piece.len() / (SAMPLE_RATE as usize / 1000),
                loudest.unwrap_or(0),
                quiet.count() / (SAMPLE_RATE as usize / 1000),
                tone_share(&piece, hz),
            )
            .unwrap();
        }
        said
    }
}

fn ear() -> (Arc<Mutex<Heard>>, Hear) {
    let ear = Arc::new(Mutex::new(Heard::default()));
    let heard = ear.clone();
    let hear: Hear = Arc::new(move |_, samples| {
        heard.lock().unwrap().keep(samples);
        if samples.iter().all(|sample| sample.unsigned_abs() < 100) {
            return;
        }
        let mut heard = heard.lock().unwrap();
        heard.last = Some(Instant::now());
        heard.recent.extend_from_slice(samples);
        let extra = heard.recent.len().saturating_sub(SAMPLE_RATE as usize / 2);
        heard.recent.drain(..extra);
    });
    (ear, hear)
}

/// Waits until a clean tone is heard, and says what was heard instead if it isn't.
#[track_caller]
fn hears(ear: &Mutex<Heard>, hz: f64) -> impl Future<Output = ()> {
    let asked = Location::caller().line();
    async move {
        if !hears_it(ear, hz).await {
            let said = ear.lock().unwrap().said(hz);
            panic!("line {asked}, no clean tone at {hz} Hz: {said}");
        }
    }
}

async fn hears_it(ear: &Mutex<Heard>, hz: f64) -> bool {
    let from = Instant::now();
    eventually(|| async {
        let heard = ear.lock().unwrap();
        let now = heard.last.is_some_and(|at| at > from);
        now && heard.recent.len() == SAMPLE_RATE as usize / 2 && tone_share(&heard.recent, hz) > 0.9
    })
    .await
}

async fn goes_quiet(ear: &Mutex<Heard>) -> bool {
    let quiet = Duration::from_secs(1);
    let from = Instant::now();
    eventually(|| async {
        let last = ear.lock().unwrap().last;
        from.elapsed() > quiet && last.is_none_or(|at| at.elapsed() > quiet)
    })
    .await
}

fn program((id, _): (u64, f64), name: &str) -> ProgramSound {
    let name = Some(name.to_owned());
    ProgramSound { id, name }
}

/// Who shares only sound and who listens to it, as `app` shows it.
fn shown(app: &ClientHandle) -> Vec<(UserId, Vec<UserId>)> {
    let sounds = app.only_sounds().into_iter();
    sounds
        .map(|sound| (sound.user_id, sound.listeners))
        .collect()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_programs_sound_is_heard_by_those_who_listen_and_nobody_else(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let mut stack = Stack::start(pool, &lk).await;
    let (_, nothing) = ear();
    let (bob_hears, bobs_ear) = ear();
    let (mira_hears, miras_ear) = ear();
    let a = stack.sign_in_listening("alice", nothing).await;
    let b = stack.sign_in_listening("bob", bobs_ear).await;
    let c = stack.sign_in_listening("mira", miras_ear).await;
    stack.everyone_joins(&a, &[&a, &b, &c]).await;
    let (alice, bob, mira) = (&a.client, &b.client, &c.client);

    let here = alice.voice_here().expect("in the call");
    let shared = alice
        .share_only_sound(program(PLAYER, "Player"), here)
        .await;
    assert_eq!(shared, Ok(()));
    let all_see = async |listeners: &[UserId]| {
        let there = vec![(a.id, listeners.to_vec())];
        eventually(|| async { [alice, bob, mira].iter().all(|app| shown(app) == there) }).await
    };
    assert!(all_see(&[]).await);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(bob_hears.lock().unwrap().last.is_none(), "didn't listen");

    bob.set_share_volume(a.id, ShareVolume::FULL);
    bob.listen(a.id);
    hears(&bob_hears, PLAYER.1).await;
    assert!(all_see(&[b.id]).await);
    // The server looks after what is in the room: it leaves this there.
    tokio::time::sleep(Duration::from_secs(5)).await;
    hears(&bob_hears, PLAYER.1).await;

    stack.stop_server().await;
    stack.start_server().await;
    hears(&bob_hears, PLAYER.1).await;
    assert!(all_see(&[b.id]).await, "after a restart");
    hears(&bob_hears, PLAYER.1).await;

    let shared = alice
        .share_only_sound(program(BROWSER, "Browser"), here)
        .await;
    assert_eq!(shared, Ok(()));
    hears(&bob_hears, BROWSER.1).await;

    alice.stop_only_sound();
    assert!(goes_quiet(&bob_hears).await);
    assert!(eventually(|| async { shown(mira).is_empty() }).await);
    assert_eq!(alice.only_sound(), OnlySound::Stopped(ShareStop::You));
    assert!(eventually(|| async { bob.listening_to().is_none() }).await);

    // The next is another, to be listened to anew.
    let shared = alice
        .share_only_sound(program(PLAYER, "Player"), here)
        .await;
    assert_eq!(shared, Ok(()));
    assert!(all_see(&[]).await);
    assert!(goes_quiet(&bob_hears).await);
    assert!(mira_hears.lock().unwrap().last.is_none(), "never listened");
    stack.shutdown(vec![a, b, c]).await;
}
