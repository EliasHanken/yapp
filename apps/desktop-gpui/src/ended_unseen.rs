//! What of you others saw or could read in the call and that ended because the app went from
//! your sight ([`PutAway`]): your camera, your share, your terminal. A lock may end all of
//! them, and you read that once when you're back, in one sentence. None comes back by
//! itself.

use yapp_protocol::share::ShareSlot;

use crate::lifecycle::PutAway;

/// Something of yours that others see in the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Shown {
    Camera,
    Share,
    /// The second of two shares.
    SecondShare,
    Terminal,
    /// Only the sound of a program.
    Sound,
}

impl Shown {
    pub(crate) fn share(slot: ShareSlot) -> Self {
        match slot {
            ShareSlot::First => Shown::Share,
            ShareSlot::Second => Shown::SecondShare,
        }
    }
}

/// What ended so, and why, until you close it or turn it on again.
#[derive(Debug, Default)]
pub(crate) struct EndedUnseen {
    /// Being ended. That it did is said only once it's true.
    ending: Vec<(Shown, PutAway)>,
    ended: Vec<(Shown, PutAway)>,
}

impl EndedUnseen {
    /// `what` was on or on its way, and is being ended as the app went `away`.
    pub(crate) fn ending(&mut self, what: Shown, away: PutAway) {
        forget(&mut self.ending, what);
        self.ending.push((what, away));
    }

    /// `what` is off now. Returns whether it was for this, which is then said here.
    pub(crate) fn ended(&mut self, what: Shown) -> bool {
        let Some(at) = self.ending.iter().position(|(ending, _)| *ending == what) else {
            return false;
        };
        forget(&mut self.ended, what);
        self.ended.push(self.ending.remove(at));
        true
    }

    /// `what` never got to be on.
    pub(crate) fn never_was(&mut self, what: Shown) {
        forget(&mut self.ending, what);
    }

    /// You turned `what` on again, so you know.
    pub(crate) fn on_again(&mut self, what: Shown) {
        forget(&mut self.ended, what);
    }

    pub(crate) fn close(&mut self) {
        self.ended.clear();
    }

    /// What to tell you: a sentence for each reason, which is nearly always one.
    pub(crate) fn note(&self) -> Option<String> {
        let mut reasons: Vec<PutAway> = Vec::new();
        for (_, away) in &self.ended {
            if !reasons.contains(away) {
                reasons.push(*away);
            }
        }
        let of = |away: &PutAway| {
            let ended = self.ended.iter().filter(|(_, why)| why == away);
            let mut what: Vec<Shown> = ended.map(|(what, _)| *what).collect();
            what.sort();
            sentence(&what, *away)
        };
        let said: Vec<String> = reasons.iter().map(of).collect();
        (!said.is_empty()).then(|| said.join(" "))
    }
}

fn forget(list: &mut Vec<(Shown, PutAway)>, what: Shown) {
    list.retain(|(listed, _)| *listed != what);
}

/// That `what`, in order, ended because the app went `away`.
fn sentence(what: &[Shown], away: PutAway) -> String {
    let when = when(away);
    match what {
        [Shown::Camera] => format!("Your camera turned off {when}."),
        [Shown::Terminal] => format!(
            "Your terminal stopped being shared {when}. To share it again, exit it and run \
             yapp-term."
        ),
        _ => {
            let names: Vec<&str> = what.iter().map(|what| name(*what)).collect();
            let names = match names.as_slice() {
                [first @ .., last] if !first.is_empty() => {
                    format!("{} and {last}", first.join(", "))
                }
                names => names.concat(),
            };
            format!("Your {names} stopped {when}.")
        }
    }
}

fn name(what: Shown) -> &'static str {
    match what {
        Shown::Camera => "camera",
        Shown::Share => "screen share",
        Shown::SecondShare => "second screen share",
        Shown::Terminal => "shared terminal",
        Shown::Sound => "shared sound",
    }
}

fn when(away: PutAway) -> &'static str {
    match away {
        PutAway::WindowClosed => "when you closed the window",
        PutAway::ScreenLocked => "when the screen locked",
        PutAway::Asleep => "when the computer or its screen went to sleep",
        PutAway::SwitchedUser => "when you switched users or disconnected",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is said once all of `what` ended so.
    fn said(what: &[(Shown, PutAway)]) -> String {
        let mut unseen = EndedUnseen::default();
        for (what, away) in what {
            unseen.ending(*what, *away);
        }
        for (what, _) in what {
            assert!(unseen.ended(*what));
        }
        unseen.note().expect("said")
    }

    #[test]
    fn what_one_lock_ended_is_one_sentence() {
        use Shown::*;
        let by_lock = |what: &[Shown]| {
            let what: Vec<_> = (what.iter())
                .map(|what| (*what, PutAway::ScreenLocked))
                .collect();
            said(&what)
        };
        for (what, says) in [
            (
                &[Camera][..],
                "Your camera turned off when the screen locked.",
            ),
            (
                &[Share],
                "Your screen share stopped when the screen locked.",
            ),
            (
                &[Terminal],
                "Your terminal stopped being shared when the screen locked. To share it again, \
                 exit it and run yapp-term.",
            ),
            (
                &[Share, Camera],
                "Your camera and screen share stopped when the screen locked.",
            ),
            (
                &[Terminal, Share, Camera],
                "Your camera, screen share and shared terminal stopped when the screen locked.",
            ),
            (
                &[Sound],
                "Your shared sound stopped when the screen locked.",
            ),
            (
                &[Sound, Share],
                "Your screen share and shared sound stopped when the screen locked.",
            ),
        ] {
            assert_eq!(by_lock(what), says);
        }
    }

    #[test]
    fn each_says_what_really_ended_it() {
        let both = said(&[
            (Shown::Camera, PutAway::WindowClosed),
            (Shown::Share, PutAway::Asleep),
        ]);
        assert_eq!(
            both,
            "Your camera turned off when you closed the window. Your screen share stopped when \
             the computer or its screen went to sleep."
        );
    }

    #[test]
    fn its_said_once_it_ended_until_its_closed_or_on_again() {
        let mut unseen = EndedUnseen::default();
        assert!(!unseen.ended(Shown::Share), "you stopped it");
        unseen.ending(Shown::Camera, PutAway::ScreenLocked);
        unseen.ending(Shown::Share, PutAway::ScreenLocked);
        unseen.ending(Shown::Terminal, PutAway::ScreenLocked);
        assert_eq!(unseen.note(), None, "not yet");
        assert!(unseen.ended(Shown::Camera) && unseen.ended(Shown::Share));
        unseen.never_was(Shown::Terminal);
        assert!(!unseen.ended(Shown::Terminal));
        unseen.on_again(Shown::Camera);
        let note = unseen.note().expect("the share");
        assert!(note.starts_with("Your screen share stopped"), "{note}");
        unseen.close();
        assert_eq!(unseen.note(), None);
        assert!(!unseen.ended(Shown::Share), "said already");
    }
}
