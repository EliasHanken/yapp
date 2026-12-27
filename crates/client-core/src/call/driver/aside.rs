//! Talking aside, between the server, which says to whom you may, and the engine, which
//! sends it to them alone ([`crate::call::aside`]).
//!
//! The server is asked one thing at a time, and nothing is sent to anyone before it agreed.
//! From then on its word on your seat says who is left. When it has forgotten, as after a
//! restart, a lost connection or a rejoin, it's asked again; meanwhile nobody hears you. If
//! it refuses then, it's over.
//!
//! That you began to talk is told as it begins, and it stops if that's refused. That you
//! stopped is always told. For whether you talk, this goes by the key and by what it told
//! last, never by what the server shows of it, which is late.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::Instant;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::ErrorCode;
use yapp_protocol::version::VOICE_ASIDE;

use super::Driver;
use crate::api::ApiError;
use crate::call::aside::{
    self, Aside, AsideError, AsideWay, AsideWord, Pressed, ShutsTheRoom, Shutting, TalkingAside,
};
use crate::call::{BoxFuture, announce::ECHO_WAIT};
use crate::engine::Shared;

/// After a restart of the server everyone's app comes back in its own time. Those you chose
/// are waited for so long before you go on without them.
const COMING_BACK: Duration = Duration::from_secs(10);

/// The first wait after the server couldn't be asked, doubling up to the last.
const RETRY_FIRST: Duration = Duration::from_millis(500);
const RETRY_CAP: Duration = Duration::from_secs(8);

/// Someone who asked for it, waiting to hear how it went.
type Reply = oneshot::Sender<Result<(), AsideError>>;

pub(super) struct GoingAside {
    chosen: Option<Chosen>,
    /// Whom you'd rather talk to, and who waits for the answer. Not asked yet.
    rather: Option<(BTreeSet<UserId>, Reply)>,
    /// The server may still think you talk aside, and you don't.
    to_end: bool,
    /// The key as it was last looked at.
    key: Pressed,
    /// It's down, and you had chosen someone by then, or asked to. Until you let go the room doesn't hear
    /// you, whatever becomes of them or of the call.
    held: bool,
    /// Why nobody hears you while you hold it.
    refused: Option<String>,
    /// Whether the server thinks you talk; `None` when that isn't sure.
    told: Option<bool>,
    asking: Option<(Ask, BoxFuture<'static, Result<(), ApiError>>)>,
    /// Whom your seat said you talk aside to, last time.
    seat: Option<BTreeSet<UserId>>,
    /// It said something new since the last choice was sent.
    is_news: bool,
    failures: u32,
    not_before: Option<Instant>,
    /// What came of what was asked, for whoever did, and isn't shown yet.
    replies: Vec<(Reply, Result<(), AsideError>)>,
    /// What the call there is was last told.
    applied: Aside,
    hears: HashSet<UserId>,
    /// The call looks whose voices don't come.
    looks: bool,
    /// The key shut the room out by itself, which the call is to be told of anew.
    shut_at_once: bool,
}

/// Whom you talk aside to.
struct Chosen {
    place: Place,
    to: BTreeSet<UserId>,
    server: Server,
}

/// Where you sit.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    room: ChannelId,
    /// The run of the server that has it so.
    run: Option<String>,
}

/// What the server makes of those you chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Server {
    /// It agreed then, and its word on your seat is on its way.
    Agreed(Instant),
    /// Your seat shows it.
    Shows,
    /// It has forgotten, as was last seen then.
    Forgot(Instant),
    /// And is to be asked again, now that it's known who is there.
    AskAgain,
}

/// What the server is asked.
enum Ask {
    /// Whoever wants to know, if it isn't once more for those you had chosen.
    Choose(BTreeSet<UserId>, Option<Reply>),
    Talk(bool),
    End,
}

