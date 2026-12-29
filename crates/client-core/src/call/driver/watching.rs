//! Telling the server which screens you watch, before their pictures are received, so that
//! everyone in the call can see it (`voice.company.v1`). Like your own share's
//! ([`Announcer`]), it's compared with what the server says of you and told again where they
//! differ: after the server started anew, or once you're back.

use std::collections::{HashMap, HashSet};
use std::future::poll_fn;
use std::sync::Arc;
use std::task::Poll;

use time::OffsetDateTime;
use tokio::time::Instant;
use yapp_domain::ChannelId;
use yapp_protocol::company::WatchRequest;
use yapp_protocol::http::VoiceStateDto;

use super::{Announcer, Answer, BoxFuture, Outcome, answer_of, company};
use crate::call::ShareId;
use crate::call::share::Watching;
use crate::engine::Shared;

/// What the server is told of the shares in one stay in a call ([`crate::voice::Voices::stay`]):
/// it forgets that with your seat, so in the next it's told anew, also in the same room.
#[derive(Default)]
pub(super) struct Telling {
    stay: u64,
    shares: HashMap<ShareId, Told>,
}

/// What it's told of the shares someone has on in one [`ShareSlot`], one after the other.
#[derive(Default)]
struct Told {
    announcer: Announcer<bool>,
    /// What is on its way: about the share that began then.
    sending: Option<(Option<OffsetDateTime>, BoxFuture<'static, Answer>)>,
    /// The share it was last asked to name you for, by when that began.
    asked: Option<OffsetDateTime>,
    /// The share it accepted you for, likewise.
    accepted: Option<OffsetDateTime>,
}

impl Telling {
    /// Say what differs between the shares you `watch` and what the server says you do, in
    /// `room` with `people` in it, in this `stay`.
    pub(super) fn follow(
        &mut self,
        sh: &Arc<Shared>,
        (room, stay): (Option<ChannelId>, u64),
        people: &[VoiceStateDto],
        watch: &Watching,
    ) {
        // It ends with your seat, and the server knows.
        if self.stay != stay || !sh.calls.company.server_has() {
            self.stay = stay;
            self.shares.clear();
        }
        let Some(room) = room.filter(|_| sh.calls.company.server_has()) else {
            return;
        };
        let shared = |of: ShareId| {
            let seat = people.iter().find(|seat| seat.user_id == of.user)?;
            Some(seat.share(of.slot)?.since)
        };
        // Also those the server names you for and you don't watch.
        let mut shares: HashSet<ShareId> =
            watch.keys().chain(self.shares.keys()).copied().collect();
        shares.extend(people.iter().flat_map(|seat| ShareId::both(seat.user_id)));
        for of in shares {
            let want = watch.contains_key(&of);
            let named = company::watchers(sh, of).map(|names| names.contains(&sh.user.id));
            let since = shared(of);
            // Someone still on the way back after a restart has no share there to watch yet.
            let server = named.filter(|_| !want || since.is_some());
            if !want && server != Some(true) && !self.shares.contains_key(&of) {
                continue;
            }
            let told = self.shares.entry(of).or_default();
            // Named for what wasn't asked in this stay, you aren't yet for this.
            let asked = told.asked.is_some() && told.asked == since;
            let server = server.map(|named| named && (asked || !want));
            if let Some(want) = told.announcer.next(want, server, Instant::now()) {
                let sh = sh.clone();
                let req = WatchRequest {
                    channel_id: room,
                    user_id: of.user,
                    second: of.slot.is_second(),
                };
                let say = async move {
                    answer_of(match want {
                        true => sh.api.watch_share(&req).await,
                        false => sh.api.unwatch_share(&req).await,
                    })
                };
                told.asked = since.filter(|_| want);
                told.sending = Some((told.asked, Box::pin(say)));
            }
            match want {
                // It says so itself, though its answer may have been lost.
                true if server == Some(true) && told.sending.is_none() => told.accepted = since,
                true => {}
                // Opened again, it's told again first.
                false => told.accepted = None,
            }
            if !want && server == Some(false) && told.sending.is_none() {
                self.shares.remove(&of);
            }
        }
    }

    pub(super) fn stay(&self) -> u64 {
        self.stay
    }

    /// Whether the server knows that you watch the share `of` that began at `since`, or can't be
    /// told: only then is it received.
    pub(super) fn may_receive(
        &self,
        sh: &Shared,
        of: ShareId,
        since: Option<OffsetDateTime>,
    ) -> bool {
        let accepted = self.shares.get(&of).and_then(|told| told.accepted);
        !sh.calls.company.server_has() || accepted.is_some() && accepted == since
    }

    /// Wait for the server's next answer, and note it. Returns the share it won't let you watch,
    /// if that's what it said. Dropped, nothing is lost.
    pub(super) async fn answered(&mut self) -> Option<ShareId> {
        let (of, answer) = poll_fn(|cx| {
            for (of, told) in &mut self.shares {
                let Some((_, sending)) = &mut told.sending else {
                    continue;
                };
                if let Poll::Ready(answer) = sending.as_mut().poll(cx) {
                    return Poll::Ready((*of, answer));
                }
            }
            Poll::Pending
        })
        .await;
        let told = self.shares.get_mut(&of)?;
        let (since, _) = told.sending.take()?;
        if answer == Answer::Done {
            told.accepted = since;
        }
        let outcome = told.announcer.answered(answer, Instant::now());
        matches!(outcome, Outcome::Stop(_)).then_some(of)
    }

    /// When there may be something to say without anything else changing.
    pub(super) fn wake_at(&self) -> Option<Instant> {
        let each = self.shares.values().map(|told| told.announcer.wake_at());
        each.flatten().min()
    }
}
