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

/// Under the microphone when only its rate tells (a wired headset can record at 16 kHz
/// too, and Linux has nothing else to go by): it doesn't say Bluetooth for sure.
pub const CALL_MODE: &str = "This microphone is in call mode (often a Bluetooth headset): it \
     records at call quality and may add delay. For the clearest voice, use your \
     computer's own microphone or a wired one.";

/// In Call details, for a Bluetooth microphone, or for Bluetooth speakers with a
/// microphone in call mode.
pub const CALL: &str = "Bluetooth adds delay to this call, and a headset's microphone records \
     at call quality. For the fastest, clearest voice, use a wired headset or your \
     computer's own microphone and speakers.";

/// The line under the microphone: [`MICROPHONE`] when its transport says Bluetooth,
/// [`CALL_MODE`] when only its rate does.
pub fn microphone(bluetooth: Bluetooth) -> Option<&'static str> {
    match (bluetooth.microphone, bluetooth.call_mode) {
        (true, _) => Some(MICROPHONE),
        (false, true) => Some(CALL_MODE),
        (false, false) => None,
    }
}

/// The line under the speakers, if they're Bluetooth.
pub fn speakers(bluetooth: Bluetooth) -> Option<&'static str> {
    bluetooth.speakers.then_some(SPEAKERS)
}

/// The line in Call details, one at most: [`CALL`] for a Bluetooth microphone (or a
/// microphone in call mode with Bluetooth speakers), else the line for what's there.
pub fn call(bluetooth: Bluetooth) -> Option<&'static str> {
    let Bluetooth {
        microphone,
        call_mode,
        speakers,
    } = bluetooth;
    match (microphone, call_mode, speakers) {
        (true, _, _) | (false, true, true) => Some(CALL),
        (false, false, true) => Some(SPEAKERS),
        (false, true, false) => Some(CALL_MODE),
        (false, false, false) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn bt(microphone: bool, call_mode: bool, speakers: bool) -> Bluetooth {
        Bluetooth {
            microphone,
            call_mode,
            speakers,
        }
    }

    #[test]
    fn each_line_is_about_the_device_it_sits_under() {
        assert_eq!(microphone(bt(true, false, false)), Some(MICROPHONE));
        assert_eq!(microphone(bt(true, true, false)), Some(MICROPHONE));
        assert_eq!(microphone(bt(false, false, true)), None);
        assert_eq!(speakers(bt(false, false, true)), Some(SPEAKERS));
        assert_eq!(speakers(bt(true, true, false)), None);
    }

    #[test]
    fn a_microphone_in_call_mode_alone_isnt_called_bluetooth() {
        // A wired headset at 16 kHz, or any microphone on Linux (no transport there).
        let wired = bt(false, true, false);
        assert_eq!(microphone(wired), Some(CALL_MODE));
        assert_eq!(call(wired), Some(CALL_MODE));
        assert!(!CALL_MODE.contains("Bluetooth headset's"), "{CALL_MODE}");
        assert!(
            CALL_MODE.contains("often a Bluetooth headset"),
            "{CALL_MODE}"
        );
    }

    #[test]
    fn call_details_say_it_once_and_only_when_there_is_something_to_say() {
        assert_eq!(call(bt(false, false, false)), None);
        assert_eq!(call(bt(false, false, true)), Some(SPEAKERS));
        assert_eq!(call(bt(true, false, false)), Some(CALL));
        assert_eq!(call(bt(true, true, true)), Some(CALL));
        assert_eq!(
            call(bt(false, true, true)),
            Some(CALL),
            "Bluetooth speakers"
        );
    }

    #[test]
    fn the_words_say_the_cost_and_what_to_do_calmly() {
        for line in [SPEAKERS, MICROPHONE, CALL_MODE, CALL] {
            assert!(line.contains("delay"), "{line}");
            assert!(line.contains("wired"), "{line}");
            assert!(!line.contains('!'), "calm: {line}");
        }
    }
}