impl GoingAside {
    pub(super) fn new() -> GoingAside {
        GoingAside {
            chosen: None,
            rather: None,
            to_end: false,
            key: Pressed::default(),
            held: false,
            refused: None,
            told: Some(false),
            asking: None,
            seat: None,
            is_news: false,
            failures: 0,
            not_before: None,
            replies: Vec::new(),
            applied: Aside::default(),
            hears: HashSet::new(),
            looks: false,
            shut_at_once: false,
        }
    }

    /// The answer to what's asked, or `None` when it's time to ask again. Cancel-safe.
    pub(super) async fn next(&mut self) -> Option<Result<(), ApiError>> {
        match &mut self.asking {
            Some((_, answer)) => Some(answer.await),
            None => {
                super::sleep_until(self.wakes_at()).await;
                None
            }
        }
    }

    /// When there's something to do though nothing happens.
    fn wakes_at(&self) -> Option<Instant> {
        let due = self.chosen.as_ref().and_then(|chosen| match chosen.server {
            Server::Agreed(at) => Some(at + ECHO_WAIT),
            Server::Forgot(at) => Some(at + COMING_BACK),
            Server::Shows | Server::AskAgain => None,
        });
        self.not_before.into_iter().chain(due).min()
    }

    /// What came of it, to whoever asked: once it's shown.
    fn tell_who_asked(&mut self) {
        for (reply, came) in self.replies.drain(..) {
            let _ = reply.send(came);
        }
    }

    /// Whom you want to talk to by now, where the server hasn't answered: what's asked, and
    /// what's still to be.
    fn wanted(&self) -> impl Iterator<Item = &BTreeSet<UserId>> {
        let asked = match &self.asking {
            Some((Ask::Choose(to, Some(_)), _)) if !self.to_end => Some(to),
            _ => None,
        };
        asked
            .into_iter()
            .chain(self.rather.iter().map(|(to, _)| to))
    }

    /// Those who are to hear you: whoever you just took off doesn't any more, though the
    /// server hasn't agreed yet.
    fn reached(&self) -> Option<BTreeSet<UserId>> {
        let chosen = self.chosen.as_ref()?;
        let still = |who: &&UserId| self.wanted().all(|to| to.contains(who));
        Some(chosen.to.iter().filter(still).copied().collect())
    }

    fn follow_key(&mut self, key: Pressed) {
        if std::mem::replace(&mut self.key, key) != key {
            // Asked is enough: you believe it's for them.
            let chose = self.chosen.is_some() || self.wanted().next().is_some();
            self.held = key.is_down() && chose;
        }
    }

    /// Whether a call begins with your microphone shut, whatever it's to be: it isn't told yet
    /// that you hold the key, or you may press it before it is.
    pub(super) fn begins_shut(&self, sh: &Shared) -> bool {
        self.chosen.is_some() || sh.calls.aside_key.now().is_down()
    }

    /// The call is over: the next one was told nothing yet.
    pub(super) fn call_over(&mut self, sh: &Shared) {
        self.applied = Aside::default();
        self.hears = HashSet::new();
        self.looks = false;
        self.shut_at_once = false;
        *sh.calls.at_once.lock() = Shutting::default();
        sh.calls.aside().way = AsideWay::Off;
        unheard(sh, &[]);
    }

    fn over(&mut self) {
        self.chosen = None;
        self.told = Some(false);
    }

    /// It has forgotten all of it, and hardly thinks that you talk; it's told, to be sure.
    fn forgot(&mut self) {
        if let Some(chosen) = &mut self.chosen {
            chosen.server = Server::Forgot(Instant::now());
            self.told = self.told.filter(|talks| !talks);
        }
    }

