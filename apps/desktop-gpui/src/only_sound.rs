//! Sharing only the sound of a program into your call (#714), without a picture: what it's
//! called, what you're told of it, and starting and stopping one. Which program is picked in
//! `only_sound/picker.rs`; that you share is said by `one_sign.rs`, with everything else that
//! goes out; what others do with it is `listen_together.rs`.

use gpui::{AnyElement, AppContext as _, Context, Window};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{
    OnlySound, OnlySoundSupport, ProgramSound, ShareError, ShareStop, Unheard,
};
use yapp_domain::{ChannelId, ChannelUse};

use crate::call_refusals::NO_SHARE;
use crate::ended_unseen::{EndedUnseen, Shown};
use crate::share_picker::SharePickerDialog;
use crate::shell::{ModalKind, Shell};

mod picker;

pub(crate) use picker::{SoundPickerDialog, SoundPickerEvent, TITLE};

/// What it's called where it's offered.
pub(crate) const LABEL: &str = "Share only sound…";
/// The same while you share one already: it takes its place.
pub(crate) const ANOTHER: &str = "Share another program's sound…";
pub(crate) const STOP: &str = "Stop sharing the sound";

const OLD_SERVER: &str = "This server needs an update before anyone can share only sound.";

/// "the sound of Spotify".
pub(crate) fn the_sound_of(name: Option<&str>) -> String {
    match name {
        Some(name) => format!("the sound of {name}"),
        None => "a program's sound".to_owned(),
    }
}

fn named(program: &ProgramSound) -> String {
    the_sound_of(program.name.as_deref())
}

/// Whether to offer it in the call you're in: your role may share and speak there. Where
/// this computer or the server can't, that's said once it's opened.
pub(crate) fn offered(client: &ClientHandle) -> bool {
    client.voice_here().is_some()
        && client.may_here(ChannelUse::Share)
        && client.may_here(ChannelUse::Speak)
}

/// Why none can be shared from here, if so.
pub(crate) fn why_not(client: &ClientHandle) -> Option<String> {
    match client.only_sound_support() {
        OnlySoundSupport::NotHere(why) => Some(why),
        OnlySoundSupport::Here => (!client.can_share_only_sound()).then(|| OLD_SERVER.to_owned()),
    }
}

/// Why the others don't hear the sound you share, or that they do though you don't: on the
/// sign and in its menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trouble {
    CantSpeak,
    OutputOff,
    OnlyByYou,
    NothingComes,
}

impl Trouble {
    /// Of a sound that's on; the first that would have to change comes first.
    pub(crate) fn of(sound: &OnlySound) -> Option<Trouble> {
        let OnlySound::On {
            silenced, unheard, ..
        } = sound
        else {
            return None;
        };
        match (silenced, unheard) {
            (true, _) => Some(Trouble::CantSpeak),
            (_, Some(Unheard::OutputOff)) => Some(Trouble::OutputOff),
            (_, Some(Unheard::OnlyByYou)) => Some(Trouble::OnlyByYou),
            (_, Some(Unheard::NothingComes)) => Some(Trouble::NothingComes),
            (false, None) => None,
        }
    }

    /// In a sentence, for the pointer and a screen reader.
    pub(crate) fn short(self) -> &'static str {
        match self {
            Trouble::CantSpeak => "Its sound isn't sent while you can't speak here.",
            Trouble::OutputOff => "The others hear nothing now: this computer's sound is off.",
            Trouble::OnlyByYou => "Your Mac is muted, but others can still hear it.",
            Trouble::NothingComes => "The others may hear nothing of it.",
        }
    }

    /// In the slim line, in few words: [`Self::short`] is under the pointer.
    pub(crate) fn brief(self) -> &'static str {
        match self {
            Trouble::CantSpeak => "Its sound isn't sent",
            Trouble::OutputOff => "The others hear nothing",
            Trouble::OnlyByYou => "Others can still hear it",
            Trouble::NothingComes => "The others may hear nothing",
        }
    }

    /// In the sign's menu: what to do about it.
    pub(crate) fn whole(self) -> &'static str {
        match self {
            Trouble::CantSpeak => {
                "Its sound isn't sent while you can't speak here. It comes back when you can."
            }
            Trouble::OutputOff => {
                "The others hear nothing now, and this computer's sound is off or all the way down. \
                 Turn it up to be heard. They may hear it all the same later on. Only Stop ends it."
            }
            Trouble::OnlyByYou => {
                "Your Mac is muted or turned all the way down, but others can still hear the program. \
                 Only Stop ends it."
            }
            Trouble::NothingComes if cfg!(target_os = "windows") => {
                "The others may hear nothing of it. Windows gives YAPP only silence, as it can with \
                 a wireless headset: try another output in Windows' sound settings. It may also \
                 just play nothing now."
            }
            Trouble::NothingComes => {
                "The others may hear nothing of it. YAPP may not be allowed to record sound: \
                 look in System Settings, Privacy & Security, Screen & System Audio Recording. \
                 It may also just play nothing now."
            }
        }
    }

    /// Whether what's to do about it is in the system's settings.
    pub(crate) fn in_settings(self) -> bool {
        self == Trouble::NothingComes
    }
}

