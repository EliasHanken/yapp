//! Trying out a role: the app as someone with only that role would have it, worked out here
//! from what you can see yourself. Your list of workspaces and your powers in voice say
//! what theirs would, and nothing you press goes to the server until you stop.
//!
//! What changes something at the server is refused where every request leaves
//! (`api::Door`), but for what [`goes_anyway`] lists, and the word that a share or camera of
//! yours is on. What acts before it asks, or keeps something here to send later, says no at
//! its start with [`ClientHandle::ensure_not_trying_out`]: capturing a screen, opening the
//! camera or a microphone, sending again, a passkey's page, ending a direct connection. So
//! does the app for what only it does.

use std::sync::{Mutex, MutexGuard, PoisonError};

use reqwest::Method;
use yapp_domain::{ChannelKind, Level, RoleId, Standing, WorkspaceId};
use yapp_protocol::channel_access::LimitDto;

use crate::cache::WorkspaceView;
use crate::channel_access::Access;
use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

/// Where someone tries out a role, how they'd stand there with it, and the roles they'd hold.
struct Trial {
    workspace: WorkspaceId,
    standing: Standing,
    roles: Vec<RoleId>,
}

#[derive(Default)]
pub(crate) struct TryingOut(Mutex<Option<Trial>>);

impl TryingOut {
    fn lock(&self) -> MutexGuard<'_, Option<Trial>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn is_on(&self) -> bool {
        self.lock().is_some()
    }

    pub(crate) fn ensure_not(&self) -> Result<()> {
        match self.is_on() {
            true => Err(refusal()),
            false => Ok(()),
        }
    }

    /// The standing tried out in `workspace`, if it's there.
    pub(crate) fn standing_in(&self, workspace: WorkspaceId) -> Option<Standing> {
        let trying = self.lock();
        let there = trying.as_ref().filter(|t| t.workspace == workspace);
        there.map(|t| t.standing)
    }

    /// Make `workspaces`, yours, what they'd be: with that standing, and of the private
    /// channels only those `access` has the role open.
    pub(crate) fn show_in(&self, workspaces: &mut [WorkspaceView], access: &Access) {
        let trying = self.lock();
        let Some(trial) = trying.as_ref() else {
            return;
        };
        if let Some(w) = workspaces.iter_mut().find(|w| w.id == trial.workspace) {
            w.standing = trial.standing;
            w.channels
                .retain(|c| c.kind == ChannelKind::Public || access.opened_by(c.id, &trial.roles));
        }
    }

    /// Make `limits`, of a channel in `workspace` and as they hold for you, what they'd be.
    pub(crate) fn hold_to_limits(&self, workspace: WorkspaceId, limits: &mut [LimitDto]) {
        let trying = self.lock();
        let Some(trial) = trying.as_ref().filter(|t| t.workspace == workspace) else {
            return;
        };
        for limit in limits {
            let listed = limit.roles.iter().any(|r| trial.roles.contains(&r.id));
            limit.you_may = listed || trial.standing.level().is_at_least(Level::Admin);
        }
    }
}

/// What someone hears who tries to do something meanwhile.
pub const REFUSAL: &str = "You're trying out a role, so nothing you press does anything";

pub(crate) fn refusal() -> ClientError {
    ClientError::Refused(REFUSAL.into())
}

