//! Your own sharing of only a program's sound: the server is told first, and nothing is
//! captured before it agreed (`voice.listen.v1`). After that it's kept in step as a screen
//! share is ([`Announcer`]): told again where it forgot, and told that it's off for as long as
//! it shows one that is. One request at a time: they go over connections of their own, and the
//! server takes them in the order they arrive.

use std::sync::Arc;

use tokio::sync::oneshot;
use tokio::time::Instant;
use yapp_domain::ChannelId;
use yapp_protocol::company::OnlySoundRequest;
use yapp_protocol::http::ErrorCode;

use super::{
    Announcer, Answer, BoxFuture, CallError, CallState, Driver, Live, Outcome, SHARE_START_TIMEOUT,
    ShareError, ShareSoundState, ShareStop, answer_of, company,
};
use crate::api::ApiError;
use crate::call::announce::Refusal;
use crate::call::only_sound::{OnlySound, OnlySoundAsk, OnlySoundNews, ProgramSound, Unheard, set};
use crate::engine::Shared;

type Reply = oneshot::Sender<Result<(), ShareError>>;

/// It, and what the server is told of it.
#[derive(Default)]
pub(super) struct GoingOnlySound {
    yours: Yours,
    /// The call it goes to: the server hears of it for that one alone.
    room: Option<ChannelId>,
    announcer: Announcer<bool>,
    /// What the server is being told.
    sending: Option<(Said, BoxFuture<'static, Answer>)>,
}

#[derive(Default)]
enum Yours {
    #[default]
    Off,
    /// The server is to agree first.
    Asking {
        of: ProgramSound,
        reply: Reply,
        /// It's being asked about this one.
        sent: bool,
    },
    Starting {
        of: ProgramSound,
        reply: Reply,
        done: BoxFuture<'static, Result<(), CallError>>,
        /// What the engine said of that before `done` was heard.
        silenced: bool,
        unheard: Option<Unheard>,
    },
    On,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Said {
    /// May it start?
    Ask,
    /// How it stands.
    Claim,
}

/// What came of it, for [`Driver::only_sound_turn`].
pub(super) enum OnlySoundTurn {
    Answered(Said, Answer),
    Started(Result<(), CallError>),
}

impl GoingOnlySound {
    /// Wait for the server's answer, or for the capture to start. Dropped, nothing is lost.
    pub(super) async fn next(&mut self) -> OnlySoundTurn {
        let sending = &mut self.sending;
        let answered = async {
            match sending {
                Some((said, answer)) => (*said, answer.as_mut().await),
                None => std::future::pending().await,
            }
        };
        let yours = &mut self.yours;
        let started = async {
            match yours {
                Yours::Starting { done, .. } => done.as_mut().await,
                _ => std::future::pending().await,
            }
        };
        tokio::select! {
            (said, answer) = answered => {
                self.sending = None;
                OnlySoundTurn::Answered(said, answer)
            }
            result = started => OnlySoundTurn::Started(result),
        }
    }

    pub(super) fn wake_at(&self) -> Option<Instant> {
        self.announcer.wake_at()
    }

    /// The call it was in is over, and it ended with that, for `why`.
    pub(super) fn call_over(&mut self, sh: &Shared, why: ShareStop) {
        self.end(sh, None, why, ShareError::Stopped);
    }

    /// End it for `why`, if there is one, in the call that is `live`. Whoever waits for it to
    /// start hears `error`.
    fn end(&mut self, sh: &Shared, live: Option<&Live>, why: ShareStop, error: ShareError) {
        let captured = match std::mem::take(&mut self.yours) {
            Yours::Off => return,
            Yours::Asking { reply, .. } => {
                let _ = reply.send(Err(error));
                false
            }
            Yours::Starting { reply, .. } => {
                let _ = reply.send(Err(error));
                true
            }
            Yours::On => true,
        };
        if let Some(live) = live.filter(|_| captured) {
            live.call.stop_only_sound();
        }
        set(sh, OnlySound::Stopped(why));
    }

