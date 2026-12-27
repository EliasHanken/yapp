//! Terminals shared in your call (`terminal.v1`,
//! docs/plans/2026-12-22-terminal-sharing.md): you share one that `yapp-term` runs in
//! ([`sharing`]) and see it as they do ([`yours`]), and watch others' ([`watching`]). The server says who shares and who
//! watches; what is on a terminal goes through the call's media server only, from the
//! sharer's app to those the server lists.

mod sharing;
mod watching;
mod yours;

use std::collections::HashSet;
use std::sync::Arc;

use tokio::task::JoinHandle;
use yapp_domain::{ChannelUse, TerminalId, UserId};
use yapp_terminal::View;

#[cfg(feature = "testing")]
pub use sharing::PretendAnswers;
pub use watching::TerminalWatch;
pub(super) use watching::received;
pub(crate) use watching::unwatched;

use super::{BoxFuture, CallError};
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// The way a call carries packets of a terminal to people in it ([`super::Call::packets`]).
pub trait PacketLine: Send + Sync {
    /// Send `packet` to the people `to` names, by the media server's names for them, and to
    /// nobody else; there is always someone. In order, and without loss while the
    /// connection holds. Done once it's on its way: whoever sends waits for that before the
    /// next, so nothing piles up on a slow network.
    fn send(&self, packet: Vec<u8>, to: Vec<String>) -> BoxFuture<'static, Result<(), CallError>>;
}

/// Your terminal in the call, as far as sharing it got.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum YourTerminal {
    #[default]
    Off,
    /// `yapp-term` runs in one and waits for your answer. Nobody sees it.
    Asking,
    /// You said yes, and the server is being asked. Nobody sees it yet.
    Starting,
    /// Everyone in `watchers` sees it.
    On {
        /// Who watches, as the server last said.
        watchers: Vec<UserId>,
    },
    /// You stopped: screens are being cleared.
    Stopping,
    Stopped(TerminalStop),
}

/// Why your terminal is no longer shared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalStop {
    You,
    /// The shell in it ended, or its window closed.
    ShellEnded,
    /// You left the call or moved.
    Left,
    /// The connection to our server dropped: it couldn't say any more who may see it.
    ServerLost,
    /// The server ended the share, as it does with a time-out.
    TakenAway,
    /// You may not share one in this call.
    NotAllowed,
    /// The server or the call couldn't do it; why, in words.
    Failed(String),
}

/// Everything about terminals in your call.
#[derive(Debug, Default)]
pub(crate) struct Terminals {
    watching: watching::Watching,
    sharing: sharing::Sharing,
}

/// Follow the call with both parts, from the client's start to its end.
pub(crate) fn start(sh: &Arc<Shared>) -> Vec<JoinHandle<()>> {
    vec![
        crate::spawning::spawn(watching::run(sh.clone())),
        crate::spawning::spawn(sharing::run(sh.clone())),
    ]
}

/// The call carries packets by `line` from now on (`None`: there is no call, or its
/// connection dropped). Said again when its connection was replaced.
pub(super) fn line_is(sh: &Shared, line: Option<Arc<dyn PacketLine>>) {
    watching::connected(sh, line.is_some());
    sh.calls.terminals.sharing.line_is(line);
}

/// You try out a role from now on: a terminal of yours that asks is turned away.
pub(crate) fn trying_out(sh: &Shared) {
    sh.calls.terminals.sharing.trying_out();
}

/// The server says that `watchers` watch your share `id`, of whom `fresh` need a full
/// screen.
pub(crate) fn listed(sh: &Shared, id: TerminalId, watchers: Vec<UserId>, fresh: Vec<UserId>) {
    sh.calls.terminals.sharing.listed(id, watchers, fresh);
}

/// The terminal `user` shares in the call this device is in, as the server says now;
/// `None` too while there's no connection to it.
fn shared_by(sh: &Shared, user: UserId) -> Option<TerminalId> {
    let room = here(sh)?;
    let seat = sh.voice.of(user).filter(|seat| seat.channel_id == room)?;
    Some(seat.terminal?.id)
}

/// The room this device is in, while the server can tell us about it.
fn here(sh: &Shared) -> Option<yapp_domain::ChannelId> {
    let online = *sh.state.borrow() == crate::client::ConnectionState::Online;
    sh.voice.here().filter(|_| online)
}

impl ClientHandle {
    /// Watch the terminal `user` shares in your call: its screen comes to
    /// [`Self::with_terminal`], and every change with
    /// [`ClientEvent::TerminalScreen`]. Forgotten, screen and all, when the share ends or
    /// is another one, when either of you leaves, and when the server can't be reached.
    /// They see that you watch, so none is opened while you try out a role.
    pub fn watch_terminal(&self, user: UserId) {
        if !self.is_trying_out() {
            watching::watch(&self.shared, user);
        }
    }

