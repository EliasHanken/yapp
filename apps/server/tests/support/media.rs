//! A media server that keeps to what it's told, for tests of what reaches it: passes let
//! people in with the sources they list, narrowing takes effect on whoever is in, and
//! taking someone out voids the passes they hold. Included with `#[path]`.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::{MediaEngine, MediaGrantDto};
use yapp_protocol::share::MediaSource;
use yapp_server::app::Config;
use yapp_server::media::{
    BoxFuture, Connection, Credential, MediaBackend, Occupant, Pass, Present,
};

/// Everything a pass may allow.
pub const ALL: [MediaSource; 4] = [
    MediaSource::Microphone,
    MediaSource::ScreenShare,
    MediaSource::ScreenShareAudio,
    MediaSource::Camera,
];

/// What the media server was asked to do about someone in a room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    Restrict(Occupant, Vec<MediaSource>),
    Evict(Occupant),
}

#[derive(Debug, Default)]
struct Rooms {
    /// Passes given out and not voided, by their token.
    passes: HashMap<String, Pass>,
    /// Who is in, by which connection, and what they may publish.
    present: HashMap<Occupant, (Connection, Vec<MediaSource>)>,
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
        rooms.present.insert(who, (connection, pass.sources));
        true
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
        there.map(|(_, may)| may.clone())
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

    fn occupants(&self) -> BoxFuture<'_, anyhow::Result<Vec<Present>>> {
        Box::pin(async move {
            self.answers().await?;
            let rooms = self.rooms();
            let present = rooms
                .present
                .iter()
                .map(|(who, (connection, may))| Present {
                    who: who.clone(),
                    connection: connection.clone(),
                    may_send: Some(may.clone()),
                    sends: rooms.sends.get(who).cloned().unwrap_or_default(),
                });
            Ok(present.collect())
        })
    }

    fn in_room<'a>(&'a self, room: &'a str) -> BoxFuture<'a, anyhow::Result<Vec<Present>>> {
        self.rooms().looked_into.push(room.to_owned());
        Box::pin(async move {
            let mut present = self.occupants().await?;
            present.retain(|p| p.who.room == room);
            Ok(present)
        })
    }

    fn restrict<'a>(
        &'a self,
        who: &'a Occupant,
        sources: &'a [MediaSource],
    ) -> BoxFuture<'a, anyhow::Result<Option<Connection>>> {
        Box::pin(async move {
            self.answers().await?;
            let mut rooms = self.rooms();
            let asked = Asked::Restrict(who.clone(), sources.to_vec());
            rooms.asked.push(asked);
            if let Some(sends) = rooms.sends.get_mut(who) {
                sends.retain(|s| *s == MediaSource::Unknown || sources.contains(s));
            }
            Ok(rooms.present.get_mut(who).map(|(connection, may)| {
                *may = sources.to_vec();
                connection.clone()
            }))
        })
    }

    fn evict<'a>(&'a self, who: &'a Occupant) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            self.answers().await?;
            let mut rooms = self.rooms();
            rooms.asked.push(Asked::Evict(who.clone()));
            rooms.present.remove(who);
            rooms.sends.remove(who);
            rooms
                .passes
                .retain(|_, p| Occupant::of(p.user, p.channel) != *who);
            Ok(())
        })
    }
}

/// Whether `check` comes true within two seconds.
pub async fn eventually(mut check: impl FnMut() -> bool) -> bool {
    for _ in 0..200 {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}
