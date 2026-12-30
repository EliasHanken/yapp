//! The shell's side of deleting your account (beta slice 7). Asking ends this session as
//! the server answers, so a session that ends meanwhile waits for that answer: the
//! sign-in screen then says when the account goes, not "signed out from another
//! device". Signing in again cancels it, and the chat says so once.

use std::time::Duration;

use gpui::Context;
use yapp_client_core::{ClientError, LeftHere};

use crate::shell::Shell;

/// What the sign-in screen says when the server ended the session by itself.
pub(crate) const SIGNED_OUT_ELSEWHERE: &str =
    "You were signed out: your session ended or was signed out from another device.";

/// What the sign-in screen says of what signing out left here, and how to get rid of it.
const SIGNED_IN_SINCE: &str = "You're still signed in to this account in another copy of YAPP, \
     so your messages and drafts stay on this computer. Sign out there too to delete them.";
const OPEN_ELSEWHERE: &str = "Your messages and drafts are still on this computer: this account \
     is open in another copy of YAPP. Sign out there too to delete them.";
const NOT_ALL_DELETED: &str = "YAPP couldn't delete everything on this computer. It tries again \
     the next time it starts, or you can choose Forget under Your servers.";
const MAYBE_SIGNED_IN: &str = "YAPP couldn't delete everything on this computer. You may still \
     be signed in here. Start YAPP again to see, or choose Forget under Your servers.";

/// What the sign-in screen says: `why` you were signed out, if you didn't ask to be, and
/// what's `left`.
pub(crate) fn notice(why: Option<String>, left: &Result<LeftHere, ClientError>) -> Option<String> {
    let left = match left {
        Ok(LeftHere::Nothing) => return why,
        Ok(LeftHere::SignedInSince) => SIGNED_IN_SINCE,
        Ok(LeftHere::ForAnotherClient) => OPEN_ELSEWHERE,
        Err(ClientError::NotAllDeleted(_)) => NOT_ALL_DELETED,
        Err(_) => MAYBE_SIGNED_IN,
    };
    Some(why.map_or(left.to_owned(), |why| format!("{why} {left}")))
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
    /// The answer hasn't come: it may take this account off this device.
    pub(crate) fn is_asking(self) -> bool {
        self != Leaving::No
    }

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
        self.restart_may_wait(cx);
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
        assert_eq!(notice(None, &Ok(LeftHere::Nothing)), None);
        assert_eq!(notice(why(), &Ok(LeftHere::Nothing)), why());
        for (left, said) in [
            (Ok(LeftHere::SignedInSince), SIGNED_IN_SINCE),
            (Ok(LeftHere::ForAnotherClient), OPEN_ELSEWHERE),
            (
                Err(ClientError::NotAllDeleted("why".into())),
                NOT_ALL_DELETED,
            ),
            (Err(ClientError::Closed), MAYBE_SIGNED_IN),
        ] {
            assert_eq!(notice(None, &left).as_deref(), Some(said));
            let both = format!("{SIGNED_OUT_ELSEWHERE} {said}");
            assert_eq!(notice(why(), &left), Some(both));
        }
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
