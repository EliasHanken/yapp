//! One call at a time over all servers and accounts that are open in this app, and the
//! microphone, speakers, camera and screen with it (#1248, slice 3). Every client of the app
//! has the same [`OneCall`] ([`crate::ClientConfig::one_call`]); one without it has its own,
//! and is alone with its calls as before.
//!
//! **Only your press gives a client the call**: joining a room, starting a call, answering one.
//! Nothing a server says does, so a ring, a move, a seat given late or taken back after a
//! restart, or a pass can't get a call going beside yours, or end it. Who has the call is told
//! by which client it is, never by an id, as those are the servers' to choose.
//!
//! **The other call ends first, as if you'd left it.** Its client hangs up and tells its own
//! server that you left, and only then is the next server asked for a seat. So neither sees
//! more than someone leaving, or joining. What the next server answers, and when, doesn't
//! matter to the call you had: it's over by your press.
//!
//! **Muted in one, you're muted in the next**, however it comes to that: after a server that
//! refused you, a join given up or overtaken, a call that a server ended, or signing out of the
//! one you were muted on. Only your own unmute ends it.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use tokio::sync::OwnedMutexGuard;

use super::quiet::Quiet;
use crate::client::ConnectionState;
use crate::engine::Shared;
use crate::error::ClientError;
use crate::voice;

/// How long the next join waits for the last call to hang up. It gives up by itself before that;
/// past it the join goes on, and its call still doesn't begin while the line is taken.
const HUNG_UP_WITHIN: Duration = Duration::from_secs(3);

/// See the [module](self).
#[derive(Clone, Default)]
pub struct OneCall(Arc<Inner>);

#[derive(Default)]
struct Inner {
    latest: Mutex<Latest>,
    /// Held by a call from before it opens anything until it has hung up.
    line: Arc<tokio::sync::Mutex<()>>,
    /// How quiet the app keeps the call, whichever client has it.
    quiet: Quiet,
}

#[derive(Default)]
struct Latest {
    /// The client you last joined a call with. It stays so once that's over: another client only
    /// gets its turn by a press of its own.
    with: Weak<Shared>,
    /// You were muted in the client before, and haven't come in muted here yet, nor unmuted.
    muted: bool,
}

/// The line, for as long as this is kept.
pub(super) struct Line(#[allow(dead_code)] OwnedMutexGuard<()>);

impl fmt::Debug for OneCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OneCall")
    }
}

impl OneCall {
    fn latest(&self) -> MutexGuard<'_, Latest> {
        // Each change is a few plain stores: nothing a panic could leave halfway.
        self.0.latest.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `sh` is the client you last joined a call with.
    pub(crate) fn is_with(&self, sh: &Shared) -> bool {
        // A client that's gone keeps its address until nobody points to it.
        std::ptr::eq(self.latest().with.as_ptr(), sh)
    }

    /// The client you last joined a call with, if it's still there.
    pub(super) fn whose(&self) -> Option<Arc<Shared>> {
        self.latest().with.upgrade()
    }

    pub(crate) fn quiet(&self) -> &Quiet {
        &self.0.quiet
    }

    /// You pressed Join in `sh`: a call in another client ends, and has let go of the microphone
    /// once this is done. Muted or deafened there, you come in muted ([`Self::comes_muted`]).
    ///
    /// Refused, with nothing ended, while `sh` is offline: it couldn't join.
    pub(crate) async fn take(&self, sh: &Arc<Shared>) -> Result<(), ClientError> {
        let before = {
            let mut latest = self.latest();
            if std::ptr::eq(latest.with.as_ptr(), Arc::as_ptr(sh)) {
                return Ok(());
            }
            let before = latest.with.upgrade();
            let online = *sh.state.borrow() == ConnectionState::Online;
            if !online && before.as_deref().is_some_and(in_a_call) {
                return Err(ClientError::Network("not connected".into()));
            }
            latest.muted |= before.as_deref().is_some_and(is_muted);
            latest.with = Arc::downgrade(sh);
            before
        };
        if let Some(before) = before {
            leave(&before);
        }
        // Also a client that's gone may still be hanging up.
        if tokio::time::timeout(HUNG_UP_WITHIN, self.0.line.lock())
            .await
            .is_err()
        {
            tracing::warn!("the call before is still hanging up");
        }
        Ok(())
    }

