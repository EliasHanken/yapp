//! A media server that keeps to what it's told, for tests of what reaches it: passes let
//! people in with the sources they list, narrowing takes effect on whoever is in, and
//! taking someone out voids the passes they hold. Included with `#[path]`.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::watch;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::{MediaEngine, MediaGrantDto};
use yapp_protocol::share::MediaSource;
use yapp_server::app::Config;
use yapp_server::media::{
    BoxFuture, Connection, Credential, MaySend, MediaBackend, NotItsWord, Occupant, Pass, Present,
    SPEAKS, SpeakerPass,
};

/// Everything a pass may allow.
pub const ALL: [MediaSource; 5] = [
    MediaSource::Microphone,
    MediaSource::ScreenShare,
    MediaSource::ScreenShareAudio,
    MediaSource::Camera,
    MediaSource::SecondScreen,
];

/// How it signs what it says of its own accord.
pub const SIGNED: &str = "the media server";

/// What the media server was asked to do about someone in a room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    Restrict(Occupant, Vec<MediaSource>),
    Evict(Occupant),
}

/// Where the media server stops until the test lets it go on, so that what happens
/// meanwhile doesn't depend on how fast the machine is.
#[derive(Debug, Default)]
pub struct Gate(watch::Sender<Held>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Held {
    #[default]
    Nothing,
    /// The next one that comes by.
    Next,
    /// One is waiting here. Others pass.
    One,
}

impl Gate {
    pub fn hold_next(&self) {
        self.0.send_replace(Held::Next);
    }

    /// The one to be held is here.
    pub async fn reached(&self) {
        let mut held = self.0.subscribe();
        let here = held.wait_for(|held| *held == Held::One);
        let here = tokio::time::timeout(Duration::from_secs(20), here).await;
        assert!(here.is_ok(), "nothing came by to be held");
    }

    pub fn let_go(&self) {
        self.0.send_replace(Held::Nothing);
    }

    async fn pass(&self) {
        let mine = |held: &mut Held| {
            let next = *held == Held::Next;
            if next {
                *held = Held::One;
            }
            next
        };
        if self.0.send_if_modified(mine) {
            let mut held = self.0.subscribe();
            let _ = held.wait_for(|held| *held != Held::One).await;
        }
    }
}

#[derive(Debug, Default)]
struct Rooms {
    /// Passes given out and not voided, by their token.
    passes: HashMap<String, Pass>,
    /// The same for bots that play.
    speakers: HashMap<String, SpeakerPass>,
    /// Those who are in and may receive nothing.
    deaf: HashSet<Occupant>,
    /// Who is in, by which connection, and what they may send.
    present: HashMap<Occupant, (Connection, MaySend)>,
    /// What those who are in publish.
    sends: HashMap<Occupant, Vec<MediaSource>>,
    asked: Vec<Asked>,
    /// The rooms it was asked who is in, one by one.
    looked_into: Vec<String>,
}

#[derive(Debug, Default)]
pub struct FakeMedia {
    rooms: Mutex<Rooms>,
    /// It fails every request.
    pub broken: AtomicBool,
    /// It never answers a request.
    pub silent: AtomicBool,
    /// It takes this many milliseconds to answer one.
    pub slow: AtomicU64,
    /// Before a change to what someone may send arrives.
    pub change: Gate,
    /// Once such a change is made, before the answer.
    pub answer: Gate,
    /// Once it looked who is in its rooms, before the answer.
    pub list: Gate,
    /// Once it looked who is in one of them, before the answer.
    pub look: Gate,
}

impl FakeMedia {
    pub fn new() -> Arc<FakeMedia> {
        Arc::default()
    }

    /// A server using it, that checks its rooms every `reconcile`.
    pub fn config(self: &Arc<Self>, reconcile: Duration) -> Config {
        Config {
            media: Some(self.clone()),
            media_reconcile: reconcile,
            // Nobody is in a call from before.
            voice_reclaim: Duration::ZERO,
            ..Config::default()
        }
    }

    /// Someone's app connects with `grant`; false if its pass was voided.
    pub fn enter(&self, grant: &MediaGrantDto) -> bool {
        let mut rooms = self.rooms();
        let Some(pass) = rooms.passes.get(&grant.token).cloned() else {
            return false;
        };
        let who = Occupant::of(pass.user, pass.channel);
        let connection = Connection(uuid::Uuid::now_v7().to_string());
        let may = MaySend {
            sources: pass.sources,
            data: false,
        };
        rooms.present.insert(who, (connection, may));
        true
    }

    /// A bot connects with the pass `token`; false if that was voided.
    pub fn enter_as_speaker(&self, token: &str) -> bool {
        let mut rooms = self.rooms();
        let Some(pass) = rooms.speakers.get(token).cloned() else {
            return false;
        };
        let who = Occupant::of(pass.bot, pass.room);
        let connection = Connection(uuid::Uuid::now_v7().to_string());
        let may = MaySend {
            sources: vec![SPEAKS],
            data: false,
        };
        rooms.present.insert(who.clone(), (connection, may));
        rooms.deaf.insert(who);
        true
    }

    /// Whether `user` may receive what others send in `channel`'s room; `None` while they
    /// aren't in it.
    pub fn may_hear(&self, user: UserId, channel: ChannelId) -> Option<bool> {
        let (rooms, who) = (self.rooms(), Occupant::of(user, channel));
        let there = rooms.present.contains_key(&who);
        there.then(|| !rooms.deaf.contains(&who))
    }

    /// Someone in the room may receive what others send, however that came to be.
    pub fn let_hear(&self, user: UserId, channel: ChannelId) {
        self.rooms().deaf.remove(&Occupant::of(user, channel));
    }

    /// Someone is in a room and may send `may`, without any pass of ours.
    pub fn put_in(&self, who: Occupant, may: MaySend, hears: bool) {
        let mut rooms = self.rooms();
        if !hears {
            rooms.deaf.insert(who.clone());
        }
        let connection = Connection(uuid::Uuid::now_v7().to_string());
        rooms.present.insert(who, (connection, may));
    }

    /// Whether `who` is in their room.
    pub fn is_in(&self, who: &Occupant) -> bool {
        self.rooms().present.contains_key(who)
    }

    /// Someone in the room may send data, as with a token from while they shared a
    /// terminal.
    pub fn let_send_data(&self, user: UserId, channel: ChannelId) {
        let mut rooms = self.rooms();
        let there = rooms.present.get_mut(&Occupant::of(user, channel));
        there.unwrap().1.data = true;
    }

    /// Whether `user` may send data in `channel`'s room; `None` while they aren't in it.
    pub fn may_send_data(&self, user: UserId, channel: ChannelId) -> Option<bool> {
        let rooms = self.rooms();
        let there = rooms.present.get(&Occupant::of(user, channel));
        there.map(|(_, may)| may.data)
    }

    /// Someone's app disconnects by itself.
    pub fn leave(&self, user: UserId, channel: ChannelId) {
        let who = Occupant::of(user, channel);
        let mut rooms = self.rooms();
        rooms.present.remove(&who);
        rooms.sends.remove(&who);
    }

    /// Someone who is in publishes `sources`. One that isn't what it says it is
    /// ([`MediaSource::Unknown`]) stays up whatever they may publish.
    pub fn publishes(&self, user: UserId, channel: ChannelId, sources: &[MediaSource]) {
        let who = Occupant::of(user, channel);
        self.rooms().sends.insert(who, sources.to_vec());
    }

    /// What `user` may publish in `channel`'s room; `None` while they aren't in it.
    pub fn may_send(&self, user: UserId, channel: ChannelId) -> Option<Vec<MediaSource>> {
        let rooms = self.rooms();
        let there = rooms.present.get(&Occupant::of(user, channel));
        there.map(|(_, may)| may.sources.clone())
    }

    /// What it was asked about `user` in `channel`, in order.
    pub fn asked_about(&self, user: UserId, channel: ChannelId) -> Vec<Asked> {
        let who = Occupant::of(user, channel);
        let about = |asked: &&Asked| match asked {
            Asked::Restrict(o, _) | Asked::Evict(o) => *o == who,
        };
        self.rooms().asked.iter().filter(about).cloned().collect()
    }

    /// Whether it was asked who is in `channel`'s room, and no other.
    pub fn looked_into(&self, channel: ChannelId) -> bool {
        self.rooms().looked_into.contains(&channel.to_string())
    }

    fn rooms(&self) -> std::sync::MutexGuard<'_, Rooms> {
        self.rooms.lock().unwrap()
    }

    async fn answers(&self) -> anyhow::Result<()> {
        if self.silent.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        tokio::time::sleep(Duration::from_millis(self.slow.load(Ordering::SeqCst))).await;
        anyhow::ensure!(!self.broken.load(Ordering::SeqCst), "broken");
        Ok(())
    }
}

