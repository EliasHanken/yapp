//! Sending a picture straight from memory (quick capture,
//! docs/plans/2026-12-22-quick-capture.md). It's held on this device first, and only then
//! uploaded: one taken back in that time never reached the server. Nothing is written to
//! disk before the upload, so quitting during the hold drops it (unlike held text, which
//! waits in the outbox).

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use tokio::sync::Notify;
use yapp_domain::{ChannelId, UserId};

use crate::client::{ClientHandle, SendOptions, checked_body};
use crate::error::Result;

/// Where a picture goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureTo {
    /// A channel or conversation.
    Channel(ChannelId),
    /// The conversation with this person, opened (or begun) once the hold ends.
    Person(UserId),
}

/// A picture to send, whole in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// The file name others see.
    pub name: String,
    /// The encoded file, such as a PNG.
    pub bytes: Vec<u8>,
}

/// How sending a picture ended, when nothing went wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureSent {
    /// It's in this channel or conversation.
    In(ChannelId),
    /// Taken back during its hold: nothing left this device.
    TakenBack,
}

const HELD: u8 = 0;
const GOING: u8 = 1;
const TAKEN_BACK: u8 = 2;

/// Takes back a picture while it's held. Clones share one hold.
#[derive(Debug, Clone, Default)]
pub struct PictureHold(Arc<Hold>);

#[derive(Debug, Default)]
struct Hold {
    state: AtomicU8,
    changed: Notify,
}

impl PictureHold {
    /// Take it back: `true` if it was still held, and then it never leaves this device.
    /// `false` once it's on its way.
    pub fn take_back(&self) -> bool {
        let done = self.settle(TAKEN_BACK);
        if done {
            self.0.changed.notify_one();
        }
        done
    }

    /// End the hold as `state`; whoever is first decides.
    fn settle(&self, state: u8) -> bool {
        self.0
            .state
            .compare_exchange(HELD, state, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// Wait out `hold`: `true` when it's time to go, `false` when it was taken back.
    async fn wait(&self, hold: Duration) -> bool {
        tokio::select! {
            () = tokio::time::sleep(hold) => {}
            () = self.0.changed.notified() => {}
        }
        self.settle(GOING)
    }
}

impl ClientHandle {
    /// Hold `picture` for `hold`, then upload it and send it to `to` with `text` (which
    /// may be blank), unless `undo` takes it back first. Needs a connection when the hold
    /// ends: it isn't queued, so a picture never sends itself hours later. On an error
    /// nothing was sent, and the caller still has the picture.
    pub async fn send_picture(
        &self,
        to: PictureTo,
        picture: &Picture,
        text: &str,
        hold: Duration,
        undo: &PictureHold,
    ) -> Result<PictureSent> {
        // A caption that can't go is said before the wait, not after it.
        if !text.trim().is_empty() {
            checked_body(text, &[])?;
        }
        self.check_upload_size(picture.bytes.len() as u64)?;
        if !undo.wait(hold).await {
            return Ok(PictureSent::TakenBack);
        }
        let channel = match to {
            PictureTo::Channel(channel) => channel,
            PictureTo::Person(person) => self.open_direct(&[person]).await?,
        };
        let uploaded = self
            .upload_bytes(channel, &picture.name, picture.bytes.clone())
            .await?;
        self.send_with(channel, text, vec![uploaded], SendOptions::default())
            .await?;
        Ok(PictureSent::In(channel))
    }

    /// The channels and conversations you wrote in last, newest first, at most `limit`,
    /// as far as this device holds your messages.
    pub fn last_written_in(&self, limit: usize) -> Result<Vec<ChannelId>> {
        self.shared
            .cache
            .last_written_in(self.shared.user.id, limit)
    }

    /// Tests only: the connection is `state` now, for views over an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_connection(&self, state: crate::client::ConnectionState) {
        self.shared.set_state(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(3600);

    #[tokio::test(start_paused = true)]
    async fn a_hold_ends_by_itself_and_then_it_is_too_late_to_take_back() {
        let hold = PictureHold::default();
        assert!(hold.wait(Duration::from_secs(5)).await);
        assert!(!hold.take_back());
    }

    #[tokio::test(start_paused = true)]
    async fn taking_it_back_ends_the_wait_at_once() {
        let hold = PictureHold::default();
        let other = hold.clone();
        let began = tokio::time::Instant::now();
        let waiting = tokio::spawn(async move { other.wait(LONG).await });
        tokio::task::yield_now().await;
        assert!(hold.take_back());
        assert!(!waiting.await.unwrap());
        assert!(began.elapsed() < LONG);
        assert!(!hold.take_back(), "only once");
    }

    #[tokio::test(start_paused = true)]
    async fn taken_back_before_the_wait_began_it_never_goes() {
        let hold = PictureHold::default();
        assert!(hold.take_back());
        assert!(!hold.wait(Duration::ZERO).await);
    }
}
