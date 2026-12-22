//! Your microphone through a full reconnect, as someone else in the call hears it: in
//! the state you last chose, and never sent while you're muted. Against a real LiveKit;
//! skipped unless one is running (tests/calls.rs's header says how).

use std::time::Duration;

use yapp_client_core::call::NoiseSuppression;
use yapp_domain::ChannelId;

use super::reconnect_tests::{Placed, T, Turn, placed_in, turn};
use super::*;
use crate::{Headless, Pace};

/// As quiet as a muted microphone sounds: a tone's loudest sample is 8000.
const SILENT: u16 = 200;

/// Longer than what was said before takes to arrive and play out.
const ON_ITS_WAY: Duration = Duration::from_millis(700);

/// You, saying a steady tone, and someone listening to it.
struct Heard {
    _turn: Turn,
    you: Placed,
    listener: Placed,
    /// When the listener last heard you.
    last: Arc<Mutex<Option<Instant>>>,
}

async fn heard() -> Option<Heard> {
    let turn = turn().await;
    let channel = ChannelId::new();
    let last = Arc::new(Mutex::new(None));
    let hear = {
        let last = last.clone();
        move |_: &str, samples: &[i16]| {
            if samples.iter().any(|s| s.unsigned_abs() > SILENT) {
                *last.lock().unwrap() = Some(Instant::now());
            }
        }
    };
    let listening = Headless {
        say: Arc::new(|_, samples| samples.fill(0)),
        hear: Some(Arc::new(hear)),
        pace: Pace::default(),
    };
    let speaking = Headless {
        say: Headless::tone(440.0),
        hear: None,
        pace: Pace::default(),
    };
    let listener = placed_in(channel, listening).await?;
    let you = placed_in(channel, speaking).await?;
    let heard = Heard {
        _turn: turn,
        you,
        listener,
        last,
    };
    assert!(heard.comes_through().await, "heard to begin with");
    Some(heard)
}

impl Heard {
    fn send(&self, send: bool) {
        self.you.call.apply(CallControls {
            send,
            deafened: false,
            noise_suppression: NoiseSuppression::Off,
            even_voices: false,
        });
    }

    /// Whether you're heard soon, by something said from now on.
    async fn comes_through(&self) -> bool {
        tokio::time::sleep(ON_ITS_WAY).await;
        let from = Instant::now();
        while from.elapsed() < T {
            if self.last.lock().unwrap().is_some_and(|at| at > from) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    /// Whether nothing you say from now on is heard, for `long`.
    async fn silent_for(&self, long: Duration) -> bool {
        tokio::time::sleep(ON_ITS_WAY).await;
        let from = Instant::now();
        tokio::time::sleep(long).await;
        !self.last.lock().unwrap().is_some_and(|at| at > from)
    }

    /// Past the end of a reconnect under way.
    async fn reconnected(&mut self) {
        let over = |heard| matches!(heard, CallEvent::Reconnected).then_some(());
        self.you.hears(over).await;
    }

    async fn over(self) {
        Box::new(self.you.call).hang_up().await;
        Box::new(self.listener.call).hang_up().await;
    }
}

const A_WHILE: Duration = Duration::from_secs(2);

#[tokio::test(flavor = "multi_thread")]
async fn muting_after_a_full_reconnect_silences_you() {
    let Some(mut heard) = heard().await else {
        return;
    };
    heard.you.reconnect_in_full().await;
    heard.reconnected().await;
    assert!(heard.comes_through().await, "heard again");

    heard.send(false);
    assert!(heard.silent_for(A_WHILE).await, "heard while muted");
    heard.send(true);
    assert!(heard.comes_through().await, "heard once unmuted");
    heard.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unmuting_after_a_full_reconnect_lets_you_be_heard() {
    let Some(mut heard) = heard().await else {
        return;
    };
    heard.send(false);
    heard.you.reconnect_in_full().await;
    heard.reconnected().await;
    assert!(heard.silent_for(A_WHILE).await, "still muted");

    heard.send(true);
    assert!(heard.comes_through().await, "unmuted, and not heard");
    heard.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mute_pressed_during_a_full_reconnect_holds() {
    let Some(mut heard) = heard().await else {
        return;
    };
    heard.you.reconnect_in_full().await;
    heard
        .you
        .wait(|you| you.call.room.connection_state() == ConnectionState::Reconnecting)
        .await;
    heard.send(false);
    heard.reconnected().await;
    assert!(heard.silent_for(A_WHILE).await, "heard while muted");
    heard.over().await;
}
