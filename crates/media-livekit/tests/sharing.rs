//! A screen share through a real LiveKit (M2b slice 2): alice shares generated frames
//! (a [`TestPattern`], nothing on screen is read) while both keep talking; bob receives
//! them only once he watches, at the size sent, decoded on macOS into the
//! `CVPixelBuffer`s GPUI draws; and the share ends cleanly when the "window" closes.
//!
//! Skipped unless a LiveKit is running; see tests/calls.rs's header.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use support::{Stack, eventually, heard_eventually, livekit};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{Picture, ScreenShare, ShareStop, ShareTarget};
use yapp_domain::{ChannelId, UserId};
use yapp_media_livekit::capture::{FrameSize, TestPattern};
use yapp_protocol::share::ShareKind;

/// What `c` shows `user` sharing in `lounge`.
fn shown(c: &ClientHandle, lounge: ChannelId, user: UserId) -> Option<Option<ShareKind>> {
    c.voice_in(lounge)
        .into_iter()
        .find(|s| s.user_id == user)?
        .sharing
        .map(|s| s.kind)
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
    let stack = Stack::start(pool, &lk).await;
    let size = FrameSize {
        width: 1280,
        height: 720,
    };
    let pattern = TestPattern::new(size, 30);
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

    bob.unwatch_share(a.id);
    // Frames already on their way may still land.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let _ = bob.share_frame(a.id);
    assert_eq!(
        frames_over(bob, a.id, Duration::from_secs(1)).await,
        0,
        "unwatched: no more"
    );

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