    /// Whether the join that begins now is to be muted, as you were in another client.
    pub(crate) fn comes_muted(&self) -> bool {
        self.latest().muted
    }

    /// You're in a room with `sh`: from here on, its own mute says whether you're muted.
    pub(crate) fn came_in(&self, sh: &Shared) {
        let mut latest = self.latest();
        if std::ptr::eq(latest.with.as_ptr(), sh) && is_muted(sh) {
            latest.muted = false;
        }
    }

    /// You unmuted, in whichever client.
    pub(crate) fn unmuted(&self) {
        self.latest().muted = false;
    }

    /// `sh` closes, and its mute would go with it.
    pub(crate) fn closes(&self, sh: &Shared) {
        let mut latest = self.latest();
        if std::ptr::eq(latest.with.as_ptr(), sh) {
            latest.muted |= is_muted(sh);
        }
    }

    /// The line, for a call of `sh`, once the last one is off it. `None` unless it's the client you
    /// last joined with.
    pub(super) async fn line(&self, sh: &Shared) -> Option<Line> {
        if !self.is_with(sh) {
            return None;
        }
        let line = self.0.line.clone().lock_owned().await;
        self.is_with(sh).then_some(Line(line))
    }
}

/// Your choice there, which stays after a call.
fn is_muted(sh: &Shared) -> bool {
    let choice = sh.voice.choice();
    choice.self_mute || choice.self_deaf
}

/// In a room, or on the way into one.
fn in_a_call(sh: &Shared) -> bool {
    sh.voice.here().or(sh.voice.joining()).is_some()
}

/// Leaves `sh`'s call, if it has one, as [`crate::ClientHandle::leave_voice`] does: its own server
/// is told by itself, however long that takes.
fn leave(sh: &Arc<Shared>) {
    if !in_a_call(sh) {
        return;
    }
    // Its key goes to the call you're joining from now on, so letting go of it isn't heard here.
    // Were it still down, the next press wouldn't count, and the whole room would hear you.
    sh.calls.aside_key.let_go();
    voice::leave_here(sh);
    let sh = sh.clone();
    crate::spawning::spawn(async move {
        let _turn = sh.voice.turn().lock().await;
        if in_a_call(&sh) {
            // You've joined here again since, and that came first: it's not to be undone.
            return;
        }
        if let Err(e) = voice::tell_left_now(&sh).await {
            tracing::warn!(error = %e, "couldn't tell the server that you left for another call");
        }
    });
}

#[cfg(test)]
mod tests {
    use futures_util::FutureExt;
    use url::Url;
    use yapp_domain::{ChannelId, UserId};

    use super::*;
    use crate::ClientHandle;

    /// Two clients of one app, for the same person's id.
    fn two(dir: &std::path::Path) -> (OneCall, [ClientHandle; 2]) {
        // Nobody listens there.
        two_at("http://127.0.0.1:9", dir)
    }

    fn two_at(origin: &str, dir: &std::path::Path) -> (OneCall, [ClientHandle; 2]) {
        let (one_call, ida) = (OneCall::default(), UserId::new());
        let clients = ["a", "b"].map(|name| {
            let origin = Url::parse(origin).unwrap();
            let c = ClientHandle::without_tasks(&dir.join(name), ida, origin).unwrap();
            c.shared.calls.share_one_call(one_call.clone());
            c
        });
        (one_call, clients)
    }