/// Where macOS lists the apps that may record sound.
pub(crate) const SOUND_RECORDING_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

/// The sound you share as the app follows it.
#[derive(Debug, Default)]
pub(crate) struct YourSound {
    /// As last seen, to tell what changed.
    seen: OnlySound,
    /// Why it stopped or couldn't start, until you close it or share again.
    pub note: Option<String>,
}

impl YourSound {
    /// Yours is `now`: say why if it stopped by itself or couldn't start, unless that's for
    /// `unseen` to say.
    pub(crate) fn changed(&mut self, now: OnlySound, unseen: &mut EndedUnseen) {
        // The same news may come more than once; what it was before is known only the first time.
        if now == self.seen {
            return;
        }
        match &now {
            OnlySound::Stopped(_) if unseen.ended(Shown::Sound) => self.note = None,
            OnlySound::Starting(_) | OnlySound::On { .. } => {
                self.note = None;
                unseen.on_again(Shown::Sound);
            }
            _ => self.note = note(&self.seen, &now).or(self.note.take()),
        }
        self.seen = now;
    }
}

/// What to tell you when yours went from `before` to `now`. Nothing when you stopped it
/// yourself, or left the call.
fn note(before: &OnlySound, now: &OnlySound) -> Option<String> {
    let OnlySound::Stopped(stop) = now else {
        return None;
    };
    let sound = before.of().map_or_else(|| the_sound_of(None), named);
    Some(match stop {
        ShareStop::You | ShareStop::Left => return None,
        ShareStop::Failed(why) if !matches!(before, OnlySound::On { .. }) => {
            couldnt(before.of(), why)
        }
        ShareStop::Failed(why) => format!("You no longer share {sound}: {why}"),
        // A browser that updates itself may start its parts anew, and goes on without them.
        ShareStop::SourceClosed => format!(
            "You no longer share {sound}: it closed, or was updated meanwhile. Share it again if \
             you like."
        ),
        ShareStop::CallLost => format!(
            "You stopped sharing {sound} when the call dropped. Share it again when you're ready."
        ),
        ShareStop::NotAllowed => NO_SHARE.to_owned(),
    })
}

fn couldnt(of: Option<&ProgramSound>, why: &str) -> String {
    let sound = of.map_or_else(|| the_sound_of(None), named);
    format!("Couldn't share {sound}: {why}")
}

