//! A plain-text report on your call, for a person to paste into a bug report.
//!
//! It is built only from what is safe to share: the app and system, the call's state and
//! numbers, and your own devices by name. Never the pass or the media server's address
//! (they can carry a token, the room and an IP address), the room, user ids, or others'
//! names; people heard are counted and numbered, not named. Nothing from an engine is
//! copied in as is: the codec is cut down to what a codec's name can be. Your devices'
//! names are as the system gives them, and can carry your own name ("Sam's AirPods"):
//! the report is shown before it's copied, so you see that.

use std::fmt::Write as _;
use std::time::Duration;

use yapp_protocol::http::MediaEngine;

use super::devices::{self, AudioDevice, AudioDevices, DeviceChoice, PlaysOn};
use super::{CallPath, CallState, CallStats, NoiseFrames, PersonDelay, Reception, VoiceDelays};
use crate::client::ClientHandle;
use crate::voice;

/// What a report says, gathered.
struct Facts {
    engine: Option<MediaEngine>,
    state: CallState,
    stats: Option<CallStats>,
    /// Each person's delay, matched to those heard by user id (never written out).
    delays: Option<VoiceDelays>,
    devices: AudioDevices,
    muted: bool,
    deafened: bool,
}

impl ClientHandle {
    /// How your call is going, as plain text to copy into a bug report: the app's
    /// version, the system, the call's state and numbers, its quality, and the
    /// microphone and speakers in use. Names no one else and carries nothing secret (see
    /// the module's notes); your devices' names can carry your own.
    pub fn call_report(&self) -> String {
        let sh = &self.shared;
        let choice = sh.voice.choice();
        render(&Facts {
            engine: sh.calls.engine().map(|e| e.kind()),
            state: self.call_state(),
            stats: sh.calls.stats(),
            delays: self.voice_delays(),
            devices: devices::audio_devices(sh),
            muted: !voice::mic_open_now(sh),
            deafened: choice.self_deaf,
        })
    }
}

fn render(facts: &Facts) -> String {
    let mut out = String::from("YAPP call report\n");
    let mut line = |label: &str, value: &str| {
        let _ = writeln!(out, "{label}: {value}");
    };
    line(
        "App",
        &format!("YAPP {} (client-core)", env!("CARGO_PKG_VERSION")),
    );
    line(
        "System",
        &format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
    );
    let engine = match facts.engine {
        Some(MediaEngine::LiveKit) => "LiveKit",
        Some(MediaEngine::Unsupported) => "unsupported",
        None => "none (this app has no call engine)",
    };
    line("Media engine", engine);
    line("Call", &format!("{:?}", facts.state));
    match &facts.stats {
        Some(stats) => {
            let quality = stats
                .quality()
                .map_or_else(|| NOT_MEASURED.to_owned(), |q| format!("{q:?}"));
            line("Quality", &quality);
            line("Round trip", &duration(stats.round_trip));
            line("Path", path(stats.path));
            line("Jitter", &duration(stats.received.jitter));
            line("Packet loss", &loss(stats.received.loss));
            line("Sending", &bitrate(stats.sent_bitrate));
            line("Receiving", &bitrate(stats.received.bitrate));
            let codec = stats.codec.as_deref().map(codec_name);
            line("Codec", codec.as_deref().unwrap_or(NOT_MEASURED));
            if let Some(frames) = &stats.noise_frames {
                line("Noise suppression frames", &noise_frames(frames));
            }
            line("People heard", &stats.people.len().to_string());
            let delays = facts.delays.as_ref().map_or(&[][..], |d| &d.people[..]);
            for (n, person) in stats.people.iter().enumerate() {
                let mut said = reception(&person.reception);
                if let Some(d) = delays.iter().find(|d| d.user == person.user) {
                    said.push_str(&delay(d));
                }
                line(&format!("  Person {}", n + 1), &said);
            }
        }
        None => line("Stats", "none: no call is up"),
    }
    let devices = &facts.devices;
    line("Microphone", &device(&devices.input, &devices.inputs));
    line("Speakers", &device(&devices.output, &devices.outputs));
    let plays_on = match devices.plays_on() {
        PlaysOn::Headphones => "headphones",
        PlaysOn::Speakers => "speakers",
        PlaysOn::NotKnown => "not known",
    };
    line("Sound comes out of", plays_on);
    line("Muted", yes_no(facts.muted));
    line("Deafened", yes_no(facts.deafened));
    out
}