    #[tokio::test]
    async fn the_line_is_for_the_client_you_last_joined_with() {
        let dir = tempfile::tempdir().unwrap();
        let (one, [a, b]) = two(dir.path());
        let (a, b) = (&a.shared, &b.shared);
        assert!(one.line(a).await.is_none(), "nobody has joined yet");
        one.take(a).await.unwrap();
        assert!(one.line(b).await.is_none());
        assert!(one.line(a).await.is_some());
        one.take(b).await.unwrap();
        assert!(one.line(a).await.is_none());
        assert!(one.line(b).await.is_some());
    }

    /// Its mute would go with it.
    #[tokio::test]
    async fn a_mute_outlives_signing_out_of_the_one_you_were_muted_in() {
        let dir = tempfile::tempdir().unwrap();
        let (one, [a, b]) = two(dir.path());
        one.take(&a.shared).await.unwrap();
        a.set_self_mute(true).await.unwrap();
        a.logout().await.unwrap();
        assert!(one.whose().is_none(), "it's gone");
        one.take(&b.shared).await.unwrap();
        assert!(one.comes_muted());
        b.set_self_deaf(false).await.unwrap();
        assert!(one.comes_muted(), "that opens no microphone");
        b.set_self_mute(false).await.unwrap();
        assert!(!one.comes_muted());
    }

    /// Else the next press of it there would be no news, and wouldn't shut the room out.
    #[tokio::test]
    async fn the_side_talk_key_is_up_in_the_client_you_left() {
        let dir = tempfile::tempdir().unwrap();
        let (one, [a, b]) = two(dir.path());
        b.shared.state.send_replace(ConnectionState::Online);
        one.take(&a.shared).await.unwrap();
        a.shared.voice.begin_join(ChannelId::new());
        a.hold_aside(true);
        assert!(a.shared.calls.aside_key.now().is_down());

        one.take(&b.shared).await.unwrap();
        assert!(!a.shared.calls.aside_key.now().is_down());
    }

    /// You go over and straight back, and the word that you left is slower than that: told now, it
    /// would end the seat you have since.
    #[tokio::test]
    async fn leaving_isnt_told_once_youre_back() {
        let dir = tempfile::tempdir().unwrap();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        let (one, [a, b]) = two_at(&origin, dir.path());
        b.shared.state.send_replace(ConnectionState::Online);
        one.take(&a.shared).await.unwrap();
        a.shared.voice.begin_join(ChannelId::new());
        let turn = a.shared.voice.turn().lock().await;
        one.take(&b.shared).await.unwrap();
        // What's to tell it waits for its turn by now, behind the next join.
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        a.shared.voice.begin_join(ChannelId::new());
        drop(turn);

        let _next = a.shared.voice.turn().lock().await;
        let asked = server.accept().map(|(_, from)| from);
        assert!(asked.is_err(), "the server was told");
    }

    /// However long that takes: nothing of the next call opens before.
    #[tokio::test(start_paused = true)]
    async fn the_next_call_gets_the_line_once_the_last_is_off_it() {
        let dir = tempfile::tempdir().unwrap();
        let (one, [a, b]) = two(dir.path());
        one.take(&a.shared).await.unwrap();
        let of_a = one.line(&a.shared).await.unwrap();

        one.take(&b.shared).await.unwrap();
        let mut of_b = std::pin::pin!(one.line(&b.shared));
        assert!(of_b.as_mut().now_or_never().is_none(), "still taken");
        drop(of_a);
        assert!(of_b.await.is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn who_waited_for_the_line_and_isnt_wanted_any_more_doesnt_get_it() {
        let dir = tempfile::tempdir().unwrap();
        let (one, [a, b]) = two(dir.path());
        one.take(&a.shared).await.unwrap();
        let of_a = one.line(&a.shared).await.unwrap();
        one.take(&b.shared).await.unwrap();
        let mut of_b = std::pin::pin!(one.line(&b.shared));
        assert!(of_b.as_mut().now_or_never().is_none());
        one.take(&a.shared).await.unwrap();
        drop(of_a);
        assert!(of_b.await.is_none());
    }
}