    /// Your seat, which the server gives this device, says that you talk aside to `shown`.
    fn seat_says(&mut self, shown: Option<BTreeSet<UserId>>) {
        self.is_news |= shown != self.seat;
        self.seat.clone_from(&shown);
        let Some(chosen) = &mut self.chosen else {
            return;
        };
        let left = shown.filter(|left| !left.is_empty() && left.is_subset(&chosen.to));
        match (chosen.server, left) {
            (Server::Forgot(_) | Server::AskAgain, _) => {}
            // What it said before you chose anew may still be what it says.
            (Server::Agreed(_), Some(left)) if left != chosen.to && !self.is_news => {}
            (_, Some(left)) => {
                chosen.to = left;
                chosen.server = Server::Shows;
            }
            (Server::Shows, None) => self.forgot(),
            (Server::Agreed(_), None) => {}
        }
        if let Some(Server::Agreed(at)) = self.chosen.as_ref().map(|chosen| chosen.server)
            && at.elapsed() >= ECHO_WAIT
        {
            self.forgot();
        }
    }

    /// The server has you at `place`, and `there` with you. If it has forgotten whom you
    /// chose, that's whom to ask it for again.
    fn sits_with(&mut self, place: &Place, there: &BTreeSet<UserId>) {
        let Some(chosen) = &mut self.chosen else {
            return;
        };
        let Server::Forgot(since) = chosen.server else {
            return;
        };
        let may_still_come = chosen.place.run != place.run && since.elapsed() < COMING_BACK;
        if may_still_come && !chosen.to.is_subset(there) {
            return;
        }
        chosen.to.retain(|who| there.contains(who));
        chosen.server = Server::AskAgain;
        if chosen.to.is_empty() {
            self.over();
            self.to_end = true;
            if self.held {
                self.refused = Some("Nobody you chose is in the call any more.".into());
            }
        }
    }

    /// Those you chose may hear you now, if you hold the key.
    fn may_talk(&self) -> bool {
        let agreed = |chosen: &Chosen| matches!(chosen.server, Server::Agreed(_) | Server::Shows);
        self.chosen.as_ref().is_some_and(agreed) && self.refused.is_none()
    }

    /// What to ask next, with your seat as the server has it.
    fn ask(&mut self) -> Option<Ask> {
        let talks = self.held && self.may_talk();
        // First: that you still talk would be untrue.
        if !talks && self.told != Some(false) {
            return Some(Ask::Talk(false));
        }
        if self.to_end {
            return Some(Ask::End);
        }
        if let Some((to, reply)) = self.rather.take() {
            return Some(Ask::Choose(to, Some(reply)));
        }
        match &self.chosen {
            Some(chosen) if chosen.server == Server::AskAgain => {
                Some(Ask::Choose(chosen.to.clone(), None))
            }
            _ if talks && self.told != Some(true) => Some(Ask::Talk(true)),
            _ => None,
        }
    }

    fn answered(&mut self, ask: Ask, answer: Result<(), ApiError>, place: Option<Place>) {
        let refused = answer.as_ref().is_err_and(ApiError::is_refusal);
        // What you do yourself isn't tried again by itself, so nothing waits for it.
        let yours = matches!(ask, Ask::Choose(_, Some(_)) | Ask::Talk(true));
        let later = match &answer {
            Err(ApiError::Status {
                code: ErrorCode::RateLimited,
                retry_after_s,
                ..
            }) if !yours => Some(Duration::from_secs(retry_after_s.unwrap_or(1).max(1))),
            Err(_) if !refused => {
                let doubled = RETRY_FIRST * 2u32.saturating_pow(self.failures.min(8));
                Some(doubled.min(RETRY_CAP))
            }
            _ => None,
        };
        self.failures = match later {
            Some(_) => self.failures + 1,
            None => 0,
        };
        self.not_before = later.map(|wait| Instant::now() + wait);
        match (ask, answer) {
            (Ask::Choose(to, reply), Ok(())) => {
                // To others it's said anew.
                self.told = self.told.filter(|talks| !talks);
                self.chosen = place.map(|place| Chosen {
                    place,
                    to,
                    server: Server::Agreed(Instant::now()),
                });
                self.replies.extend(reply.map(|reply| (reply, Ok(()))));
            }
            (Ask::Choose(to, Some(reply)), Err(e)) => {
                if !refused {
                    // It may have come through, so what stood before may not stand.
                    self.to_end = self.chosen.is_none();
                    self.forgot();
                }
                let why = AsideError::of(e);
                self.not_those_you_took_off(&to, &why);
                self.replies.push((reply, Err(why)));
            }
            (Ask::Choose(to, None), Err(e)) => self.not_again(to, e, later.is_some()),
            // Never refused but for a reason to do without.
            (Ask::Talk(false), answer) => {
                let sure = answer.is_ok() || refused && later.is_none();
                self.told = sure.then_some(false);
            }
            (Ask::Talk(true), Ok(())) => self.told = Some(true),
            // Unmarked nobody is talked to: that it's off is told all the same.
            (Ask::Talk(true), Err(e)) => {
                self.told = None;
                let nobody_chosen = ErrorCode::NotFound;
                if matches!(&e, ApiError::Status { code, .. } if *code == nobody_chosen) {
                    self.forgot();
                } else {
                    self.refused = Some(aside::refusal(e));
                }
            }
            (Ask::End, answer) => {
                self.to_end = answer.is_err() && !refused;
                if !self.to_end {
                    self.told = Some(false);
                }
            }
        }
    }