const NOT_MEASURED: &str = "not measured";

/// Which way what you hear comes. Never an address: this gets pasted into bug reports.
fn path(path: Option<CallPath>) -> &'static str {
    match path {
        Some(CallPath::Relay) => "through the server",
        // Not where the two are: a VPN between two homes looks like one network.
        Some(CallPath::Direct { .. }) => "direct, not through the server",
        None => NOT_MEASURED,
    }
}

fn duration(value: Option<Duration>) -> String {
    match value {
        None => NOT_MEASURED.to_owned(),
        Some(d) if d < Duration::from_millis(1) => "<1 ms".to_owned(),
        Some(d) => format!("{:.0} ms", d.as_secs_f64() * 1000.0),
    }
}

/// What goes into someone's delay, after how they're heard.
fn delay(d: &PersonDelay) -> String {
    format!(
        ", their round trip {}, buffer {}, delay {}",
        duration(d.their_round_trip),
        duration(d.jitter_buffer),
        duration(d.delay)
    )
}

fn loss(value: Option<f32>) -> String {
    value.map_or_else(|| NOT_MEASURED.to_owned(), |l| format!("{:.1}%", l * 100.0))
}

fn bitrate(value: Option<u32>) -> String {
    value.map_or_else(
        || NOT_MEASURED.to_owned(),
        |b| format!("{:.0} kbps", f64::from(b) / 1000.0),
    )
}

fn reception(r: &Reception) -> String {
    format!(
        "jitter {}, packet loss {}, {}",
        duration(r.jitter),
        loss(r.loss),
        bitrate(r.bitrate)
    )
}

fn noise_frames(f: &NoiseFrames) -> String {
    format!(
        "{} to the model, {} late, {} in bursts, {} filled in",
        f.frames, f.late, f.bursts, f.stood_in
    )
}

/// A codec's name as an engine gave it, kept only if it looks like one.
fn codec_name(codec: &str) -> String {
    let fine = |c: char| c.is_ascii_alphanumeric() || "-_.+/".contains(c);
    if !codec.is_empty() && codec.len() <= 32 && codec.chars().all(fine) {
        codec.to_owned()
    } else {
        "unrecognised".to_owned()
    }
}

/// The device in use for `choice`, by name.
fn device(choice: &DeviceChoice, present: &[AudioDevice]) -> String {
    let named = |d: &AudioDevice| one_line(&d.name);
    let mut said = match &choice.using {
        Some(id) => match present.iter().find(|d| &d.id == id) {
            Some(d) => format!("{} (picked)", named(d)),
            None => "picked, not listed".to_owned(),
        },
        None => match present.iter().find(|d| d.is_default) {
            Some(d) => format!("system default ({})", named(d)),
            None => "system default".to_owned(),
        },
    };
    if choice.missing {
        said.push_str("; the picked one isn't there");
    }
    if choice.switch_failed.is_some() {
        said.push_str("; a switch to the pick failed");
    }
    if choice.restart_failed.is_some() {
        said.push_str("; restarting it by itself failed");
    }
    said
}

