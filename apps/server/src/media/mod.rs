//! The media service (M2a slice 2), as a port: YAPP's rules for voice media live here,
//! and a [`MediaBackend`] adapter carries them out on a particular media server.
//!
//! The app server decides who may be in which room (a voice seat, see [`crate::voice`])
//! and what they may send there ([`MediaRights`]); the media server carries the audio
//! and the shares. Taking a seat hands out a short-lived pass into that channel's room
//! only, listing the sources it may publish. When a seat ends, for whatever reason, the
//! person is taken out of the room, so a pass outliving the seat doesn't keep them in;
//! and every room is checked against the seats now and then, which also retries what
//! failed. That check also holds cameras to what the seats say: the pass lets anyone
//! with the right publish one, but only a seat that said its camera is on
//! (`PUT /v1/voice/camera`, which counts the room's cap) may keep one.
//!
//! Adapters: [`livekit`] (ADR-0009). Our own SFU on str0m would be another
//! (docs/research/own-sfu.md); nothing outside an adapter names a media server.

pub mod livekit;

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use time::OffsetDateTime;
use tokio::sync::mpsc;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::{MediaEngine, MediaGrantDto};
use yapp_protocol::share::MediaSource;

use crate::app::AppState;
pub use crate::authz::MediaRights;
use crate::hub::Hub;

/// How long a pass lets you connect. The media server checks it only when connecting, so
/// it is kept just long enough to connect; reconnecting takes a fresh one. Taking someone
/// out also voids the passes and media-server tokens they hold
/// ([`livekit::LiveKit::revokes_tokens`]), so a pass doesn't outlive the seat.
pub const GRANT_TTL: Duration = Duration::from_secs(60);
/// How often the media server's rooms are checked against the seats.
pub const RECONCILE_EVERY: Duration = Duration::from_secs(15);

pub use crate::ports::BoxFuture;

/// What a media server must do for YAPP. Adapters translate; the rules are in this module.
pub trait MediaBackend: Send + Sync + fmt::Debug {
    /// Which kind of media server this is; apps pick their call engine by it.
    fn engine(&self) -> MediaEngine;

    /// A credential that lets `pass.user` connect to `pass.channel`'s room
    /// ([`Occupant::of`] names it) between `not_before` and `expires_at`: to listen, and
    /// to publish `pass.sources` and nothing else, in that room only.
    fn admit(&self, pass: &Pass) -> Credential;

    /// Everyone connected to any room, as the media server sees it, and whether each
    /// publishes a camera.
    fn occupants(&self) -> BoxFuture<'_, anyhow::Result<Vec<Present>>>;

    /// Disconnect `who` from their room. Someone not there is already out: not an error.
    fn evict<'a>(&'a self, who: &'a Occupant) -> BoxFuture<'a, anyhow::Result<()>>;
}

/// Permission for one person to connect to one voice channel's room, for a short time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pass {
    pub user: UserId,
    pub channel: ChannelId,
    pub not_before: OffsetDateTime,
    pub expires_at: OffsetDateTime,
    /// What they may publish there ([`sources`]).
    pub sources: Vec<MediaSource>,
}

/// What an adapter hands the app for a [`Pass`]: where to connect, and the secret that
/// gets you in.
#[derive(Clone, PartialEq, Eq)]
pub struct Credential {
    pub url: String,
    /// Never logged or shown.
    pub token: String,
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credential")
            .field("url", &self.url)
            .field("token", &"<redacted>")
            .finish()
    }
}

/// Someone connected to a room on the media server, by the media server's names. Ours
/// are a channel id for the room and a user id for the person; anything else there
/// isn't ours and gets taken out.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Occupant {
    pub room: String,
    pub identity: String,
}

impl Occupant {
    /// `user` in `channel`'s room.
    pub fn of(user: UserId, channel: ChannelId) -> Self {
        Occupant {
            room: channel.to_string(),
            identity: user.to_string(),
        }
    }