impl Shell {
    /// The list of programs, over the chat; picking in it starts sharing its sound.
    pub(crate) fn open_sound_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_is(ModalKind::SoundPicker) {
            return self.close_modal(window, cx);
        }
        let room = self.call_to_share_into();
        let call = room.0;
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let dialog = cx.new(|cx| SoundPickerDialog::new(rt, client, room, None, theme, cx));
        let sub = cx.subscribe_in(
            &dialog,
            window,
            move |this, _, event: &SoundPickerEvent, window, cx| {
                this.close_modal(window, cx);
                if let (SoundPickerEvent::Picked(program), Some(call)) = (event, call) {
                    this.share_sound_of(program.clone(), call, cx);
                }
            },
        );
        self.open_modal(ModalKind::SoundPicker, dialog, sub, window, cx);
    }

    /// Your call, and what it's called.
    pub(crate) fn call_to_share_into(&self) -> (Option<ChannelId>, String) {
        let call = self.client.voice_here();
        let name = call.map(|call| self.call_name(call));
        (call, name.unwrap_or_else(|| "your call".to_owned()))
    }

    /// Your call may have ended, or be another one: the list goes, as it names that call.
    pub(crate) fn sound_picker_follows_call(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = self.modal_view::<SoundPickerDialog>(ModalKind::SoundPicker) {
            dialog.update(cx, |dialog, cx| dialog.follow_call(cx));
        }
        if let Some(dialog) = self.modal_view::<SharePickerDialog>(ModalKind::SharePicker) {
            dialog.update(cx, |dialog, cx| dialog.follow_call(cx));
        }
    }

    /// Share the sound of `program` into the call in `room`, and no other. How it goes arrives as
    /// [`yapp_client_core::ClientEvent::ShareChanged`]; only a refusal before it began is said
    /// here.
    pub(crate) fn share_sound_of(
        &mut self,
        program: ProgramSound,
        room: ChannelId,
        cx: &mut Context<Self>,
    ) {
        self.your_sound.note = None;
        let job = (self.rt).spawn(self.client.share_only_sound(program.clone(), room));
        cx.spawn(async move |this, cx| {
            let refused = match job.await {
                Ok(Err(ShareError::Failed(why))) => Some(couldnt(Some(&program), &why)),
                Ok(Err(e)) => crate::share::start_error(&e),
                Ok(Ok(())) | Err(_) => None,
            };
            let _ = this.update(cx, |this, cx| {
                // Not over one that took its place meanwhile.
                if refused.is_some() && this.client.only_sound().of().is_none() {
                    this.your_sound.note = refused;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Stop sharing it, or call off what is starting.
    pub(crate) fn stop_only_sound(&mut self, cx: &mut Context<Self>) {
        self.client.stop_only_sound();
        cx.notify();
    }

    /// Whether you share only a sound, or are about to.
    pub(crate) fn shares_only_sound(&self) -> bool {
        self.client.only_sound().of().is_some()
    }

    /// Yours got further, or stopped.
    pub(crate) fn your_sound_changed(&mut self) {
        let now = self.client.only_sound();
        self.your_sound.changed(now, &mut self.ended_unseen);
    }

    /// At the top of the main area: why it stopped or couldn't start, until you close that.
    pub(crate) fn render_sound_note(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let note = self.your_sound.note.clone()?;
        let close = |this: &mut Self| this.your_sound.note = None;
        Some(self.render_note_bar("only-sound-note", note, cx, close))
    }
}

#[cfg(test)]
pub(crate) mod shell_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn player() -> ProgramSound {
        ProgramSound::new(7, "Player")
    }

    fn on() -> OnlySound {
        OnlySound::On {
            of: player(),
            silenced: false,
            unheard: None,
        }
    }

    #[test]
    fn one_that_ends_by_itself_says_why_and_one_you_stop_says_nothing() {
        let said = |before: &OnlySound, stop| note(before, &OnlySound::Stopped(stop));
        assert_eq!(said(&on(), ShareStop::You), None);
        assert_eq!(said(&on(), ShareStop::Left), None);
        assert_eq!(
            said(&on(), ShareStop::SourceClosed).as_deref(),
            Some(
                "You no longer share the sound of Player: it closed, or was updated meanwhile. \
                 Share it again if you like."
            )
        );
        assert_eq!(
            said(&on(), ShareStop::CallLost).as_deref(),
            Some(
                "You stopped sharing the sound of Player when the call dropped. Share it again \
                 when you're ready."
            )
        );
        assert_eq!(
            said(&on(), ShareStop::NotAllowed).as_deref(),
            Some(NO_SHARE)
        );
        let failed = || ShareStop::Failed("it went quiet".into());
        assert_eq!(
            said(&on(), failed()).as_deref(),
            Some("You no longer share the sound of Player: it went quiet")
        );
        assert_eq!(
            said(&OnlySound::Starting(player()), failed()).as_deref(),
            Some("Couldn't share the sound of Player: it went quiet")
        );
    }

    /// Where the sound goes to a screen, for one, the others may go on hearing it.
    #[test]
    fn a_silent_mac_isnt_said_to_keep_it_from_the_others() {
        let whole = Trouble::OutputOff.whole();
        assert!(whole.contains("may") && whole.contains("Only Stop ends it."));
        assert!(Trouble::OutputOff.short().contains("now"));
    }

    #[test]
    fn news_that_comes_twice_says_the_same() {
        let (mut yours, mut unseen) = (YourSound::default(), EndedUnseen::default());
        yours.changed(on(), &mut unseen);
        for _ in 0..2 {
            yours.changed(OnlySound::Stopped(ShareStop::SourceClosed), &mut unseen);
            let note = yours.note.as_deref();
            assert!(note.is_some_and(|note| note.contains("Player: it closed")));
        }
        yours.changed(OnlySound::Starting(player()), &mut unseen);
        assert_eq!(yours.note, None, "you share again");
    }

    #[test]
    fn what_keeps_it_from_being_heard_is_said_most_pressing_first() {
        let with = |silenced, unheard| {
            Trouble::of(&OnlySound::On {
                of: player(),
                silenced,
                unheard,
            })
        };
        assert_eq!(with(false, None), None);
        assert_eq!(
            with(true, Some(Unheard::OutputOff)),
            Some(Trouble::CantSpeak)
        );
        assert_eq!(
            with(false, Some(Unheard::OutputOff)),
            Some(Trouble::OutputOff)
        );
        assert_eq!(
            with(false, Some(Unheard::NothingComes)),
            Some(Trouble::NothingComes)
        );
        assert_eq!(Trouble::of(&OnlySound::Starting(player())), None);
    }
}