/// `name` on one line and not too long, so a device's name can't reshape the report.
fn one_line(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(80)
        .collect()
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::call::{AudioDeviceId, ChosenDevice, DeviceConnection};

    fn speaker(id: &str, name: &str, is_default: bool) -> AudioDevice {
        AudioDevice {
            id: AudioDeviceId::new(id),
            name: name.into(),
            is_default,
            connection: DeviceConnection::Other,
            plays_on: PlaysOn::NotKnown,
        }
    }

    fn facts(stats: Option<CallStats>) -> Facts {
        Facts {
            engine: Some(MediaEngine::LiveKit),
            state: CallState::Connected,
            stats,
            delays: None,
            devices: AudioDevices::default(),
            muted: false,
            deafened: true,
        }
    }

    #[test]
    fn what_isnt_measured_says_so_and_isnt_zero() {
        let report = render(&facts(Some(CallStats::default())));
        assert!(report.contains("Round trip: not measured"), "{report}");
        assert!(report.contains("Packet loss: not measured"), "{report}");
        assert!(report.contains("Sending: not measured"), "{report}");
        assert!(report.contains("Quality: not measured"), "{report}");
        assert!(report.contains("Deafened: yes"), "{report}");
    }

    #[test]
    fn without_a_call_there_are_no_numbers() {
        let report = render(&Facts {
            state: CallState::Idle,
            ..facts(None)
        });
        assert!(report.contains("Call: Idle"), "{report}");
        assert!(!report.contains("Round trip"), "{report}");
    }

    #[test]
    fn strongs_late_frames_are_reported_when_counted() {
        let report = render(&facts(Some(CallStats::default())));
        assert!(!report.contains("Noise suppression"), "{report}");
        let report = render(&facts(Some(CallStats {
            noise_frames: Some(NoiseFrames {
                frames: 30_000,
                late: 12,
                bursts: 340,
                stood_in: 15,
            }),
            ..CallStats::default()
        })));
        assert!(
            report.contains(
                "Noise suppression frames: 30000 to the model, 12 late, 340 in bursts, \
                 15 filled in"
            ),
            "{report}"
        );
    }

    #[test]
    fn the_path_and_each_persons_delay_are_reported_without_naming_them() {
        let (mira, tom) = (yapp_domain::UserId::new(), yapp_domain::UserId::new());
        let ms = |v| Some(Duration::from_millis(v));
        let heard = |user| crate::call::PersonStats {
            user,
            cut_off: false,
            missed: false,
            reception: Reception::default(),
        };
        let report = render(&Facts {
            delays: Some(VoiceDelays {
                round_trip: ms(20),
                path: Some(CallPath::Relay),
                people: vec![PersonDelay {
                    user: mira,
                    delay: ms(70),
                    their_round_trip: ms(60),
                    jitter_buffer: ms(30),
                    mostly: None,
                    cut_off: false,
                    connection: None,
                }],
            }),
            ..facts(Some(CallStats {
                path: Some(CallPath::Relay),
                people: vec![heard(mira), heard(tom)],
                ..CallStats::default()
            }))
        });
        assert!(report.contains("Path: through the server"), "{report}");
        assert!(
            report.contains(
                "  Person 1: jitter not measured, packet loss not measured, not measured, \
                 their round trip 60 ms, buffer 30 ms, delay 70 ms\n"
            ),
            "{report}"
        );
        assert!(
            report.contains(
                "  Person 2: jitter not measured, packet loss not measured, not measured\n"
            ),
            "no figures for them: nothing added, {report}"
        );
        assert!(!report.contains(&mira.to_string()), "{report}");
        assert_eq!(path(None), "not measured");
        for same_network in [true, false] {
            let direct = Some(CallPath::Direct { same_network });
            assert_eq!(path(direct), "direct, not through the server");
        }
    }

    #[test]
    fn small_and_odd_values_read_plainly() {
        assert_eq!(duration(Some(Duration::from_micros(300))), "<1 ms");
        assert_eq!(duration(Some(Duration::from_micros(41_600))), "42 ms");
        assert_eq!(loss(Some(0.0)), "0.0%");
        assert_eq!(bitrate(Some(31_499)), "31 kbps");
        assert_eq!(codec_name("opus"), "opus");
        assert_eq!(codec_name("audio/red"), "audio/red");
        assert_eq!(codec_name("opus\nToken: secret"), "unrecognised");
    }

    #[test]
    fn devices_are_named_as_used() {
        let present = [
            speaker("1", "Built-in Speakers", true),
            speaker("2", "Headphones\nwith a newline", false),
        ];
        let default = DeviceChoice::default();
        assert_eq!(
            device(&default, &present),
            "system default (Built-in Speakers)"
        );
        let picked = DeviceChoice {
            chosen: Some(ChosenDevice {
                id: AudioDeviceId::new("2"),
                name: "Headphones".into(),
            }),
            using: Some(AudioDeviceId::new("2")),
            ..DeviceChoice::default()
        };
        assert_eq!(
            device(&picked, &present),
            "Headphones with a newline (picked)"
        );
        let missing = DeviceChoice {
            using: None,
            missing: true,
            ..picked
        };
        assert_eq!(
            device(&missing, &present),
            "system default (Built-in Speakers); the picked one isn't there"
        );
        // What failed is said apart: a switch leaves the call on the device it had, a
        // restart leaves it without one.
        let stopped = DeviceChoice {
            restart_failed: Some("no sound card".into()),
            ..DeviceChoice::default()
        };
        assert_eq!(
            device(&stopped, &present),
            "system default (Built-in Speakers); restarting it by itself failed"
        );
        let both = DeviceChoice {
            switch_failed: Some("gone".into()),
            ..stopped
        };
        assert_eq!(
            device(&both, &present),
            "system default (Built-in Speakers); a switch to the pick failed; restarting \
             it by itself failed"
        );
    }
}