/// Whether a request goes out all the same: what the app says by itself, and what ends or
/// quiets something of yours that's real, such as a call you're in.
pub(crate) fn goes_anyway(method: &Method, path: &str) -> bool {
    let by_itself = [
        (Method::PUT, "/v1/account/activity"),
        // Friends see what you play as before; and that it's over must always get there.
        (Method::PUT, "/v1/account/doing"),
        (Method::PUT, "/v1/voice/ping"),
        // Playing where others see it was asked for before (`games::seats`).
        (Method::PUT, "/v1/games/seat"),
        // How it goes there, as the game says it.
        (Method::PUT, "/v1/games/seat/score"),
        (Method::POST, "/v1/voice/media-token"),
        // Listening is hearing, and the others are told that you do.
        (Method::PUT, "/v1/voice/listening"),
        // Asked again for those chosen before, and that you talk to them; choosing itself
        // is refused before it comes here (`call::aside`).
        (Method::PUT, "/v1/voice/aside"),
        (Method::PUT, "/v1/voice/aside/talking"),
        // Watching a screen is looking, and the others are told that you do.
        (Method::PUT, "/v1/voice/watching"),
        // One you watch gets a fresh screen. It doesn't begin with this alone: the app asks
        // first (`call::terminals`).
        (Method::PUT, "/v1/voice/terminal/watching"),
    ];
    let your_own = [
        (Method::PATCH, "/v1/voice"),
        (Method::DELETE, "/v1/voice"),
        (Method::DELETE, "/v1/games/seat"),
        (Method::DELETE, "/v1/voice/share"),
        (Method::DELETE, "/v1/voice/second-share"),
        (Method::DELETE, "/v1/voice/only-sound"),
        (Method::DELETE, "/v1/voice/listening"),
        (Method::DELETE, "/v1/voice/watching"),
        (Method::DELETE, "/v1/voice/aside"),
        (Method::DELETE, "/v1/voice/ask"),
        (Method::DELETE, "/v1/voice/camera"),
        (Method::DELETE, "/v1/voice/terminal"),
        (Method::DELETE, "/v1/voice/terminal/watching"),
        (Method::DELETE, "/v1/sessions/current"),
    ];
    let mut listed = by_itself.iter().chain(&your_own);
    // The call you're in goes direct, and back, by itself.
    let direct = path.starts_with("/v1/calls/") && path.ends_with("/signal");
    // What's read is read, whoever it's looked at as.
    // A call goes on through a restart of the server; the app asks only for the seat it had.
    let of_a_channel = [
        (Method::POST, "/call/decline"),
        (Method::PUT, "/read"),
        (Method::PUT, "/voice/reclaim"),
    ];
    let mut of_a_channel = of_a_channel.iter();
    // One you share goes on over a new connection, and one you watch gets a fresh screen.
    // Neither begins with these alone: the app asks first (`call::terminals`).
    let of_a_terminal = || match path.strip_prefix("/v1/voice/terminal/") {
        Some(rest) if *method == Method::PUT => {
            rest.starts_with("shares/") || rest.ends_with("/watch")
        }
        Some(rest) => *method == Method::DELETE && rest.ends_with("/watch"),
        None => false,
    };
    listed.any(|(m, p)| m == method && *p == path)
        || direct && *method == Method::POST
        || path.starts_with("/v1/channels/")
            && of_a_channel.any(|(m, end)| m == method && path.ends_with(end))
        || of_a_terminal()
}

impl ClientHandle {
    /// See `workspace` as someone who stands at `standing` there and holds `roles` would, until
    /// [`stop_trying_out`](Self::stop_trying_out). Meanwhile what would change something
    /// is refused here ([`ClientError::Refused`]), but for reading, leaving and muting
    /// yourself in a call, and signing out. What you share in one goes on until you stop
    /// it; a terminal that asks to be shared is turned away.
    /// [`workspaces`](Self::workspaces) says it at once.
    pub fn try_out(&self, workspace: WorkspaceId, standing: Standing, roles: Vec<RoleId>) {
        *self.shared.api.trying_out().lock() = Some(Trial {
            workspace,
            standing,
            roles,
        });
        crate::call::terminals::trying_out(&self.shared);
    }

    /// Yours again. What you had sent or finished before, and was still waiting, goes now.
    pub fn stop_trying_out(&self) {
        *self.shared.api.trying_out().lock() = None;
        self.shared.outbox_wake.notify_one();
        self.shared.waits.wake.notify_one();
        self.shared.inbox.try_again();
    }

    /// Refuse, in words to show, while you try out a role: before anything is captured,
    /// recorded or kept to send.
    pub fn ensure_not_trying_out(&self) -> Result<()> {
        self.shared.api.trying_out().ensure_not()
    }

