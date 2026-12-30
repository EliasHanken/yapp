//! Telling the server whose sound you listen to, before any of it is received, so that
//! everyone in the call can see it (`voice.listen.v1`). One thing is said at a time and then
//! compared with what the server shows ([`Announcer`]), so requests that cross can't leave
//! it wrong.

use std::sync::Arc;

use tokio::time::Instant;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::company::{ListenRequest, OnlySoundDto};

use super::{Announcer, Answer, BoxFuture, Outcome, answer_of, company};
use crate::call::announce::Claimed;
use crate::call::listening::Listening;
use crate::engine::Shared;

/// Whose sound the server is told you listen to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Listens(Option<UserId>);

impl Claimed for Listens {
    fn is_on(self) -> bool {
        self.0.is_some()
    }
}

/// What the server is told of it, in one stay in a call, as of the shares you watch
/// ([`super::watching::Telling`]).
#[derive(Default)]
pub(super) struct TellingListening {
    stay: u64,
    announcer: Announcer<Listens>,
    /// The sound it was last asked to name you for.
    asked: Option<Listening>,
    /// What is on its way: that you listen to this, or to nothing.
    sending: Option<(Option<Listening>, BoxFuture<'static, Answer>)>,
    /// The sound it accepted you for.
    accepted: Option<Listening>,
}

impl TellingListening {
    /// Say in `room`, in this `stay`, that you listen to what you `want`, where the server shows
    /// otherwise.
    pub(super) fn follow(
        &mut self,
        sh: &Arc<Shared>,
        (room, stay): (Option<ChannelId>, u64),
        want: Option<Listening>,
    ) {
        // It ends with your seat, and the server knows.
        if self.stay != stay || !sh.calls.company.server_has_sounds() {
            *self = TellingListening {
                stay,
                ..Default::default()
            };
        }
        let Some(channel_id) = room.filter(|_| sh.calls.company.server_has_sounds()) else {
            return;
        };
        let me = sh.user.id;
        let sounds = company::sounds(sh);
        // Someone still on the way back after a restart has none there to listen to yet.
        let there =
            |sounds: &Vec<OnlySoundDto>| want.is_none_or(|to| sounds.iter().any(|s| to.is(s)));
        let server = sounds.filter(there).map(|sounds| {
            let heard = sounds.iter().find(|s| s.listeners.contains(&me));
            // Named for what wasn't asked in this stay, you aren't yet for this.
            let counts = want.is_none() || self.asked == want;
            Listens(heard.filter(|_| counts).map(|sound| sound.user_id))
        });
        let claim = Listens(want.map(|to| to.user));
        if let Some(Listens(user)) = self.announcer.next(claim, server, Instant::now()) {
            let sh = sh.clone();
            let say = async move {
                answer_of(match user {
                    Some(user_id) => {
                        let req = ListenRequest {
                            channel_id,
                            user_id,
                        };
                        sh.api.listen(&req).await
                    }
                    None => sh.api.stop_listening(channel_id).await,
                })
            };
            self.asked = want;
            self.sending = Some((want, Box::pin(say)));
        }
        if server == Some(claim) && self.sending.is_none() {
            // It says so itself, though its answer may have been lost.
            self.accepted = want;
        } else if self.accepted != want {
            self.accepted = None;
        }
    }

    /// Whether the server knows that you listen to `to`: only then is it received.
    pub(super) fn may_receive(&self, to: Listening) -> bool {
        self.accepted == Some(to)
    }

    /// Wait for the server's next answer, and note it. Returns what it won't let you listen
    /// to, if that's what it said. Dropped, nothing is lost.
    pub(super) async fn answered(&mut self) -> Option<Listening> {
        let answer = match &mut self.sending {
            Some((_, sending)) => sending.as_mut().await,
            None => std::future::pending().await,
        };
        let (to, _) = self.sending.take()?;
        if answer == Answer::Done {
            self.accepted = to;
        }
        match self.announcer.answered(answer, Instant::now()) {
            Outcome::Stop(_) => to,
            Outcome::Fine => None,
        }
    }

    /// When there may be something to say without anything else changing.
    pub(super) fn wake_at(&self) -> Option<Instant> {
        self.announcer.wake_at()
    }
}
