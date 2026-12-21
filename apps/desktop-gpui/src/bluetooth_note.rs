//! What the app says about Bluetooth (fast voice slice 3, docs/plans/2026-12-20-fast-voice.md
//! "Bluetooth warning"): a calm line in Settings › Voice next to the device it's about,
//! and once in Call details. Never a popup. client-core's `Bluetooth` says when.

use yapp_client_core::call::Bluetooth;

/// Under the speakers: the plan's wording. Bluetooth playback adds about 100–250 ms
/// (an estimate, commonly reported).
pub const SPEAKERS: &str = "Bluetooth adds about 0.1–0.3 s of delay. For the fastest voice, \
     use a wired headset or your computer's speakers.";

/// Under the microphone: a headset's microphone works in its call mode, which adds delay
/// and records at 16 kHz (also too low for Strong noise suppression).
pub const MICROPHONE: &str = "A Bluetooth headset's microphone adds delay and records at call \
     quality. For the clearest voice, use your computer's own microphone or a wired one.";

/// In Call details, for either or both.
pub const CALL: &str = "Bluetooth adds delay to this call, and a headset's microphone records \
     at call quality. For the fastest, clearest voice, use a wired headset or your \
     computer's own microphone and speakers.";

/// The line under the microphone, if it's Bluetooth.
pub fn microphone(bluetooth: Bluetooth) -> Option<&'static str> {
    bluetooth.microphone.then_some(MICROPHONE)
}

/// The line under the speakers, if they're Bluetooth.
pub fn speakers(bluetooth: Bluetooth) -> Option<&'static str> {
    bluetooth.speakers.then_some(SPEAKERS)
}

/// The line in Call details: [`SPEAKERS`] when only the speakers are Bluetooth (the
/// microphone is fine), [`CALL`] when the microphone is too.
pub fn call(bluetooth: Bluetooth) -> Option<&'static str> {
    match (bluetooth.microphone, bluetooth.speakers) {
        (false, false) => None,
        (false, true) => Some(SPEAKERS),
        (true, _) => Some(CALL),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn bt(microphone: bool, speakers: bool) -> Bluetooth {
        Bluetooth {
            microphone,
            speakers,
        }
    }

    #[test]
    fn each_line_is_about_the_device_it_sits_under() {
        assert_eq!(microphone(bt(true, false)), Some(MICROPHONE));
        assert_eq!(microphone(bt(false, true)), None);
        assert_eq!(speakers(bt(false, true)), Some(SPEAKERS));
        assert_eq!(speakers(bt(true, false)), None);
    }

    #[test]
    fn call_details_say_it_once_and_only_when_there_is_something_to_say() {
        assert_eq!(call(bt(false, false)), None);
        assert_eq!(call(bt(false, true)), Some(SPEAKERS));
        assert_eq!(call(bt(true, false)), Some(CALL));
        assert_eq!(call(bt(true, true)), Some(CALL));
    }

    #[test]
    fn the_words_say_the_cost_and_what_to_do_calmly() {
        for line in [SPEAKERS, MICROPHONE, CALL] {
            assert!(line.contains("delay"), "{line}");
            assert!(line.contains("wired"), "{line}");
            assert!(!line.contains('!'), "calm: {line}");
        }
    }
}