impl MediaBackend for FakeMedia {
    fn engine(&self) -> MediaEngine {
        MediaEngine::LiveKit
    }

    fn admit(&self, pass: &Pass) -> Credential {
        let mut rooms = self.rooms();
        let token = format!("pass-{}", uuid::Uuid::now_v7());
        rooms.passes.insert(token.clone(), pass.clone());
        Credential {
            url: "media://test".into(),
            token,
        }
    }

    fn admit_speaker(&self, pass: &SpeakerPass) -> Credential {
        let token = format!("speaker-{}", uuid::Uuid::now_v7());
        (self.rooms().speakers).insert(token.clone(), pass.clone());
        Credential {
            url: "media://test".into(),
            token,
        }
    }

    fn occupants(&self) -> BoxFuture<'_, anyhow::Result<Vec<Present>>> {
        Box::pin(async move {
            self.answers().await?;
            let present = {
                let rooms = self.rooms();
                let present = rooms.present.iter();
                let present = present.map(|(who, (connection, may))| Present {
                    who: who.clone(),
                    connection: connection.clone(),
                    may_send: (!rooms.deaf.contains(who)).then(|| may.clone()),
                    only_sends: rooms.deaf.contains(who).then(|| may.clone()),
                    sends: rooms.sends.get(who).cloned().unwrap_or_default(),
                });
                present.collect()
            };
            self.list.pass().await;
            Ok(present)
        })
    }

    fn in_room<'a>(&'a self, room: &'a str) -> BoxFuture<'a, anyhow::Result<Vec<Present>>> {
        self.rooms().looked_into.push(room.to_owned());
        Box::pin(async move {
            let mut present = self.occupants().await?;
            present.retain(|p| p.who.room == room);
            self.look.pass().await;
            Ok(present)
        })
    }

    fn restrict<'a>(
        &'a self,
        who: &'a Occupant,
        may: &'a MaySend,
    ) -> BoxFuture<'a, anyhow::Result<Option<Connection>>> {
        Box::pin(async move {
            self.answers().await?;
            self.change.pass().await;
            let connection = {
                let mut rooms = self.rooms();
                let asked = Asked::Restrict(who.clone(), may.sources.clone());
                rooms.asked.push(asked);
                // As LiveKit is told: whoever it is, they hear the room.
                rooms.deaf.remove(who);
                if let Some(sends) = rooms.sends.get_mut(who) {
                    sends.retain(|s| *s == MediaSource::Unknown || may.sources.contains(s));
                }
                rooms.present.get_mut(who).map(|(connection, now)| {
                    *now = may.clone();
                    connection.clone()
                })
            };
            self.answer.pass().await;
            Ok(connection)
        })
    }

    fn evict<'a>(&'a self, who: &'a Occupant) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            self.answers().await?;
            let mut rooms = self.rooms();
            rooms.asked.push(Asked::Evict(who.clone()));
            rooms.present.remove(who);
            rooms.deaf.remove(who);
            rooms.sends.remove(who);
            (rooms.speakers).retain(|_, p| Occupant::of(p.bot, p.room) != *who);
            rooms
                .passes
                .retain(|_, p| Occupant::of(p.user, p.channel) != *who);
            Ok(())
        })
    }

    /// Its messages are signed with [`SIGNED`], and say a room and a person.
    fn who_came(&self, signed: &str, body: &[u8]) -> Result<Option<Occupant>, NotItsWord> {
        if signed != SIGNED {
            return Err(NotItsWord);
        }
        let said = std::str::from_utf8(body).ok();
        let who = said.and_then(|s| s.split_once(' '));
        Ok(who.map(|(room, identity)| Occupant {
            room: room.into(),
            identity: identity.into(),
        }))
    }
}

/// Whether `check` comes true within ten seconds: far longer than it takes.
pub async fn eventually(mut check: impl FnMut() -> bool) -> bool {
    for _ in 0..1000 {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}