    /// The seat this occupant would need, if the names are ours.
    fn seat(&self) -> Option<(UserId, ChannelId)> {
        let user = self.identity.parse().ok().map(UserId::from_uuid)?;
        let channel = self.room.parse().ok().map(ChannelId::from_uuid)?;
        Some((user, channel))
    }
}

/// Someone in a room now ([`MediaBackend::occupants`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Present {
    pub who: Occupant,
    /// They publish a camera.
    pub camera: bool,
}

/// Whether someone with these rights may publish a source.
type Needs = fn(MediaRights) -> bool;

/// Which right each source needs, in the order a pass lists them.
const SOURCES: [(MediaSource, Needs); 4] = [
    (MediaSource::Microphone, |r| r.speak),
    (MediaSource::ScreenShare, |r| r.share_screen),
    (MediaSource::ScreenShareAudio, |r| r.share_screen),
    (MediaSource::Camera, |r| r.camera),
];

/// The sources someone with `rights` may publish.
pub fn sources(rights: MediaRights) -> Vec<MediaSource> {
    SOURCES
        .iter()
        .filter(|(_, needs)| needs(rights))
        .map(|(source, _)| *source)
        .collect()
}

/// A pass into `channel`'s room for `user`, who has `rights` there, from `now`.
pub fn grant(
    media: &dyn MediaBackend,
    user: UserId,
    channel: ChannelId,
    rights: MediaRights,
    now: OffsetDateTime,
) -> MediaGrantDto {
    let pass = Pass {
        user,
        channel,
        not_before: now,
        expires_at: now + GRANT_TTL,
        sources: sources(rights),
    };
    let Credential { url, token } = media.admit(&pass);
    MediaGrantDto {
        engine: media.engine(),
        url,
        room: Occupant::of(user, channel).room,
        token,
        expires_at: pass.expires_at,
        sources: pass.sources,
    }
}

/// Make the media server's rooms follow the seats: anyone in a room without a seat
/// there is taken out (a pass used after its seat ended, a removal that failed or was
/// lost, a room that's no voice channel). Someone who just rejoined has their seat
/// already, so they stay.
///
/// Cameras follow the seats too: someone publishing one while their seat says it's off
/// is taken out, so a changed app can't get past the room's cap by never saying it's on.
/// Only when seen on two checks in a row (`unannounced` carries the first sighting to
/// the next check): an honest app says it's on before publishing, but the seat forgets
/// its camera when the app's connection to us drops and comes back, and the app says it
/// again within moments. Taking someone out, not muting the track: a mute is the
/// publisher's to undo, while coming back in takes a fresh pass from us.
pub async fn reconcile(
    media: &dyn MediaBackend,
    hub: &Hub,
    unannounced: &mut HashSet<Occupant>,
) -> anyhow::Result<()> {
    let mut unannounced_now = HashSet::new();
    for Present { who, camera } in media.occupants().await? {
        let seat = who
            .seat()
            .filter(|(user, channel)| hub.voice_channel_of(*user) == Some(*channel));
        match seat {
            None => take_out(media, &who).await,
            Some((user, channel)) if camera && !hub.camera_on(user, channel) => {
                unannounced_now.insert(who);
            }
            Some(_) => {}
        }
    }
    for who in seen_twice(unannounced, unannounced_now) {
        tracing::warn!(room = %who.room, identity = %who.identity, "a camera was published without being said to be on");
        take_out(media, &who).await;
    }
    Ok(())
}

/// Take `who` out in a check. One who can't be is tried again by the next check, and
/// doesn't keep the others in.
async fn take_out(media: &dyn MediaBackend, who: &Occupant) {
    if let Err(e) = media.evict(who).await {
        tracing::warn!(error = %e, room = %who.room, identity = %who.identity, "taking someone out of a room failed");
    }
}

