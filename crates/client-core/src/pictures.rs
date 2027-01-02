//! Sending a picture straight from memory (quick capture,
//! docs/plans/2026-12-22-quick-capture.md). It's held on this device first, and only then
//! uploaded and posted: one taken back in that time never reached the server. Nothing is
//! written to disk before the upload, so quitting during the hold drops it (unlike held
//! text, which waits in the outbox).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use yapp_domain::{ChannelId, ClientMessageId, UserId};
use yapp_protocol::http::{GifChange, PostMessageRequest};

use crate::api::{ApiError, Upload};
use crate::cache::Before;
use crate::client::{ClientHandle, checked_body};
use crate::error::{ClientError, Result};

/// Where a picture goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureTo {
    /// A channel or conversation.
    Channel(ChannelId),
    /// The conversation with this person, opened (or begun) once the hold ends.
    Person(UserId),
}

/// A picture to send, whole in memory.
pub struct Picture {
    /// The file name others see.
    pub name: String,
    /// The encoded file, such as a PNG.
    pub bytes: Vec<u8>,
    /// The key of its message in each channel it was posted to, so posting it there again
    /// after an answer that never came can't make two.
    keys: Mutex<HashMap<ChannelId, ClientMessageId>>,
}

impl std::fmt::Debug for Picture {
    // Never the bytes: they are what was on somebody's screen.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}, {} bytes)", self.name, self.bytes.len())
    }
}

impl Picture {
    pub fn new(name: String, bytes: Vec<u8>) -> Self {
        Picture {
            name,
            bytes,
            keys: Mutex::default(),
        }
    }

    fn posted_in(&self, channel: ChannelId) -> bool {
        let keys = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        keys.contains_key(&channel)
    }

    /// Its message's key in `channel`, and whether it was posted there before.
    fn key_in(&self, channel: ChannelId) -> (ClientMessageId, bool) {
        let mut keys = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        let before = keys.contains_key(&channel);
        (
            *keys.entry(channel).or_insert_with(ClientMessageId::new),
            before,
        )
    }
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
    stopped: CancellationToken,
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

    /// Stop it, held or on its way, as when you sign out: `send_picture` returns
    /// [`ClientError::Closed`] at once and does nothing more.
    pub fn stop(&self) {
        self.take_back();
        self.0.stopped.cancel();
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
    /// Hold `picture` for `hold`, then upload it and post it to `to` with `text` (which
    /// may be blank), unless `undo` takes it back first. Returns once the server has it:
    /// it isn't queued, so a picture never sends itself later. On an error the caller
    /// still has the picture, and nothing was sent; only after
    /// [`ClientError::MaybeSent`] it may be there. Sending the same `picture` there again
    /// never makes a second message: one that had arrived gets the new `text`.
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
        self.ensure_not_trying_out()?;
        let sending = async {
            if !undo.wait(hold).await {
                return Ok(PictureSent::TakenBack);
            }
            let channel = match to {
                PictureTo::Channel(channel) => channel,
                PictureTo::Person(person) => self.open_direct(&[person]).await?,
            };
            self.post_picture(channel, picture, text).await
        };
        tokio::select! {
            biased;
            () = undo.0.stopped.cancelled() => Err(ClientError::Closed),
            sent = sending => sent,
        }
    }

    async fn post_picture(
        &self,
        channel: ChannelId,
        picture: &Picture,
        text: &str,
    ) -> Result<PictureSent> {
        let ready = async {
            let uploaded = self
                .upload_bytes(channel, Upload::File(&picture.name), picture.bytes.clone())
                .await?;
            // Text held for Undo Send goes first: a picture isn't queued behind it.
            self.let_holds_go(Before::of(channel, None, false)).await?;
            Ok(uploaded)
        };
        let attachments =
            [ready
                .await
                .map_err(|e: ClientError| match picture.posted_in(channel) {
                    // The server wasn't asked again, so what became of the first try is unknown.
                    true => ClientError::MaybeSent,
                    false => e,
                })?];
        let body = checked_body(text, &attachments)?;
        let (key, before) = picture.key_in(channel);
        let request = PostMessageRequest {
            client_message_id: key,
            body: body.clone(),
            attachment_ids: attachments.iter().map(|a| a.id).collect(),
            reply_to: None,
            gif: None,
            thread_root: None,
            also_in_channel: false,
            poll: None,
            silent: false,
            thread_read_seq: None,
            way: None,
            model: None,
            effort: None,
        };
        // The word filter refuses files, never holds them for a moderator.
        let message = match self.shared.api.post_message(channel, &request).await {
            Ok(message) => message,
            // It had the whole request, or part of it: what it did with it, nobody said.
            Err(ApiError::Transport(_) | ApiError::Status { status: 500.., .. }) => {
                return Err(ClientError::MaybeSent);
            }
            Err(e) => return Err(e.into()),
        };
        self.shared.peace.posted(channel, Instant::now());
        let (id, first_words) = (message.id, message.body.clone());
        // It's there, whatever this device makes of it: the gateway brings it too.
        if let Err(e) = self.apply_sent(message).await {
            tracing::warn!(error = %e, "keeping a sent picture's message failed");
        }
        if before && first_words != body {
            // An earlier try had arrived. If these words don't, that's said as unsure:
            // trying once more is safe, and sets it right.
            self.edit_message_with(channel, id, text, &[], GifChange::Keep)
                .await
                .map_err(|_| ClientError::MaybeSent)?;
        }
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
        let waiting = crate::spawning::spawn(async move { other.wait(LONG).await });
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
