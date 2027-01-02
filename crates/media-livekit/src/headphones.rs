//! Whether an output on Windows is headphones, as far as Windows is surely right about it, and
//! which one is the default (#1160). macOS: [`crate::core_audio`]. Linux isn't asked yet, so there
//! it's never known.
//!
//! Windows has a form for each output, "headphones" among them. On the computer's own sound chip
//! and on USB that is what the socket or the device is. Over Bluetooth a speaker with a microphone
//! passes for a headset, and a program's own output says whatever its maker chose (four of six on
//! one computer said headphones or headset, and none was real): that isn't known, and not known
//! counts as speakers. What no system tells: speakers plugged into a headphone socket.

use yapp_client_core::call::PlaysOn;

#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "windows")]
pub(crate) use windows::Windows;

/// What an output of this form (Windows' `EndpointFormFactor`) on this bus plays on.
fn comes_out(form: u32, bus: &str) -> PlaysOn {
    const SPEAKERS: u32 = 1;
    const HEADPHONES: u32 = 3;
    const HEADSET: u32 = 5;
    // A screen, or a receiver on the same kind of cable.
    const DISPLAY: u32 = 9;
    let sure = ["HDAUDIO", "INTELAUDIO", "USB"]
        .iter()
        .any(|sure| bus.eq_ignore_ascii_case(sure));
    match form {
        SPEAKERS | DISPLAY => PlaysOn::Speakers,
        HEADPHONES | HEADSET if sure => PlaysOn::Headphones,
        _ => PlaysOn::NotKnown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headphones_are_known_only_where_windows_is_surely_right() {
        for (form, bus, plays_on) in [
            (3, "HDAUDIO", PlaysOn::Headphones),
            (3, "IntelAudio", PlaysOn::Headphones),
            (5, "USB", PlaysOn::Headphones),
            (3, "BTHENUM", PlaysOn::NotKnown),
            (5, "BTHHFENUM", PlaysOn::NotKnown),
            (5, "ROOT", PlaysOn::NotKnown),
            (3, "SWD", PlaysOn::NotKnown),
            (3, "", PlaysOn::NotKnown),
            (1, "HDAUDIO", PlaysOn::Speakers),
            (1, "BTHENUM", PlaysOn::Speakers),
            (9, "HDAUDIO", PlaysOn::Speakers),
            // A line out, a handset, and one Windows knows nothing of.
            (2, "HDAUDIO", PlaysOn::NotKnown),
            (6, "USB", PlaysOn::NotKnown),
            (10, "USB", PlaysOn::NotKnown),
        ] {
            assert_eq!(comes_out(form, bus), plays_on, "{form} on {bus}");
        }
    }
}
