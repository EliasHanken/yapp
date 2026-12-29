//! "You can't share in this call": what you were refused in a call is said for as long as
//! it's so, and, once the app knows that it goes by roles, by whom it may be done.

use yapp_domain::ChannelUse;

use crate::errors::sentence;
use crate::shell::Shell;

pub(crate) const NO_SHARE: &str = "You can't share in this call.";
pub(crate) const NO_CAMERA: &str = "You can't turn your camera on in this call.";
pub(crate) const NO_TERMINAL: &str = "You can't share a terminal in this call.";

/// Whom `what` is for, in as few words as [`ShareError::NotAllowed`] has.
///
/// [`ShareError::NotAllowed`]: yapp_client_core::call::ShareError::NotAllowed
fn by_role(what: ChannelUse) -> String {
    match what {
        ChannelUse::Share => "Only some roles may share here.".to_owned(),
        _ => sentence(&what.refusal()),
    }
}

/// `note` as it stands now, if it's `refused` or what that came to: your roles `may` do
/// `what` in the call you're in, or not (`None`: you're in none).
fn stands(
    note: Option<String>,
    refused: &str,
    what: ChannelUse,
    may: Option<bool>,
) -> Option<String> {
    let only_some = by_role(what);
    let said = note.as_deref()?;
    let by_role = said == only_some;
    if said != refused && !by_role {
        return note;
    }
    match may {
        Some(false) => Some(only_some),
        // Something else said no, or the news about your roles isn't here yet.
        Some(true) if !by_role => note,
        Some(true) | None => None,
    }
}

impl Shell {
    /// Your roles, the channels or the call may have changed.
    pub(crate) fn refusals_follow_the_call(&mut self) {
        let in_call = self.client.voice_here().is_some();
        for (note, refused, what) in [
            (&mut self.your_share.note, NO_SHARE, ChannelUse::Share),
            (
                &mut self.your_second_share.note,
                NO_SHARE,
                ChannelUse::Share,
            ),
            (&mut self.your_sound.note, NO_SHARE, ChannelUse::Share),
            (&mut self.your_camera.note, NO_CAMERA, ChannelUse::Camera),
            (&mut self.terminals.note, NO_TERMINAL, ChannelUse::Share),
        ] {
            if note.is_some() {
                let may = in_call.then(|| self.client.may_here(what));
                *note = stands(note.take(), refused, what, may);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use yapp_client_core::call::ShareError;

    use super::*;

    #[test]
    fn a_refusal_is_said_while_its_so() {
        let then = |note: &str, may| stands(Some(note.into()), NO_SHARE, ChannelUse::Share, may);
        let only_some = "Only some roles may share here.";
        let refused_at_once = crate::share::start_error(&ShareError::NotAllowed);
        assert_eq!(refused_at_once.as_deref(), Some(only_some), "it goes too");
        assert_eq!(
            then(NO_SHARE, Some(true)).as_deref(),
            Some(NO_SHARE),
            "not known why"
        );
        assert_eq!(then(NO_SHARE, Some(false)).as_deref(), Some(only_some));
        assert_eq!(then(only_some, Some(false)).as_deref(), Some(only_some));
        assert_eq!(then(only_some, Some(true)), None, "you may again");
        assert_eq!(then(NO_SHARE, None), None, "nor without a call");
        assert_eq!(then(only_some, None), None);
        let other = "Your share stopped: the window closed or the screen went away.";
        assert_eq!(then(other, None).as_deref(), Some(other));
        assert_eq!(stands(None, NO_SHARE, ChannelUse::Share, Some(false)), None);
    }
}