    /// You asked for `to` and got a no: `why`. Whom you had chosen before stands, but for
    /// those you wanted off: the server still has them, and is asked again once that shows
    /// ([`Self::seat_says`]). With nobody left it's over.
    fn not_those_you_took_off(&mut self, to: &BTreeSet<UserId>, why: &AsideError) {
        let Some(chosen) = &mut self.chosen else {
            return;
        };
        chosen.to.retain(|who| to.contains(who));
        if chosen.to.is_empty() {
            self.over();
            self.to_end = true;
            if self.held {
                self.refused = Some(why.to_string());
            }
        }
    }

    /// Asked once more for `to`, it said no: on without whom it names, and with nobody left
    /// it's over.
    fn not_again(&mut self, to: BTreeSet<UserId>, e: ApiError, later: bool) {
        let Some(chosen) = &mut self.chosen else {
            return;
        };
        if later || chosen.to != to {
            return;
        }
        let named = match &e {
            ApiError::Status {
                code: ErrorCode::AsideUnreachable,
                user_id,
                ..
            } => *user_id,
            _ => None,
        };
        let was_there = named.is_some_and(|who| chosen.to.remove(&who));
        if !was_there || chosen.to.is_empty() {
            tracing::info!(error = %e, "nobody is talked aside to any more");
            if self.held {
                self.refused = Some(aside::refusal(e));
            }
            self.over();
        }
    }
}

/// It, wherever the key is pressed: an engine may start jobs.
fn in_here(shut: ShutsTheRoom) -> ShutsTheRoom {
    let runtime = tokio::runtime::Handle::current();
    Arc::new(move || {
        let _here = runtime.enter();
        shut();
    })
}

impl Driver {
    pub(super) fn aside_word(&mut self, word: AsideWord) {
        let sh = &self.sh;
        let aside = &mut self.aside;
        match word {
            AsideWord::Choose(to, reply) => {
                if self.live.is_none() || !sh.api.speaks(VOICE_ASIDE) {
                    let _ = reply.send(Err(AsideError::NotInCall));
                    return;
                }
                if let Some((_, before)) = aside.rather.replace((to, reply)) {
                    let _ = before.send(Err(AsideError::Replaced));
                }
                aside.not_before = None;
            }
            AsideWord::End => {
                if let Some((_, before)) = aside.rather.take() {
                    let _ = before.send(Err(AsideError::Replaced));
                }
                let choosing = matches!(aside.asking, Some((Ask::Choose(..), _)));
                aside.to_end |= aside.chosen.is_some() || choosing;
                aside.over();
            }
            AsideWord::Key => {
                aside.refused = None;
                // That you stopped above all.
                aside.not_before = None;
            }
        }
    }

