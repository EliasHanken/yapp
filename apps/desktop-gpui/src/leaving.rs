//! The shell's side of deleting your account (beta slice 7). Asking ends this session as
//! the server answers, so a session that ends meanwhile waits for that answer: the
//! sign-in screen then says when the account goes, not "signed out from another
//! device". Signing in again cancels it, and the chat says so once.

use std::time::Duration;

use gpui::Context;
use yapp_client_core::LeftHere;

use crate::shell::Shell;

/// What the sign-in screen says when the server ended the session by itself.
pub(crate) const SIGNED_OUT_ELSEWHERE: &str =
    "You were signed out: your session ended or was signed out from another device.";

/// What the sign-in screen says when signing out left something.
const STILL_HERE: &str =
    "Your messages and drafts are still on this computer: another copy of YAPP uses them.";

/// What the sign-in screen says: `why` you were signed out, if you didn't ask to be, and
/// what's `left`.
pub(crate) fn notice(why: Option<String>, left: LeftHere) -> Option<String> {
    let stays = (left == LeftHere::ForAnotherClient).then(|| STILL_HERE.to_owned());
    match (why, stays) {
        (Some(why), Some(stays)) => Some(format!("{why} {stays}")),
        (why, stays) => why.or(stays),
    }
}

/// What the chat says after signing in cancelled a deletion.
pub(crate) const WELCOME_BACK: &str = "Welcome back: your account won't be deleted.";

/// Asking to delete the account, while the answer hasn't come.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Leaving {
    #[default]
    No,
    /// Asked; `ended` once the server has ended this session meanwhile.
    Asking { ended: bool },
}

impl Leaving {
    /// The server ended this session: sign out now? Not while asking.
    fn session_ended(&mut self) -> bool {
        match self {
            Leaving::Asking { ended } => {
                *ended = true;
                false
            }
            Leaving::No => true,
        }
    }

    /// The server refused: sign out now? Only if the session ended meanwhile.
    fn refused(&mut self) -> bool {
        std::mem::take(self) == Leaving::Asking { ended: true }
    }
}

impl Shell {
    /// Settings is asking to delete the account.
    pub(crate) fn asking_to_leave(&mut self) {
        self.leaving = Leaving::Asking { ended: false };
    }

    /// The server ended this session. While deletion is being asked, it waits for the
    /// answer; otherwise this device signs out at once.
    pub(crate) fn session_ended(&mut self, cx: &mut Context<Self>) {
        if self.leaving.session_ended() {
            self.end_session(Some(SIGNED_OUT_ELSEWHERE.into()), cx);
        }
    }

    /// The account will be deleted: sign out, and the sign-in screen says `notice`.
    pub(crate) fn left(&mut self, notice: String, cx: &mut Context<Self>) {
        self.leaving = Leaving::No;
        self.end_session(Some(notice), cx);
    }

    /// The server refused: this session goes on, unless it ended meanwhile.
    pub(crate) fn stayed(&mut self, cx: &mut Context<Self>) {
        if self.leaving.refused() {
            self.end_session(Some(SIGNED_OUT_ELSEWHERE.into()), cx);
        }
    }

    /// Signing in just now cancelled a deletion: say so, once.
    pub(crate) fn welcome_back_if_staying(&mut self, cx: &mut Context<Self>) {
        if self.client.take_deletion_cancelled() {
            self.show_toast_for(WELCOME_BACK, None, Some(Duration::from_secs(10)), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signing_out_says_what_stays_and_why_if_you_didnt_ask() {
        let why = || Some(SIGNED_OUT_ELSEWHERE.to_owned());
        assert_eq!(notice(None, LeftHere::Nothing), None);
        assert_eq!(notice(why(), LeftHere::Nothing), why());
        let stays = notice(None, LeftHere::ForAnotherClient);
        assert_eq!(stays.as_deref(), Some(STILL_HERE));
        let both = notice(why(), LeftHere::ForAnotherClient).unwrap_or_default();
        assert_eq!(both, format!("{SIGNED_OUT_ELSEWHERE} {STILL_HERE}"));
    }

    #[test]
    fn a_session_ended_while_asking_waits_for_the_answer() {
        let mut leaving = Leaving::No;
        assert!(leaving.session_ended(), "not asking: sign out at once");

        let mut leaving = Leaving::Asking { ended: false };
        assert!(!leaving.session_ended(), "asking: wait for the answer");
        assert_eq!(leaving, Leaving::Asking { ended: true });
        assert!(
            leaving.refused(),
            "refused, but it ended meanwhile: sign out"
        );
        assert_eq!(leaving, Leaving::No);

        let mut leaving = Leaving::Asking { ended: false };
        assert!(!leaving.refused(), "refused: this session goes on");
        assert_eq!(leaving, Leaving::No);
    }
}