    /// Tell the server what it doesn't know of it yet.
    fn follow(&mut self, sh: &Arc<Shared>) {
        if self.sending.is_some() {
            return;
        }
        let said = match &mut self.yours {
            Yours::Asking { of, sent, .. } => {
                let Some(room) = self.room else {
                    return;
                };
                *sent = true;
                let (sh, req) = (sh.clone(), request(of, room));
                let ask = async move { answer_to_asking(sh.api.share_only_sound(&req).await) };
                Some((Said::Ask, Box::pin(ask) as BoxFuture<'static, Answer>))
            }
            _ => self.claim(sh),
        };
        self.sending = said;
    }

    fn claim(&mut self, sh: &Arc<Shared>) -> Option<(Said, BoxFuture<'static, Answer>)> {
        // Moved, what it's on in is over in a moment. The next call hears nothing of it.
        let here = sh.voice.here()?;
        let of = sh.calls.only_sound();
        let of = match (of.of(), self.room) {
            (Some(of), Some(room)) if room == here => Some(request(of, room)),
            (Some(_), _) => return None,
            (None, _) => None,
        };
        let me = sh.user.id;
        let server = company::sounds(sh).map(|all| all.iter().any(|s| s.user_id == me));
        self.announcer.next(of.is_some(), server, Instant::now())?;
        let sh = sh.clone();
        let say = async move {
            answer_of(match of {
                Some(req) => sh.api.only_sound_is_on(&req).await,
                None => sh.api.stop_only_sound(here).await,
            })
        };
        Some((Said::Claim, Box::pin(say)))
    }
}

fn request(of: &ProgramSound, channel_id: ChannelId) -> OnlySoundRequest {
    OnlySoundRequest {
        channel_id,
        from: of.name.clone(),
    }
}

/// [`answer_of`] the question whether it may start: not found, you aren't in that call any
/// more, and this device may not have heard yet.
fn answer_to_asking(said: Result<(), ApiError>) -> Answer {
    match said {
        Err(ApiError::Status {
            code: ErrorCode::NotFound,
            ..
        }) => Answer::Refused(Refusal::Elsewhere),
        said => answer_of(said),
    }
}

impl Driver {
    pub(super) fn follow_only_sound(&mut self) {
        self.only_sound.follow(&self.sh);
    }

    /// Ask the server whether you may share what `ask` is for; it starts once it agreed. What
    /// you shared so before stops, and so does the sound of your screen share.
    pub(super) fn start_only_sound(&mut self, ask: OnlySoundAsk) {
        let connected = self.sh.calls.state() == CallState::Connected;
        let Some(live) = self.live.as_ref().filter(|_| connected) else {
            let _ = ask.reply.send(Err(ShareError::NotInCall));
            return;
        };
        if live.room != ask.room {
            let _ = ask.reply.send(Err(ShareError::OtherCall));
            return;
        }
        let going = &mut self.only_sound;
        going.end(&self.sh, Some(live), ShareStop::You, ShareError::Stopped);
        set(&self.sh, OnlySound::Starting(ask.of.clone()));
        going.room = Some(ask.room);
        going.yours = Yours::Asking {
            of: ask.of,
            reply: ask.reply,
            sent: false,
        };
        let of_share = self.sh.calls.own_share_sound();
        if of_share.is_some_and(|sound| sound.state != ShareSoundState::Off) {
            self.send_share_sound(false);
        }
    }

    pub(super) fn stop_only_sound(&mut self, why: ShareStop, error: ShareError) {
        let live = self.live.as_ref();
        self.only_sound.end(&self.sh, live, why, error);
    }

    pub(super) fn only_sound_turn(&mut self, turn: OnlySoundTurn) {
        match turn {
            OnlySoundTurn::Answered(Said::Ask, answer) => self.only_sound_answered(answer),
            OnlySoundTurn::Answered(Said::Claim, answer) => {
                let outcome = self.only_sound.announcer.answered(answer, Instant::now());
                if let Outcome::Stop(_) = outcome {
                    self.stop_only_sound(ShareStop::NotAllowed, ShareError::NotAllowed);
                }
            }
            OnlySoundTurn::Started(result) => self.only_sound_started(result),
        }
    }

    /// The server said whether it may start.
    fn only_sound_answered(&mut self, answer: Answer) {
        let going = &mut self.only_sound;
        if answer == Answer::Done {
            going.announcer.accepted(true, Instant::now());
        }
        // Another asked for since is asked about next, and one taken back is withdrawn.
        if !matches!(going.yours, Yours::Asking { sent: true, .. }) {
            return;
        }
        match (answer, &self.live) {
            (Answer::Done, Some(live)) => {
                let Yours::Asking { of, reply, .. } = std::mem::take(&mut going.yours) else {
                    return;
                };
                let starting = live.call.share_only_sound(of.id);
                let done = Box::pin(async move {
                    let late = |_| Err(CallError::Share("starting it took too long".into()));
                    let started = tokio::time::timeout(SHARE_START_TIMEOUT, starting).await;
                    started.unwrap_or_else(late)
                });
                going.yours = Yours::Starting {
                    of,
                    reply,
                    done,
                    silenced: false,
                    unheard: None,
                };
            }
            (Answer::Refused(Refusal::Elsewhere), _) => {
                self.stop_only_sound(ShareStop::Left, ShareError::OtherCall);
            }
            (Answer::Refused(_), _) => {
                self.stop_only_sound(ShareStop::NotAllowed, ShareError::NotAllowed);
            }
            (Answer::Done | Answer::Failed { .. }, _) => {
                let why = "the server couldn't be told".to_owned();
                self.stop_only_sound(ShareStop::Failed(why.clone()), ShareError::Failed(why));
            }
        }
    }

    fn only_sound_started(&mut self, result: Result<(), CallError>) {
        if let Err(e) = result {
            tracing::warn!(error = %e, "couldn't start sharing sound");
            let why = e.to_string();
            self.stop_only_sound(ShareStop::Failed(why.clone()), ShareError::Failed(why));
            return;
        }
        let yours = std::mem::replace(&mut self.only_sound.yours, Yours::On);
        if let Yours::Starting {
            of,
            reply,
            silenced,
            unheard,
            ..
        } = yours
        {
            set(
                &self.sh,
                OnlySound::On {
                    of,
                    silenced,
                    unheard,
                },
            );
            let _ = reply.send(Ok(()));
        }
    }

    pub(super) fn only_sound_news(&mut self, news: OnlySoundNews) {
        match news {
            OnlySoundNews::Silenced(now) => {
                if let Yours::Starting { silenced, .. } = &mut self.only_sound.yours {
                    *silenced = now;
                }
                let silenced = now;
                if let OnlySound::On { of, unheard, .. } = self.sh.calls.only_sound() {
                    set(
                        &self.sh,
                        OnlySound::On {
                            of,
                            silenced,
                            unheard,
                        },
                    );
                }
            }
            OnlySoundNews::Unheard(now) => {
                if let Yours::Starting { unheard, .. } = &mut self.only_sound.yours {
                    *unheard = now;
                }
                let unheard = now;
                if let OnlySound::On { of, silenced, .. } = self.sh.calls.only_sound() {
                    set(
                        &self.sh,
                        OnlySound::On {
                            of,
                            silenced,
                            unheard,
                        },
                    );
                }
            }
            // Of the one before: of this one nothing is captured yet.
            OnlySoundNews::Ended(_) if matches!(self.only_sound.yours, Yours::Asking { .. }) => {}
            OnlySoundNews::Ended(end) => {
                tracing::info!("the sound you shared ended by itself");
                self.stop_only_sound(end.into(), ShareError::Stopped);
            }
        }
    }
}