    pub(super) fn aside_answered(&mut self, answer: Option<Result<(), ApiError>>) {
        let Some(answer) = answer else {
            let now = Instant::now();
            self.aside.not_before = self.aside.not_before.filter(|at| *at > now);
            return;
        };
        let Some((ask, _)) = self.aside.asking.take() else {
            return;
        };
        match ask {
            // You were done with it before it was answered, which is still to be said.
            Ask::Choose(_, reply) if self.aside.to_end => {
                if let Some(reply) = reply {
                    let _ = reply.send(Err(AsideError::Replaced));
                }
            }
            ask => self.aside.answered(ask, answer, place(&self.sh)),
        }
    }

    /// The call, your seat, the key or whom you chose may have changed. Before the call is
    /// told whether your microphone is open, so it isn't for the room while you hold the key.
    pub(super) fn follow_aside(&mut self) {
        if !self.sh.api.speaks(VOICE_ASIDE) {
            return;
        }
        // Before the key is looked at: one that went down after this is told of next time.
        self.aside.shut_at_once |= std::mem::take(&mut self.sh.calls.at_once.lock().done);
        self.follow_who_is_left();
        if self.aside.asking.is_none()
            && self.aside.not_before.is_none()
            && self.live.is_some()
            && own_seat(&self.sh).is_some()
            && let Some(ask) = self.aside.ask()
        {
            let sh = self.sh.clone();
            let answer: BoxFuture<'static, _> = match &ask {
                Ask::Choose(to, _) => {
                    self.aside.is_news = false;
                    let to = to.iter().copied().collect();
                    Box::pin(async move { sh.api.choose_aside(to).await })
                }
                Ask::Talk(on) => {
                    let on = *on;
                    Box::pin(async move { sh.api.talk_aside(on).await })
                }
                Ask::End => Box::pin(async move { sh.api.end_aside().await }),
            };
            self.aside.asking = Some((ask, answer));
        }
        self.tell_the_call();
        self.look_for_unheard();
        self.follow_who_talks_to_you();
        self.show_aside();
        self.aside.tell_who_asked();
    }

    fn follow_who_is_left(&mut self) {
        let sh = &self.sh;
        let aside = &mut self.aside;
        aside.follow_key(sh.calls.aside_key.now());
        let here = sh.voice.here();
        if here.is_none() {
            // Nobody hears you, and nothing is left to tell of it.
            if let Some((_, reply)) = aside.rather.take() {
                let _ = reply.send(Err(AsideError::NotInCall));
            }
            aside.refused = None;
            aside.to_end = false;
        }
        let place = place(sh);
        let elsewhere = |chosen: &Chosen| here != Some(chosen.place.room);
        if aside.chosen.as_ref().is_some_and(elsewhere) {
            aside.over();
        }
        let (Some(place), Some(seat)) = (place, own_seat(sh)) else {
            aside.forgot();
            return;
        };
        aside.seat_says(seat.aside.map(|aside| aside.to.people().collect()));
        let people = sh.voice.in_channel(place.room);
        aside.sits_with(&place, &people.iter().map(|seat| seat.user_id).collect());
    }

    fn tell_the_call(&mut self) {
        let Some(live) = &self.live else {
            return;
        };
        let aside = &mut self.aside;
        let to = aside.reached().unwrap_or_default();
        let people = self.sh.voice.in_channel(live.room);
        let everyone = people.iter().map(|seat| seat.user_id);
        // Held on to until the call is told, so the key doesn't go down in between.
        let mut at_once = self.sh.calls.at_once.lock();
        let now = Aside {
            to: to.iter().map(UserId::to_string).collect(),
            everyone: match self.sh.voice.seats_known() {
                true => everyone
                    .filter(|u| *u != self.sh.user.id)
                    .map(|u| u.to_string())
                    .collect(),
                // As it was: offline it isn't known who is in it.
                false => aside.applied.everyone.clone(),
            },
            // By then the room was shut out again.
            held: aside.held || at_once.done,
            may_talk: aside.may_talk() && !to.is_empty(),
        };
        // Before the first there's nothing to tell of.
        let is_none = now.to.is_empty() && !now.held;
        let is_news = now != aside.applied && !(is_none && aside.applied == Aside::default());
        if is_news || std::mem::take(&mut aside.shut_at_once) {
            live.call.talk_aside(now.clone());
            aside.applied = now;
        }
        let chose = aside.chosen.is_some() || aside.wanted().next().is_some();
        match chose {
            true if at_once.how.is_none() => {
                at_once.how = Some(in_here(live.call.shuts_the_room()))
            }
            true => {}
            false => at_once.how = None,
        }
    }

    /// Only where someone can keep their voice from you.
    fn look_for_unheard(&mut self) {
        let on = self.sh.calls.server_asides.load(Ordering::Relaxed);
        if let Some(live) = &self.live
            && on != self.aside.looks
        {
            live.call.look_for_unheard(on);
            self.aside.looks = on;
        }
    }

    /// Hears those who talk aside to you, and no others. Offline, those from before: whoever
    /// talks to you sees that you're there.
    fn follow_who_talks_to_you(&mut self) {
        let Some(live) = self.live.as_ref().filter(|_| self.sh.voice.seats_known()) else {
            return;
        };
        let me = self.sh.user.id;
        let people = self.sh.voice.in_channel(live.room);
        let to_me = people
            .iter()
            .filter(|seat| seat.aside.is_some_and(|aside| aside.to.has(me)));
        let hears: HashSet<UserId> = to_me.map(|seat| seat.user_id).collect();
        if hears != self.aside.hears {
            live.call
                .hear_asides(hears.iter().map(UserId::to_string).collect());
            self.aside.hears = hears;
        }
    }

    fn show_aside(&self) {
        let aside = &self.aside;
        let to = aside.reached().map(Vec::from_iter);
        let is_there = to.is_some() || aside.held && self.sh.voice.here().is_some();
        let may_talk = aside.may_talk();
        aside::show(&self.sh, |shown| {
            let yours = is_there.then(|| TalkingAside {
                to: to.unwrap_or_default(),
                held: aside.held,
                way: match shown.way {
                    _ if aside.chosen.is_none() => AsideWay::Off,
                    AsideWay::Failed => AsideWay::Failed,
                    way if may_talk || aside.refused.is_some() => way,
                    _ => AsideWay::GettingReady,
                },
                refused: aside.refused.clone(),
            });
            std::mem::replace(&mut shown.yours, yours.clone()) != yours
        });
    }

    pub(super) fn aside_way(&self, way: AsideWay) {
        self.sh.calls.aside().way = way;
    }
}