    /// Stop watching `user`'s terminal.
    pub fn unwatch_terminal(&self, user: UserId) {
        watching::unwatch(&self.shared, user);
    }

    /// The people whose terminals you watch, or tried to.
    pub fn watched_terminals(&self) -> HashSet<UserId> {
        self.shared.calls.terminals.watching.users()
    }

    /// How watching `user`'s terminal goes; `None` if you don't. Your own is there for you
    /// all the while it's shared.
    pub fn terminal_watch(&self, user: UserId) -> Option<TerminalWatch> {
        let terminals = &self.shared.calls.terminals;
        match user == self.shared.user.id {
            true => terminals.sharing.watch(),
            false => terminals.watching.state(user),
        }
    }

    /// Reads the screen of `user`'s terminal, which you watch, as it is now; or of your own,
    /// just as those who watch it have it.
    pub fn with_terminal<R>(&self, user: UserId, read: impl FnOnce(&View) -> R) -> Option<R> {
        let terminals = &self.shared.calls.terminals;
        match user == self.shared.user.id {
            true => terminals.sharing.read(read),
            false => terminals.watching.read(user, read),
        }
    }

    /// Whether a terminal of yours could be shared in your call now: the call is up, the
    /// server knows of terminals, you may share here, and none asks or is shared yet. The
    /// server has the last word; this is so the app offers it only where it would work.
    pub fn may_start_terminal(&self) -> bool {
        self.call_state() == super::CallState::Connected && self.may_start_terminal_once_up()
    }

    /// The same, but for the call being up: whether one could be shared once it is.
    pub fn may_start_terminal_once_up(&self) -> bool {
        let sh = &self.shared;
        here(sh).is_some()
            && sh
                .server_terminal
                .load(std::sync::atomic::Ordering::Relaxed)
            && !(self.microphone_held_back()).is_some_and(|held| held.holds_back_all())
            && self.may_here(ChannelUse::Share)
            && matches!(
                self.your_terminal(),
                YourTerminal::Off | YourTerminal::Stopped(_)
            )
    }

    /// Pretend the last connection said whether the server knows of terminals, as `ready`
    /// would, for an app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_terminals(&self, has: bool) {
        (self.shared.server_terminal).store(has, std::sync::atomic::Ordering::Relaxed);
    }

    /// Your own terminal in the call ([`ClientEvent::TerminalChanged`]).
    pub fn your_terminal(&self) -> YourTerminal {
        self.shared.calls.terminals.sharing.state()
    }

    /// `yapp-term` runs in `terminal` and asks to share it. If you're in a call and share
    /// none, [`Self::your_terminal`] asks you ([`YourTerminal::Asking`]); otherwise it's
    /// told why not.
    pub fn offer_terminal(&self, terminal: yapp_terminal::local::Terminal) {
        sharing::offer(&self.shared, terminal);
    }

    /// Yes: share the terminal that asks ([`YourTerminal::Asking`]) with everyone in the
    /// call who opens it. Only ever from the person's own action.
    pub fn share_terminal(&self) {
        self.shared.calls.terminals.sharing.say_yes();
    }

    /// Stop sharing your terminal, or don't share the one that asks. The screens of those
    /// who watch go blank; the shell goes on.
    pub fn stop_terminal(&self) {
        self.shared.calls.terminals.sharing.say_stop();
    }

    /// Pretend that `user` in your call shares a terminal which you watch, and that these
    /// `packets` came from it, for an app's tests without a call.
    #[cfg(feature = "testing")]
    pub fn pretend_terminal(&self, user: UserId, packets: Vec<Vec<u8>>) {
        watching::pretend(&self.shared, user, packets);
    }

    /// Pretend there's a call engine that can begin to watch a terminal, for an app's tests:
    /// it then counts as watched, and nothing comes of it.
    #[cfg(feature = "testing")]
    pub fn pretend_terminals_can_be_watched(&self) {
        watching::pretend_begins(&self.shared);
    }

    /// Pretend that these `packets` left for those who watch your terminal, which is shared
    /// ([`Self::pretend_your_terminal`]), for an app's tests.
    #[cfg(feature = "testing")]
    pub fn pretend_your_screen(&self, packets: Vec<Vec<u8>>) {
        for packet in packets {
            sharing::seen(&self.shared, &packet);
        }
    }

    /// Pretend that sharing your terminal got this far, for an app's tests.
    #[cfg(feature = "testing")]
    pub fn pretend_your_terminal(&self, state: YourTerminal) {
        sharing::set(&self.shared, state);
    }

    /// Hears what you answer about your terminal from now on, for an app's tests without a
    /// call.
    #[cfg(feature = "testing")]
    pub fn pretend_answers(&self) -> PretendAnswers {
        sharing::answers(&self.shared)
    }
}

fn changed(sh: &Shared, event: ClientEvent) {
    let _ = sh.events.send(event);
}
