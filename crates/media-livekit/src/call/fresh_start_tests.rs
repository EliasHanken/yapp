//! A connection that takes nothing new any more, through a real LiveKit; skipped unless one
//! is running (tests/calls.rs's header says how).
//!
//! The SDK gets there by a race too rare to wait for. Here the server's answer to one offer
//! gets lost on the way, by a [`Relay`] in between, which comes to the same: what's sent
//! already goes on, as that doesn't pass through here, and nothing new is ever offered.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use yapp_client_core::call::MicrophoneState;
use yapp_domain::ChannelId;

use super::microphone_tests::{Heard, heard_through};
use super::reconnect_tests::{T, Video, livekit, pass};
use super::*;
use crate::taking_out::take_out;

/// How a message from the server begins that answers an offer: field 2 of LiveKit's
/// `SignalResponse`.
const ANSWER: u8 = 0x12;

/// Between a call and the server's signalling, a WebSocket without TLS.
struct Relay {
    url: String,
    /// The next answer isn't passed on.
    lose: Arc<AtomicBool>,
}

impl Relay {
    /// To the LiveKit under test, if there is one.
    async fn start() -> Option<Relay> {
        let there = livekit()?;
        let server = pass(&there, ChannelId::new(), &[]).url;
        let server = server.trim_start_matches("ws://").to_owned();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let lose = Arc::<AtomicBool>::default();
        tokio::spawn(relay(listener, server, lose.clone()));
        Some(Relay { url, lose })
    }

    /// Have the connection take nothing new from the next offer on.
    fn jam(&self) {
        self.lose.store(true, Ordering::SeqCst);
    }
}

async fn relay(listener: TcpListener, server: String, lose: Arc<AtomicBool>) {
    while let Ok((call, _)) = listener.accept().await {
        let server = TcpStream::connect(&server).await.unwrap();
        let (mut from_call, to_call) = call.into_split();
        let (from_server, mut to_server) = server.into_split();
        let lose = lose.clone();
        tokio::spawn(async move { tokio::io::copy(&mut from_call, &mut to_server).await });
        tokio::spawn(async move { pass_on(from_server, to_call, &lose).await });
    }
}

/// Frame by frame, after the handshake's reply; the server's aren't masked.
async fn pass_on(
    mut from: OwnedReadHalf,
    mut to: OwnedWriteHalf,
    lose: &AtomicBool,
) -> std::io::Result<()> {
    let mut reply = Vec::new();
    while !reply.ends_with(b"\r\n\r\n") {
        reply.push(from.read_u8().await?);
    }
    to.write_all(&reply).await?;
    if !reply.starts_with(b"HTTP/1.1 101") {
        tokio::io::copy(&mut from, &mut to).await?;
        return Ok(());
    }
    loop {
        let mut frame = vec![from.read_u8().await?, from.read_u8().await?];
        let more = match frame[1] {
            126 => 2,
            127 => 8,
            _ => 0,
        };
        let mut long = [0; 8];
        from.read_exact(&mut long[8 - more..]).await?;
        frame.extend(&long[8 - more..]);
        let length = match more {
            0 => usize::from(frame[1]),
            _ => u64::from_be_bytes(long) as usize,
        };
        let mut message = vec![0; length];
        from.read_exact(&mut message).await?;
        let answers = message.first() == Some(&ANSWER);
        if answers && lose.swap(false, Ordering::SeqCst) {
            continue;
        }
        to.write_all(&frame).await?;
        to.write_all(&message).await?;
    }
}

impl Heard {
    /// The connection takes nothing new any more, and your microphone is out of the room.
    async fn jams_without_the_microphone(&self, relay: &Relay) {
        relay.jam();
        for sid in self.you.sids(TrackSource::Microphone) {
            take_out(&self.you.call.room.local_participant(), &sid).await;
        }
        self.you.call.bring_microphone_back();
    }

    /// What has been said so far.
    fn said(&mut self) -> Vec<CallEvent> {
        std::iter::from_fn(|| self.you.heard.try_recv().ok()).collect()
    }
}

/// A call that has been heard, and what its signalling goes through.
async fn through_a_relay() -> Option<(Heard, Relay)> {
    let relay = Relay::start().await?;
    let heard = heard_through(Some(&relay.url)).await?;
    Some((heard, relay))
}

fn reconnects(said: &[CallEvent]) -> usize {
    let of_it = |said: &&CallEvent| **said == CallEvent::Reconnecting;
    said.iter().filter(of_it).count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_microphone_a_stuck_connection_doesnt_send_is_heard_again() {
    let Some((mut heard, relay)) = through_a_relay().await else {
        return;
    };
    heard.jams_without_the_microphone(&relay).await;
    let (back, jammed) = (
        CallEvent::Microphone(MicrophoneState::InTheCall),
        Instant::now(),
    );
    let mut said = Vec::new();
    while !said.contains(&back) && jammed.elapsed() < T {
        tokio::time::sleep(Duration::from_millis(50)).await;
        said.extend(heard.said());
    }
    let missing = CallEvent::Microphone(MicrophoneState::GettingBack);
    assert!(said.contains(&missing) && said.contains(&back), "{said:?}");
    assert!(heard.comes_through().await);
    said.extend(heard.said());
    assert_eq!(reconnects(&said), 1);
    heard.over().await;
}

/// Nobody misses it while it's muted, and a reconnect is a gap in what you hear.
#[tokio::test(flavor = "multi_thread")]
async fn a_stuck_connection_is_left_alone_while_youre_muted() {
    let Some((mut heard, relay)) = through_a_relay().await else {
        return;
    };
    heard.send(false);
    heard.jams_without_the_microphone(&relay).await;
    // Longer than it takes to find out, and to try the other way first.
    tokio::time::sleep(Duration::from_secs(9)).await;
    assert_eq!(reconnects(&heard.said()), 0);

    heard.send(true);
    assert!(heard.comes_through().await);
    assert_eq!(reconnects(&heard.said()), 1);
    heard.over().await;
}

/// The queue is the connection's, so everything new in it is stuck.
#[tokio::test(flavor = "multi_thread")]
async fn a_camera_and_a_share_in_a_stuck_connection_come_with_the_new_one() {
    let Some((heard, relay)) = through_a_relay().await else {
        return;
    };
    heard.jams_without_the_microphone(&relay).await;
    for video in [Video::Camera, Video::Share] {
        video.start(&heard.you.call).await;
        assert!(!heard.you.carried(video.name()).await, "stuck: {video:?}");
    }
    for video in [Video::Camera, Video::Share] {
        assert!(
            heard.you.comes_to_carry(video.name(), true).await,
            "{video:?}"
        );
    }
    assert!(heard.comes_through().await);
    heard.over().await;
}
