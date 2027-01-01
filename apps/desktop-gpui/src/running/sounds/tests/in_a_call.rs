//! Hearing a sound for yourself while you're in a call with your microphone open: the call
//! hears nothing until the last of it has left the speakers, whatever ended it. The speakers
//! are pretend ones, and take their time as real ones do.

use std::time::Instant;

use yapp_domain::ChannelId;
use yapp_protocol::http::VoiceStateDto;

use super::*;
use crate::voice_message::LAST_SOUND;
use crate::voice_message::pretend::Pretend;

/// What playing goes on for, at least, once it's told to stop.
const FADES: Duration = Duration::from_millis(LAST_SOUND.as_millis() as u64 - 50);

/// You're in a call, unmuted, with a file of `millis` chosen.
fn talking(cx: &mut TestAppContext, millis: u32) -> Page<'_> {
    let mut p = page(cx, adds());
    let (you, room) = (p.client.user_id(), ChannelId::new());
    let seat = VoiceStateDto {
        user_id: you,
        channel_id: room,
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
        asking: None,
    };
    p.client.pretend_in_voice(room, vec![seat]);
    assert!(p.client.mic_open());
    p.adding("horn.wav", millis);
    p
}

impl Page<'_> {
    fn starts_playing(&mut self) {
        self.click("sound-hear");
        assert!(self.until(|p| !p.client.mic_open()), "it plays");
        // Stopped before the speakers have any of it, there's nothing to wait for.
        assert!(
            self.until(|_| crate::soundboard::sounds()),
            "they have some of it"
        );
        assert!(self.labels("Button").contains(&"Stop".into()));
    }

    fn says_stop(&mut self) -> bool {
        self.labels("Button").contains(&"Stop".into())
    }

    /// The microphone opens again after `end`, but not before the last of the sound is gone.
    fn opens_after_the_last_sound(&mut self, what: &str, end: impl FnOnce(&mut Self)) {
        // From before it ends: however long the page takes for that, the sound isn't gone
        // any sooner.
        let ended = Instant::now();
        end(self);
        assert!(self.until(|p| p.client.mic_open()), "{what}: again");
        assert!(ended.elapsed() >= FADES, "{what}: {:?}", ended.elapsed());
    }
}

#[gpui::test]
fn whatever_ends_it_the_call_hears_nothing_of_it(cx: &mut TestAppContext) {
    let mut p = talking(cx, 5_000);
    p.starts_playing();
    p.opens_after_the_last_sound("Stop", |p| {
        p.click("sound-hear");
        assert!(!p.says_stop());
    });

    p.starts_playing();
    p.opens_after_the_last_sound("another part", |p| {
        p.click("sound-length");
        assert!(!p.says_stop(), "that was another part");
    });

    p.starts_playing();
    p.opens_after_the_last_sound("another page", |p| p.on(|p, cx| p.left(cx)));

    p.starts_playing();
    p.opens_after_the_last_sound("the form closed", |p| p.on(|p, cx| p.go_back(cx)));
}

#[gpui::test]
fn it_is_over_once_the_speakers_have_played_it(cx: &mut TestAppContext) {
    let mut p = talking(cx, 500);
    let began = Instant::now();
    p.starts_playing();
    assert!(p.until(|p| !p.says_stop()));
    let length = Duration::from_millis(450);
    assert!(began.elapsed() >= length + FADES, "{:?}", began.elapsed());
    assert!(p.client.mic_open());
    assert_eq!(p.problem(), None);
}

/// Ten times as slow as they should be.
#[gpui::test]
fn slow_speakers_get_to_the_end_of_it(cx: &mut TestAppContext) {
    let mut p = talking(cx, 200);
    Pretend::Slow.in_this_test();
    let began = Instant::now();
    p.starts_playing();
    while began.elapsed() < Duration::from_millis(1_500) {
        assert!(!p.client.mic_open(), "{:?}", began.elapsed());
        assert!(p.says_stop());
        p.until(|_| true);
    }
    assert!(p.until(|p| p.client.mic_open()), "in the end");
    assert_eq!(p.problem(), None);
}

#[gpui::test]
fn speakers_that_fail_say_so_and_the_call_hears_you(cx: &mut TestAppContext) {
    // Short: making a long one is seconds of work for a slow machine.
    let mut p = talking(cx, 500);
    // Without any it's said at once, and not that they took nothing.
    for (broken, why) in [
        (Pretend::None, "there are no speakers"),
        (Pretend::Stuck, "no sound got to the speakers"),
    ] {
        broken.in_this_test();
        p.on_form(|f, cx| f.pretend_no_problem(cx));
        p.click("sound-hear");
        assert!(p.until(|p| p.problem().is_some()), "{broken:?}");
        let says = p.problem().unwrap();
        assert!(says.starts_with("The sound couldn't be played"), "{says}");
        assert!(says.contains(why), "{says}");
        assert!(!p.says_stop(), "{broken:?}");
        assert!(p.client.mic_open(), "{broken:?}");
    }
}