    pub fn is_trying_out(&self) -> bool {
        self.shared.api.trying_out().is_on()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reading_a_call_you_are_in_and_signing_out_go_on_meanwhile() {
        for (method, path) in [
            (Method::DELETE, "/v1/voice"),
            (Method::PUT, "/v1/games/seat"),
            (Method::PUT, "/v1/games/seat/score"),
            (Method::DELETE, "/v1/games/seat"),
            (Method::PATCH, "/v1/voice"),
            (Method::DELETE, "/v1/voice/share"),
            (Method::DELETE, "/v1/voice/second-share"),
            (Method::DELETE, "/v1/voice/only-sound"),
            (Method::PUT, "/v1/voice/listening"),
            (Method::DELETE, "/v1/voice/listening"),
            (Method::PUT, "/v1/voice/watching"),
            (Method::DELETE, "/v1/voice/watching"),
            (Method::DELETE, "/v1/voice/terminal"),
            (Method::PUT, "/v1/voice/terminal/shares/01900000"),
            (Method::PUT, "/v1/voice/terminal/watching"),
            (Method::DELETE, "/v1/voice/terminal/watching"),
            (Method::PUT, "/v1/voice/terminal/01900000/watch"),
            (Method::DELETE, "/v1/voice/terminal/01900000/watch"),
            (Method::POST, "/v1/channels/01900000/call/decline"),
            (Method::POST, "/v1/calls/01900000/signal"),
            (Method::PUT, "/v1/channels/01900000/read"),
            (Method::PUT, "/v1/channels/01900000/voice/reclaim"),
            (Method::PUT, "/v1/channels/01900000/threads/01900001/read"),
            (Method::DELETE, "/v1/sessions/current"),
        ] {
            assert!(goes_anyway(&method, path), "{method} {path}");
        }
        for (method, path) in [
            (Method::PUT, "/v1/channels/01900000/voice"),
            (Method::PUT, "/v1/workspaces/01900000/games"),
            (Method::PUT, "/v1/voice/share"),
            (Method::PUT, "/v1/voice/second-share"),
            (Method::PUT, "/v1/voice/only-sound"),
            (Method::PUT, "/v1/voice/camera"),
            (Method::POST, "/v1/voice/sound"),
            (Method::POST, "/v1/voice/reaction"),
            (Method::POST, "/v1/workspaces/01900000/sounds"),
            (Method::PATCH, "/v1/workspaces/01900000/sounds/01900000"),
            (Method::DELETE, "/v1/workspaces/01900000/sounds/01900000"),
            (Method::PUT, "/v1/workspaces/01900000/soundboard"),
            (Method::PUT, "/v1/voice/terminal"),
            (Method::DELETE, "/v1/voice/terminal/watchers"),
            (Method::DELETE, "/v1/voice/terminal/watchers/01900000"),
            (Method::POST, "/v1/account/passkeys/pages"),
            (Method::POST, "/v1/account/passkeys/finish"),
            (Method::POST, "/v1/account/passkeys/01900000/remove"),
            (Method::DELETE, "/v1/workspaces/01900000"),
            (Method::POST, "/v1/channels/01900000/messages"),
            (Method::POST, "/v1/channels/01900000/events"),
            (Method::PUT, "/v1/channels/01900000/events/01900000"),
            (
                Method::PUT,
                "/v1/channels/01900000/events/01900000/interest",
            ),
            (
                Method::PUT,
                "/v1/channels/01900000/events/01900000/going/2027-01-08",
            ),
            (
                Method::DELETE,
                "/v1/channels/01900000/events/01900000/reminder",
            ),
            (Method::DELETE, "/v1/channels/01900000/call/decline"),
            (Method::POST, "/v1/channels/01900000/call/ring/01900000"),
            (Method::PUT, "/v1/channels/01900000/unread"),
            (Method::DELETE, "/v1/sessions/01900000"),
            (Method::PATCH, "/v1/account/profile"),
            (Method::PUT, "/v1/account/direct-settings"),
        ] {
            assert!(!goes_anyway(&method, path), "{method} {path}");
        }
    }
}
