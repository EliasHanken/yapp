//! How loud the sound of someone's shares plays for you. On your side only, kept per
//! person on this device, and apart from how loud their voice is. Playing it is the
//! engine's ([`super::Call::set_share_volume`]).

use yapp_domain::UserId;

use super::CallCommand;
use crate::client::ClientHandle;
use crate::engine::Shared;

/// How loud the sound of a share plays, in percent of how it was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShareVolume(u8);

impl ShareVolume {
    pub const SILENT: ShareVolume = ShareVolume(0);
    pub const FULL: ShareVolume = ShareVolume(100);

    /// `percent`, 100 at most: louder than sent would only distort.
    pub fn new(percent: u8) -> Self {
        ShareVolume(percent.min(Self::FULL.0))
    }

    /// From 0 to 100.
    pub fn percent(self) -> u8 {
        self.0
    }
}

/// Somewhat below how it was sent: games and films are loud next to people talking.
impl Default for ShareVolume {
    fn default() -> Self {
        ShareVolume(70)
    }
}

/// The preference that keeps it for `user`.
fn pref(user: UserId) -> String {
    format!("voice.share_volume.{user}")
}

impl ClientHandle {
    /// How loud the sound of `user`'s shares plays on this device (70 % until you change
    /// it). You hear a share only while you watch it.
    pub fn share_volume(&self, user: UserId) -> ShareVolume {
        chosen(&self.shared, user)
    }

    /// Play the sound of `user`'s shares at `volume`: kept on this device, and applied at
    /// once to one you watch.
    pub fn set_share_volume(&self, user: UserId, volume: ShareVolume) {
        let sh = &self.shared;
        sh.calls.set_share_volume(user, volume);
        let kept = volume.percent().to_string();
        if let Err(e) = sh.cache.queue_pref(&pref(user), &kept) {
            tracing::warn!(error = %e, "couldn't keep a share's volume");
        }
        sh.calls.command(CallCommand::Follow);
    }
}

/// Your choice for `user`, as set this run or kept from an earlier one.
pub(crate) fn chosen(sh: &Shared, user: UserId) -> ShareVolume {
    if let Some(volume) = sh.calls.share_volume(user) {
        return volume;
    }
    let stored = sh.cache.pref(&pref(user)).ok().flatten();
    let volume = (stored.and_then(|kept| kept.parse().ok()))
        .map_or_else(ShareVolume::default, ShareVolume::new);
    sh.calls.remember_share_volume(user, volume)
}
