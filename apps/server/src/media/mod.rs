//! The media service (M2a slice 2), as a port: YAPP's rules for voice media live here,
//! and a [`MediaBackend`] adapter carries them out on a particular media server.
//!
//! The app server decides who may be in which room (a voice seat, see [`crate::voice`])
//! and what they may send there ([`MediaRights`]); the media server carries the audio
//! and the shares. Taking a seat hands out a short-lived pass into that channel's room
//! only, listing the sources it may publish. When a seat ends, for whatever reason, the
//! person is taken out of the room, so a pass outliving the seat doesn't keep them in;
//! and every room is checked against the seats now and then, which also retries what
//! failed.
//!
//! Adapters: [`livekit`] (ADR-0009). Our own SFU on str0m would be another
//! (docs/research/own-sfu.md); nothing outside an adapter names a media server.

pub mod livekit;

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

    /// Everyone connected to any room, as the media server sees it.
    fn occupants(&self) -> BoxFuture<'_, anyhow::Result<Vec<Occupant>>>;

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
pub async fn reconcile(media: &dyn MediaBackend, hub: &Hub) -> anyhow::Result<()> {
    for who in media.occupants().await? {
        let seated = who
            .seat()
            .is_some_and(|(user, channel)| hub.voice_channel_of(user) == Some(channel));
        if !seated {
            media.evict(&who).await?;
        }
    }
    Ok(())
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
        loop {
            tokio::select! {
                _ = checker.shutdown.cancelled() => return,
                _ = check.tick() => {}
            }
            if let Err(e) = reconcile(check_media.as_ref(), &checker.hub).await {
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
