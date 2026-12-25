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
        // The speakers have some of it by then.
        let began = Instant::now();
        assert!(self.until(|_| began.elapsed() > Duration::from_millis(150)));
        assert!(self.labels("Button").contains(&"Stop".into()));
    }

    fn says_stop(&mut self) -> bool {
        self.labels("Button").contains(&"Stop".into())
    }

    /// The microphone opens again, but not before the last of the sound is gone.
    fn opens_after_the_last_sound(&mut self, what: &str) {
        let ended = Instant::now();
        assert!(!self.client.mic_open(), "{what}: at once");
        assert!(self.until(|p| p.client.mic_open()), "{what}: again");
        assert!(ended.elapsed() >= FADES, "{what}: {:?}", ended.elapsed());
    }
}

#[gpui::test]
fn whatever_ends_it_the_call_hears_nothing_of_it(cx: &mut TestAppContext) {
    let mut p = talking(cx, 5_000);
    p.starts_playing();
    p.click("sound-hear");
    assert!(!p.says_stop());
    p.opens_after_the_last_sound("Stop");

    p.starts_playing();
    p.click("sound-length");
    assert!(!p.says_stop(), "that was another part");
    p.opens_after_the_last_sound("another part");

    p.starts_playing();
    p.on(|p, cx| p.left(cx));
    p.opens_after_the_last_sound("another page");

    p.starts_playing();
    p.on(|p, cx| p.go_back(cx));
    p.opens_after_the_last_sound("the form closed");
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
    let mut p = talking(cx, 5_000);
    for (broken, within) in [
        (Pretend::None, Duration::from_secs(2)),
        (Pretend::Stuck, Duration::from_secs(10)),
    ] {
        broken.in_this_test();
        p.on_form(|f, cx| f.pretend_no_problem(cx));
        let began = Instant::now();
        p.click("sound-hear");
        assert!(p.until(|p| p.problem().is_some()), "{broken:?}");
        assert!(began.elapsed() < within, "{:?}", began.elapsed());
        let says = p.problem().unwrap();
        assert!(says.starts_with("The sound couldn't be played"), "{says}");
        assert!(!p.says_stop(), "{broken:?}");
        assert!(p.client.mic_open(), "{broken:?}");
    }
}
