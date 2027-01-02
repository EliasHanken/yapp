//! Screen shares through YAPP's server and a real LiveKit (M2b slices 2 and 4): alice
//! shares generated frames (a [`TestPattern`], nothing on screen is read) while both
//! keep talking.
//!
//! - Bob receives nothing of it, not a byte of video, until he watches; then frames at
//!   the size sent, decoded on macOS into the `CVPixelBuffer`s GPUI draws, while the
//!   voice carries on. Unwatched and watched again at once, it comes back every time.
//!   The share ends cleanly when the "window" closes.
//! - Frames arrive at about the rate sent, and follow the window as it is resized.
//! - Starting and stopping ten times in a row leaves nothing behind: no track in the
//!   room, no capture thread, no task, no watch.
//! - Who opens a share that stands still sees it at once, and nothing of it is sent again once
//!   nobody watches.
//!
//! The same over a bad network: tests/share_impaired.rs. Skipped unless a LiveKit is
//! running; see tests/calls.rs's header. The tests here run one at a time, so that one
//! share's encoding doesn't slow another's frames.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::share_bench::Page;
use crate::support;

use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use support::{Stack, eventually, heard_eventually, livekit, within};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{
    Picture, ScreenShare, ShareFrame, ShareStop, ShareTarget, ShareVideo,
};
use yapp_domain::{ChannelId, UserId};
use yapp_media_livekit::capture::{FrameSize, TestPattern};
use yapp_protocol::share::ShareKind;

const fn size(width: u32, height: u32) -> FrameSize {
    FrameSize { width, height }
}

/// What `c` shows `user` sharing in `lounge`.
fn shown(c: &ClientHandle, lounge: ChannelId, user: UserId) -> Option<Option<ShareKind>> {
    c.voice_in(lounge)
        .into_iter()
        .find(|s| s.user_id == user)?
        .sharing
        .map(|s| s.kind)
}

/// The video `c` receives of `user`'s share, as last measured.
fn received(c: &ClientHandle, user: UserId) -> Option<ShareVideo> {
    let stats = c.call_stats()?;
    stats
        .shares
        .iter()
        .find(|s| s.user == user)
        .map(|s| s.video)
}

/// The next frame of `user`'s share to reach `c` within the usual wait.
async fn next_frame(c: &ClientHandle, user: UserId) -> Option<ShareFrame> {
    let mut frame = None;
    eventually(|| {
        frame = c.share_frame(user);
        let got = frame.is_some();
        async move { got }
    })
    .await;
    frame
}