/// Whom you can't hear in the call.
pub(super) fn unheard(sh: &Shared, who: &[String]) {
    let who: Vec<UserId> = who.iter().filter_map(|who| who.parse().ok()).collect();
    aside::show(sh, |shown| {
        std::mem::replace(&mut shown.unheard, who.clone()) != who
    });
}

fn place(sh: &Shared) -> Option<Place> {
    let run = sh.voice.run();
    sh.voice.here().map(|room| Place { room, run })
}

/// Your seat as the server has it now, if it's the one this device holds.
fn own_seat(sh: &Shared) -> Option<yapp_protocol::http::VoiceStateDto> {
    let here = sh.voice.here()?;
    let known = sh.voice.seats_known();
    let seat = sh.voice.of(sh.user.id).filter(|_| known)?;
    (seat.channel_id == here).then_some(seat)
}

/// While `user` talks aside, whether that's to you; `None` while they don't. A muted one is
/// heard by those they talk to.
pub(super) fn to_you(sh: &Shared, user: UserId) -> Option<bool> {
    let aside = sh.voice.of(user)?.aside.filter(|aside| aside.talking)?;
    Some(aside.to.has(sh.user.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn people(ids: &[UserId]) -> BTreeSet<UserId> {
        ids.iter().copied().collect()
    }

    fn no(status: u16, code: ErrorCode, user_id: Option<UserId>) -> ApiError {
        ApiError::Status {
            status,
            code,
            message: "no".into(),
            retry_after_s: Some(30),
            limit: None,
            user_id,
        }
    }

    fn place(run: &str) -> Place {
        let room = ChannelId::from_uuid(uuid::Uuid::nil());
        let run = Some(run.to_owned());
        Place { room, run }
    }

    /// The server agreed on `to`.
    fn chosen(aside: &mut GoingAside, to: &[UserId]) {
        aside.is_news = false;
        let ask = Ask::Choose(people(to), None);
        aside.answered(ask, Ok(()), Some(place("first")));
    }

    fn to(aside: &GoingAside) -> BTreeSet<UserId> {
        let chosen = aside.chosen.as_ref();
        chosen.map(|chosen| chosen.to.clone()).unwrap_or_default()
    }

    #[tokio::test(start_paused = true)]
    async fn what_the_seat_said_before_doesnt_take_off_whoever_you_added() {
        let (bo, eve) = (UserId::new(), UserId::new());
        let mut aside = GoingAside::new();
        chosen(&mut aside, &[bo]);
        aside.seat_says(Some(people(&[bo])));
        chosen(&mut aside, &[bo, eve]);
        aside.seat_says(Some(people(&[bo])));
        assert_eq!(to(&aside), people(&[bo, eve]), "that was before");
        aside.seat_says(Some(people(&[bo, eve])));
        aside.seat_says(Some(people(&[bo])));
        assert_eq!(to(&aside), people(&[bo]), "and that's news");
        assert!(aside.may_talk());
        // An answer its word never followed isn't gone by for long.
        chosen(&mut aside, &[bo, eve]);
        aside.seat_says(Some(people(&[bo])));
        let due = aside.wakes_at().expect("looks again");
        tokio::time::sleep_until(due).await;
        aside.seat_says(Some(people(&[bo])));
        assert!(!aside.may_talk());
        aside.sits_with(&place("first"), &people(&[bo, eve]));
        assert!(matches!(aside.ask(), Some(Ask::Choose(to, None)) if to == people(&[bo, eve])));
    }

    /// Whatever became of "on", "off" is said, and nothing holds it up.
    #[tokio::test(start_paused = true)]
    async fn unmarked_nobody_hears_you_and_that_you_stopped_is_always_told() {
        let bo = UserId::new();
        for refusal in [
            no(409, ErrorCode::Conflict, None),
            no(429, ErrorCode::RateLimited, None),
            no(500, ErrorCode::Internal, None),
        ] {
            let mut aside = GoingAside::new();
            chosen(&mut aside, &[bo]);
            aside.held = true;
            assert!(matches!(aside.ask(), Some(Ask::Talk(true))));
            let was_refused = refusal.is_refusal();
            aside.answered(Ask::Talk(true), Err(refusal), None);
            assert!(!aside.may_talk());
            assert!(aside.refused.is_some());
            assert!(matches!(aside.ask(), Some(Ask::Talk(false))));
            assert!(!was_refused || aside.not_before.is_none(), "at once");
            aside.answered(Ask::Talk(false), Ok(()), None);
            assert!(aside.ask().is_none());
        }
    }

    /// The server still has them, which is put right: until then nobody hears you.
    #[tokio::test(start_paused = true)]
    async fn whom_you_took_off_stays_off_though_the_server_says_no() {
        let (bo, eve) = (UserId::new(), UserId::new());
        for no in [
            no(429, ErrorCode::RateLimited, None),
            no(500, ErrorCode::Internal, None),
        ] {
            let mut aside = GoingAside::new();
            chosen(&mut aside, &[bo, eve]);
            aside.seat_says(Some(people(&[bo, eve])));
            let (reply, _answer) = oneshot::channel();
            aside.answered(Ask::Choose(people(&[eve]), Some(reply)), Err(no), None);
            assert_eq!(to(&aside), people(&[eve]));
            aside.seat_says(Some(people(&[bo, eve])));
            assert!(!aside.may_talk());
            aside.sits_with(&place("first"), &people(&[bo, eve]));
            assert!(matches!(aside.ask(), Some(Ask::Choose(to, None)) if to == people(&[eve])));
        }
    }

    /// You added someone and took off whom you had: refused, there's nobody you want left.
    #[tokio::test(start_paused = true)]
    async fn with_nobody_left_that_you_want_a_no_ends_it() {
        let (bo, eve) = (UserId::new(), UserId::new());
        for no in [
            no(409, ErrorCode::AsideUnreachable, Some(eve)),
            no(500, ErrorCode::Internal, None),
        ] {
            let mut aside = GoingAside::new();
            chosen(&mut aside, &[bo]);
            aside.seat_says(Some(people(&[bo])));
            aside.held = true;
            let (reply, mut answer) = oneshot::channel();
            aside.answered(Ask::Choose(people(&[eve]), Some(reply)), Err(no), None);
            assert!(aside.chosen.is_none(), "bo was taken off");
            assert!(aside.refused.is_some(), "and you see why nobody hears you");
            aside.tell_who_asked();
            assert!(matches!(answer.try_recv(), Ok(Err(_))));
            aside.told = Some(false);
            assert!(matches!(aside.ask(), Some(Ask::End)), "the server is told");
        }
    }

    /// Whoever asked reads who it is by the answer.
    #[tokio::test(start_paused = true)]
    async fn an_answer_comes_once_its_shown() {
        let mut aside = GoingAside::new();
        let (reply, mut answer) = oneshot::channel();
        let ask = Ask::Choose(people(&[UserId::new()]), Some(reply));
        aside.answered(ask, Ok(()), Some(place("first")));
        assert!(answer.try_recv().is_err(), "it isn't shown yet");
        aside.tell_who_asked();
        assert_eq!(answer.try_recv(), Ok(Ok(())));
    }

    #[tokio::test(start_paused = true)]
    async fn asked_again_who_is_named_goes_and_with_nobody_left_its_over() {
        let (bo, eve) = (UserId::new(), UserId::new());
        let gone = |who| Err(no(409, ErrorCode::AsideUnreachable, who));
        let mut aside = GoingAside::new();
        chosen(&mut aside, &[bo, eve]);
        aside.held = true;
        aside.forgot();
        assert!(!aside.may_talk());
        aside.sits_with(&place("first"), &people(&[bo, eve]));
        let again = |aside: &mut GoingAside| match aside.ask() {
            Some(Ask::Choose(to, None)) => Ask::Choose(to, None),
            _ => panic!("asks for them again"),
        };
        let ask = again(&mut aside);
        aside.answered(ask, gone(Some(bo)), None);
        assert_eq!(to(&aside), people(&[eve]));
        let ask = again(&mut aside);
        aside.answered(ask, gone(None), None);
        assert!(aside.chosen.is_none());
        assert!(aside.refused.is_some(), "and you see why");
        assert!(aside.held, "the room still hears nothing");
    }

    /// Everyone comes back after a restart, one after the other.
    #[tokio::test(start_paused = true)]
    async fn after_a_restart_those_who_arent_back_yet_are_waited_for_a_while() {
        let (bo, eve) = (UserId::new(), UserId::new());
        let mut aside = GoingAside::new();
        chosen(&mut aside, &[bo, eve]);
        aside.forgot();
        aside.sits_with(&place("second"), &people(&[bo]));
        assert!(aside.ask().is_none(), "eve isn't back");
        tokio::time::sleep_until(aside.wakes_at().expect("looks again")).await;
        aside.sits_with(&place("second"), &people(&[bo]));
        assert!(matches!(aside.ask(), Some(Ask::Choose(to, None)) if to == people(&[bo])));
        // It's the same server: whoever isn't there has left.
        chosen(&mut aside, &[bo, eve]);
        aside.forgot();
        aside.sits_with(&place("first"), &people(&[eve]));
        assert!(matches!(aside.ask(), Some(Ask::Choose(to, None)) if to == people(&[eve])));
        aside.forgot();
        aside.sits_with(&place("first"), &people(&[]));
        assert!(aside.chosen.is_none());
        assert!(matches!(aside.ask(), Some(Ask::End)));
    }
}