/// Of those seen `now`, the ones seen `before` too; `before` becomes `now`.
fn seen_twice(before: &mut HashSet<Occupant>, now: HashSet<Occupant>) -> Vec<Occupant> {
    let twice = now.intersection(before).cloned().collect();
    *before = now;
    twice
}

/// With a media service, take people out of a room whenever their seat there ends, and
/// check every room against the seats now and then, which also retries what failed.
pub fn spawn_revoker(state: AppState) {
    let Some(media) = state.media.clone() else {
        return;
    };
    let (tx, mut ended) = mpsc::unbounded_channel();
    state.hub.on_seat_end(tx);
    // Checking every room may take a while on a slow media server: it runs on its own,
    // so removals for seats that just ended never wait behind it.
    let (checker, check_media): (_, Arc<dyn MediaBackend>) = (state.clone(), media.clone());
    tokio::spawn(async move {
        let mut check = tokio::time::interval(checker.config.media_reconcile);
        check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut unannounced = HashSet::new();
        loop {
            tokio::select! {
                _ = checker.shutdown.cancelled() => return,
                _ = check.tick() => {}
            }
            if let Err(e) = reconcile(check_media.as_ref(), &checker.hub, &mut unannounced).await {
                tracing::warn!(error = %e, "checking media rooms against seats failed");
            }
        }
    });
    tokio::spawn(async move {
        loop {
            let (user, channel) = tokio::select! {
                _ = state.shutdown.cancelled() => return,
                next = ended.recv() => match next {
                    Some(seat) => seat,
                    None => return,
                },
            };
            // Back in that room already (left and rejoined): they keep their place.
            if state.hub.voice_channel_of(user) == Some(channel) {
                continue;
            }
            if let Err(e) = media.evict(&Occupant::of(user, channel)).await {
                tracing::warn!(error = %e, %user, %channel, "taking someone out of a media room failed");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_sends_what_the_rights_allow() {
        use MediaSource::*;
        let rights = |speak, share_screen, camera| MediaRights {
            join: true,
            speak,
            share_screen,
            camera,
        };
        let all = vec![Microphone, ScreenShare, ScreenShareAudio, Camera];
        assert_eq!(sources(rights(true, true, true)), all);
        assert_eq!(sources(rights(true, false, false)), vec![Microphone]);
        assert_eq!(
            sources(rights(false, true, false)),
            vec![ScreenShare, ScreenShareAudio]
        );
        assert_eq!(sources(rights(false, false, true)), vec![Camera]);
        assert!(sources(rights(false, false, false)).is_empty());
    }

    #[test]
    fn a_camera_is_taken_out_only_if_still_unannounced_at_the_next_check() {
        let (alice, bob) = (
            Occupant::of(UserId::new(), ChannelId::new()),
            Occupant::of(UserId::new(), ChannelId::new()),
        );
        let mut before = HashSet::new();
        let now = HashSet::from([alice.clone(), bob.clone()]);
        assert!(
            seen_twice(&mut before, now).is_empty(),
            "once may be a moment's gap"
        );
        // Bob's app said it again (its connection to us came back); alice's never does.
        let now = HashSet::from([alice.clone()]);
        assert_eq!(seen_twice(&mut before, now), std::slice::from_ref(&alice));
        assert!(
            seen_twice(&mut before, HashSet::from([bob])).is_empty(),
            "a new gap starts afresh"
        );
    }

    #[test]
    fn only_our_names_make_a_seat() {
        let (user, channel) = (UserId::new(), ChannelId::new());
        assert_eq!(Occupant::of(user, channel).seat(), Some((user, channel)));
        let theirs = Occupant {
            room: "lobby".into(),
            identity: user.to_string(),
        };
        assert_eq!(theirs.seat(), None);
    }

    #[test]
    fn a_credential_never_prints_its_token() {
        let c = Credential {
            url: "wss://m".into(),
            token: "hunter2-token".into(),
        };
        assert!(!format!("{c:?}").contains("hunter2"));
    }
}
