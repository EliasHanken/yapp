//! What decodes videos where the system doesn't do that apart from the app (Windows): YAPP
//! itself, started again to do nothing else. There's no file beside YAPP's own for the
//! installer or an update to know of.

use std::ffi::OsStr;
use std::process::Command;

use yapp_media_livekit::videos;
use yapp_media_livekit::videos::apart::{self, Program};

use crate::whats_new::THIS_VERSION;

/// Said to a YAPP that is to be a decoder.
const DECODES: &str = "--decode-video";
/// `1` where videos are to be tried on a system they're switched off on.
const TRY: &str = "YAPP_TRY_VIDEOS";

/// Whether videos play for everyone with Windows. They did on a real computer, but the plan
/// wants their decoder without the person's rights (slice 6) before any public server. Until the
/// founder says otherwise they're files to save there, but for those who try it.
const ON_FOR_WINDOWS: bool = false;

/// Whether they play here, or somebody can try whether they do.
const COULD_PLAY: bool = cfg!(any(target_os = "macos", windows));

/// Whether videos play here at all.
pub(crate) fn plays() -> bool {
    plays_if(std::env::var_os(TRY).as_deref())
}

/// The same, where `tried` is what's set for trying it.
fn plays_if(tried: Option<&OsStr>) -> bool {
    let is_tried = tried.is_some_and(|value| value == "1");
    COULD_PLAY && (cfg!(target_os = "macos") || ON_FOR_WINDOWS || is_tried)
}

/// Deletes what a YAPP that crashed left of the videos it played, on a thread of its own. Also
/// where they don't play this time: they may have been tried before.
pub(crate) fn sweep() {
    if COULD_PLAY {
        std::thread::spawn(videos::sweep);
    }
}

/// Whether this YAPP is a decoder, and nothing more. It's done once this returns: before it
/// reported a crash, joined the YAPP that runs, or was seen in any other way.
pub(crate) fn decoded() -> bool {
    let is_one = std::env::args_os()
        .nth(1)
        .is_some_and(|word| word == DECODES);
    if is_one {
        // Whoever asked is gone, or asked for what there isn't: nobody to tell.
        let _ = apart::decode(THIS_VERSION);
    }
    is_one
}

/// What starts one.
pub(super) fn program() -> Program {
    Program {
        start: Box::new(|| {
            let mut command = Command::new(std::env::current_exe()?);
            command.arg(DECODES);
            Ok(command)
        }),
        version: THIS_VERSION,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only somebody who means it tries it: not one whose `0` is to say no.
    #[test]
    fn only_a_one_tries_it() {
        let elsewhere = cfg!(target_os = "macos") || cfg!(windows) && ON_FOR_WINDOWS;
        for (value, tries) in [
            (None, false),
            (Some("0"), false),
            (Some(""), false),
            (Some("1"), cfg!(windows)),
        ] {
            assert_eq!(
                plays_if(value.map(OsStr::new)),
                elsewhere || tries,
                "{value:?}"
            );
        }
    }

    /// Whatever plays can crash and leave its copy, and be started without trying it then.
    #[test]
    fn where_they_can_be_tried_what_is_left_is_swept_up() {
        assert!(COULD_PLAY || !plays_if(Some(OsStr::new("1"))));
        assert_eq!(COULD_PLAY, !cfg!(target_os = "linux"));
    }
}