/// Frames of `user`'s share that reach `c` over `wait`.
async fn frames_over(c: &ClientHandle, user: UserId, wait: Duration) -> u32 {
    let mut taken = 0;
    let until = tokio::time::Instant::now() + wait;
    while tokio::time::Instant::now() < until {
        if c.share_frame(user).is_some() {
            taken += 1;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    taken
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_reaches_only_those_who_watch_it_and_ends_when_its_window_closes(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    let stack = Stack::start(pool, &lk).await;
    let pattern = TestPattern::new(size(1280, 720), 30);
    let a = stack
        .sign_in_sharing("alice", 440.0, Arc::new(pattern.clone()))
        .await;
    let b = stack.sign_in("bob", 660.0).await;
    let lounge = stack.everyone_joins(&a, &[&a, &b]).await;
    let (alice, bob) = (&a.client, &b.client);

    // The room subscribes to nothing by itself now: voice must still be heard.
    let hears = |p: &support::Person, who, hz| p.ear.hears_tone(who, hz);
    assert!(
        heard_eventually(|| async { hears(&b, a.id, 440.0) }).await,
        "bob hears alice"
    );
    assert!(
        heard_eventually(|| async { hears(&a, b.id, 660.0) }).await,
        "alice hears bob"
    );

    alice
        .share_screen(ShareTarget::Window(1))
        .await
        .expect("alice shares");
    let window = Some(Some(ShareKind::Window));
    assert!(
        eventually(|| async { shown(bob, lounge, a.id) == window }).await,
        "bob sees alice share"
    );
    assert_eq!(
        frames_over(bob, a.id, Duration::from_secs(2)).await,
        0,
        "nothing reaches bob until he watches"
    );
    // Not a byte of it: while alice's stats show her sending, bob's show no share.
    let sends = || async {
        alice
            .call_stats()
            .and_then(|s| s.share_sent)
            .and_then(|v| v.bitrate)
            .is_some_and(|b| b > 0)
    };
    assert!(
        eventually(sends).await,
        "alice sends: {:?}",
        alice.call_stats()
    );
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(received(bob, a.id), None, "bob receives no video");

    bob.watch_share(a.id);
    let mut first = None;
    let arrived = eventually(|| {
        let frame = bob.share_frame(a.id);
        let got = frame.is_some();
        if got {
            first = frame;
        }
        async move { got }
    })
    .await;
    assert!(arrived, "bob's first frame of alice's share");
    let first = first.unwrap();
    assert_eq!((first.width, first.height), (1280, 720), "at the size sent");
    if cfg!(target_os = "macos") {
        assert!(
            matches!(first.picture, Picture::Native(_)),
            "decoded on the GPU and handed on without a copy"
        );
        #[cfg(target_os = "macos")]
        assert!(yapp_media_livekit::pixel_buffer(&first).is_some());
    }
    let watched = frames_over(bob, a.id, Duration::from_secs(2)).await;
    eprintln!("bob took {watched} frames in 2 s of a 30 fps share");
    assert!(watched > 5, "frames keep coming: {watched}");
    assert!(
        heard_eventually(|| async { hears(&b, a.id, 440.0) }).await,
        "and the voice carries on while sharing"
    );
    let decoding = || async {
        received(bob, a.id)
            .and_then(|v| v.bitrate)
            .is_some_and(|b| b > 0)
    };
    assert!(eventually(decoding).await, "bob's stats show the share");

    bob.unwatch_share(a.id);
    assert!(
        eventually(|| async { received(bob, a.id).is_none() }).await,
        "unwatched: bob's stats show no share"
    );
    // Frames already on their way may still land.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let _ = bob.share_frame(a.id);
    assert_eq!(
        frames_over(bob, a.id, Duration::from_secs(1)).await,
        0,
        "unwatched: no more"
    );

    // Unwatched and watched again at once: it comes back every time. (Unsubscribed and
    // subscribed again at once, it sometimes never did: the media server got both
    // before it acted on the first, so it kept the subscription, while the SDK had
    // dropped its track. Over a lossy network 50 ms apart was enough.) The call acts on
    // each in between: given both at once, it would only see that nothing changed.
    for round in 0..10 {
        bob.unwatch_share(a.id);
        tokio::time::sleep(Duration::ZERO).await;
        bob.watch_share(a.id);
        let _ = bob.share_frame(a.id);
        assert!(
            next_frame(bob, a.id).await.is_some(),
            "round {round}: watched again at once, it comes back: {:?}",
            bob.call_stats()
        );
    }

    // The window closes: alice's share ends by itself, and the server stops showing it.
    pattern.close();
    let closed = || async { alice.screen_share() == ScreenShare::Stopped(ShareStop::SourceClosed) };
    assert!(eventually(closed).await, "alice's share ended");
    assert!(
        eventually(|| async { shown(bob, lounge, a.id).is_none() }).await,
        "bob sees it end"
    );
    stack.shutdown(vec![a, b]).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_share_arrives_at_its_size_and_rate_and_follows_its_window_as_it_is_resized(
    pool: PgPool,
) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    let stack = Stack::start(pool, &lk).await;
    let pattern = TestPattern::new(size(1280, 720), 30);
    let a = stack
        .sign_in_sharing("alice", 440.0, Arc::new(pattern.clone()))
        .await;
    let b = stack.sign_in("bob", 660.0).await;
    let lounge = stack.everyone_joins(&a, &[&a, &b]).await;
    let (alice, bob) = (&a.client, &b.client);
    alice.share_screen(ShareTarget::Screen(1)).await.unwrap();
    // Watching is for a share you see (the app offers no other).
    assert!(eventually(|| async { shown(bob, lounge, a.id).is_some() }).await);
    bob.watch_share(a.id);
    assert!(next_frame(bob, a.id).await.is_some(), "bob's first frame");

    // Over a few seconds once the encoder has settled: about the 30 a second sent.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let _ = bob.share_frame(a.id);
    let seconds = 4;
    let taken = frames_over(bob, a.id, Duration::from_secs(seconds)).await;
    let rate = f64::from(taken) / seconds as f64;
    eprintln!(
        "{rate:.1} frames a second reached bob; sent: {:?}; received: {:?}",
        alice.call_stats().and_then(|s| s.share_sent),
        received(bob, a.id)
    );
    // Not 30: a loaded CI machine encodes in software, and a frame replaced before it
    // is taken counts once.
    assert!(rate >= 20.0, "about 30 frames a second: {rate:.1}");

    // Resized as a window is: smaller, then another shape, then larger than the share
    // (scaled down to fit it, as a real capture's frames are).
    for (to, seen) in [
        (size(960, 540), size(960, 540)),
        (size(800, 600), size(800, 600)),
        (size(2560, 1440), size(1280, 720)),
    ] {
        pattern.resize(to);
        let follows = within(Duration::from_secs(10), || async {
            bob.share_frame(a.id)
                .is_some_and(|f| (f.width, f.height) == (seen.width, seen.height))
        })
        .await;
        assert!(follows, "resized to {to:?}: bob sees {seen:?}");
        let taken = frames_over(bob, a.id, Duration::from_secs(1)).await;
        assert!(taken >= 10, "and frames keep coming at {seen:?}: {taken}");
        eprintln!("resized to {to:?}: {taken} frames in 1 s at {seen:?}");
    }
    assert!(
        heard_eventually(|| async { b.ear.hears_tone(a.id, 440.0) }).await,
        "bob still hears alice"
    );
    stack.shutdown(vec![a, b]).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn starting_and_stopping_a_share_ten_times_leaves_nothing_behind(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    let stack = Stack::start(pool, &lk).await;
    let pattern = TestPattern::new(size(640, 360), 15);
    let a = stack
        .sign_in_sharing("alice", 440.0, Arc::new(pattern.clone()))
        .await;
    let b = stack.sign_in("bob", 660.0).await;
    let lounge = stack.everyone_joins(&a, &[&a, &b]).await;
    let (alice, bob) = (&a.client, &b.client);
    let room = lounge.to_string();
    let tasks = || {
        tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
    };

    // One round first: whatever a first share sets up for good (the video codec's
    // factories, the peer connection's video parts) is there before counting.
    let mut alive = Vec::new();
    for round in 0..11 {
        alice.share_screen(ShareTarget::Screen(1)).await.unwrap();
        assert!(
            eventually(|| async { shown(bob, lounge, a.id).is_some() }).await,
            "round {round}: bob sees alice share"
        );
        bob.watch_share(a.id);
        assert!(
            next_frame(bob, a.id).await.is_some(),
            "round {round}: bob's first frame"
        );
        alice.stop_screen_share().await;
        assert_eq!(alice.screen_share(), ScreenShare::Stopped(ShareStop::You));
        let not_sending = || async { alice.call_stats().is_some_and(|s| s.share_sent.is_none()) };
        assert!(
            eventually(not_sending).await,
            "round {round}: alice's stats show no share: {:?}",
            alice.call_stats()
        );
        assert!(
            eventually(|| async { shown(bob, lounge, a.id).is_none() }).await,
            "round {round}: bob sees it end"
        );
        assert!(
            eventually(|| async { bob.watched_shares().is_empty() }).await,
            "round {round}: bob's watch ended with the share"
        );
        assert!(
            eventually(|| async { received(bob, a.id).is_none() }).await,
            "round {round}: bob's stats show no share: {:?}",
            bob.call_stats()
        );
        // What ends with a share (capture, reader, publication tasks) has ended.
        tokio::time::sleep(Duration::from_secs(1)).await;
        alive.push(tasks());
    }
    eprintln!("tasks alive after each round: {alive:?}");

    let published = stack.media.published(&room).await.unwrap();
    let mut sources: Vec<&str> = published.iter().map(|(_, s)| s.as_str()).collect();
    sources.sort_unstable();
    assert_eq!(
        sources,
        ["MICROPHONE", "MICROPHONE"],
        "only the voices are left in the room: {published:?}"
    );
    assert_eq!(pattern.painting(), 0, "no capture thread left");
    assert_eq!(
        frames_over(bob, a.id, Duration::from_secs(1)).await,
        0,
        "no frames"
    );
    let (first, last) = (alive[0], alive[alive.len() - 1]);
    assert!(
        last <= first,
        "no task left behind by ten shares: {first} after the first, {last} after the last"
    );
    assert!(
        heard_eventually(|| async { b.ear.hears_tone(a.id, 440.0) }).await,
        "and the call carries on"
    );
    stack.shutdown(vec![a, b]).await;
}

/// macOS hands over no picture of a screen that stands still, so the last one is sent again: or
/// who opens the share later would see nothing until something in it changes.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn who_opens_a_share_that_stands_still_sees_it_at_once(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    let stack = Stack::start(pool, &lk).await;
    let page = Arc::new(Page::new(size(1280, 720)));
    let a = stack.sign_in_sharing("alice", 440.0, page).await;
    let b = stack.sign_in("bob", 660.0).await;
    let lounge = stack.everyone_joins(&a, &[&a, &b]).await;
    (a.client.share_screen(ShareTarget::Screen(1)).await).expect("alice shares");
    let shares = || async { shown(&b.client, lounge, a.id).is_some() };
    assert!(eventually(shares).await, "bob sees alice share");

    // None before the first.
    let sent = || {
        let stats = a.client.call_stats()?;
        stats.share_sent.map(|share| share.frames)
    };
    for _ in 0..2 {
        // Until the media server has what nobody watches paused.
        let mut before = None;
        let paused = || {
            let (now, was) = (Some(sent()), before);
            before = now;
            async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                now == was
            }
        };
        assert!(
            eventually(paused).await,
            "nothing is sent while nobody watches"
        );
        b.client.watch_share(a.id);
        assert!(next_frame(&b.client, a.id).await.is_some(), "the page");
        assert!(frames_over(&b.client, a.id, Duration::from_secs(1)).await > 0);
        assert!(sent().is_some(), "counted, so that none sent can be told");
        b.client.unwatch_share(a.id);
    }
    a.client.stop_screen_share().await;
    stack.shutdown(vec![a, b]).await;
}
