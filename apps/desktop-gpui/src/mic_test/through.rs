//! What you hear yourself through, judged by the speakers' name: through headphones the
//! test just plays; through speakers it would howl (the microphone hears them, and the
//! gain control lifts it again), so it doesn't play there.

/// Words in headphones' names, lower case: wired, Bluetooth, and a Bluetooth headset in
/// call mode ("Hands-Free").
const HEADPHONES: &[&str] = &[
    "headphone",
    "headset",
    "earphone",
    "earbud",
    "airpods",
    "buds",
    "hands-free",
    "handsfree",
];

/// Words in speakers' names, lower case: built in, and a screen's or TV's.
const SPEAKERS: &[&str] = &["speaker", "hdmi", "displayport", "display audio", " tv"];

/// What the speakers are, as far as their name tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Through {
    Headphones,
    Speakers,
    /// The name doesn't say (a USB headset, a sound card's own name).
    Unknown,
}

impl Through {
    /// Judged by the device's `name`.
    pub fn of(name: &str) -> Through {
        let name = name.to_lowercase();
        let says = |words: &[&str]| words.iter().any(|w| name.contains(w));
        if says(HEADPHONES) {
            Through::Headphones
        } else if says(SPEAKERS) {
            Through::Speakers
        } else {
            Through::Unknown
        }
    }

    /// How loud the test plays through these, from 0 to 1: turned well down when the
    /// name doesn't say, so speakers it didn't recognise can't build up a howl.
    pub fn volume(self) -> f32 {
        match self {
            Through::Headphones => 1.0,
            Through::Speakers => 0.0,
            Through::Unknown => 0.2,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headphones_are_known_by_their_names() {
        for name in [
            "External Headphones",
            "Headphones (Realtek(R) Audio)",
            "AirPods Pro",
            "Headset Earphone (Jabra Evolve2 65)",
            "Galaxy Buds2",
            "Hands-Free AG Audio",
        ] {
            assert_eq!(Through::of(name), Through::Headphones, "{name}");
        }
    }

    #[test]
    fn speakers_are_known_by_their_names() {
        for name in [
            "MacBook Pro Speakers",
            "Speakers (Realtek(R) Audio)",
            "LG ULTRAFINE (DisplayPort)",
            "NVIDIA High Definition Audio (HDMI)",
        ] {
            assert_eq!(Through::of(name), Through::Speakers, "{name}");
        }
        assert_eq!(Through::of("Scarlett 2i2 USB"), Through::Unknown);
    }

    #[test]
    fn only_headphones_play_at_full_and_speakers_never_play() {
        assert_eq!(Through::Headphones.volume(), 1.0);
        assert_eq!(Through::Speakers.volume(), 0.0, "it would howl");
        let unknown = Through::Unknown.volume();
        assert!(unknown > 0.0 && unknown <= 0.25, "turned down: {unknown}");
    }
}
