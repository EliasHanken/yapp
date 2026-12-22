//! The Opus codec inside libwebrtc (third_party/README.md), which voice messages are
//! encoded and decoded with, on every system we build for, and in an Ogg file. All sound
//! is generated here: no device is opened.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "../build/archive.rs"]
mod archive;

use std::time::Duration;

use livekit::webrtc::native::opus::{MAX_PACKET_SAMPLES, OpusDecoder, OpusEncoder};
use yapp_ogg_opus::{Recording, Writer};

const RATE: usize = 48_000;
const FRAME: usize = 960;
const BITRATE: u32 = 32_000;
const LONGEST: Duration = Duration::from_secs(300);

/// Something like a voice: a low tone with overtones, getting louder and softer four times
/// a second.
fn voice(samples: usize) -> Vec<i16> {
    (0..samples)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            let tone = |hz: f32| (std::f32::consts::TAU * hz * t).sin();
            let sum = tone(180.0) + 0.5 * tone(360.0) + 0.3 * tone(900.0) + 0.1 * tone(2_700.0);
            let loud = 0.6 + 0.4 * tone(4.0);
            (sum * loud * 8_000.0) as i16
        })
        .collect()
}

/// `pcm` as an Ogg Opus file, as the recorder will make it.
fn encode(pcm: &[i16]) -> Vec<u8> {
    let mut encoder = OpusEncoder::new(BITRATE).unwrap();
    let delay = encoder.lookahead().unwrap();
    let mut file = Writer::new(delay);
    let mut packet = [0; 1_500];
    // Silence after the end pushes the last of the sound out of the encoder.
    let padded = (pcm.len() + usize::from(delay)).next_multiple_of(FRAME);
    let mut sound = pcm.to_vec();
    sound.resize(padded, 0);
    for frame in sound.as_chunks::<FRAME>().0 {
        let size = encoder.encode(frame, &mut packet).unwrap();
        file.push(&packet[..size]).unwrap();
    }
    file.finish(pcm.len() as u64).unwrap()
}

/// All the sound in `file`, trimmed as it says.
fn decode(file: &[u8]) -> Vec<i16> {
    let recording = Recording::read(file, LONGEST).unwrap();
    let mut decoder = OpusDecoder::new().unwrap();
    let mut pcm = Vec::new();
    let mut frame = [0; MAX_PACKET_SAMPLES];
    for packet in recording.packets() {
        let samples = decoder.decode(packet, &mut frame).unwrap();
        pcm.extend_from_slice(&frame[..samples]);
    }
    pcm.drain(..usize::from(recording.pre_skip()));
    pcm.truncate(recording.samples() as usize);
    pcm
}

/// How alike two pieces of sound are: 1 for the same, 0 for unrelated.
fn likeness(a: &[i16], b: &[i16]) -> f64 {
    let dot = |x: &[i16], y: &[i16]| -> f64 {
        x.iter()
            .zip(y)
            .map(|(x, y)| f64::from(*x) * f64::from(*y))
            .sum()
    };
    dot(a, b) / (dot(a, a) * dot(b, b)).sqrt()
}

#[test]
fn a_recording_comes_back_as_it_was_said_and_as_long() {
    // Not a whole number of frames.
    let said = voice(3 * RATE + 123);
    let file = encode(&said);
    let heard = decode(&file);
    assert_eq!(heard.len(), said.len());
    // Speech mode cuts the lowest tones, which moves the others' phase a little.
    let alike = likeness(&said, &heard);
    assert!(alike > 0.85, "{alike}");

    let length = yapp_ogg_opus::check(&file, LONGEST).unwrap();
    let exact = Duration::from_secs_f64(said.len() as f64 / RATE as f64);
    assert!(
        length.abs_diff(exact) < Duration::from_micros(1),
        "{length:?}"
    );
}

/// The encoder's delay is taken off, and no more: a click is heard where it was made.
#[test]
fn sound_stays_where_it_was() {
    let mut said = vec![0; RATE];
    said[RATE / 2..][..100].fill(20_000);
    let heard = decode(&encode(&said));
    let click = heard.iter().position(|s| *s > 6_000).unwrap();
    assert!(
        click.abs_diff(RATE / 2) < 48,
        "within a millisecond: {click}"
    );
}

#[test]
fn a_minute_takes_about_a_quarter_of_a_megabyte() {
    let file = encode(&voice(60 * RATE));
    assert!((150_000..290_000).contains(&file.len()), "{}", file.len());
}

#[test]
fn what_the_codec_cannot_do_is_an_error() {
    assert!(OpusEncoder::new(0).is_err());
    let mut encoder = OpusEncoder::new(u32::MAX).unwrap();
    let mut packet = [0; 1_500];
    for samples in [0, 1, 959, 961, MAX_PACKET_SAMPLES + 1, 100_000] {
        let refused = encoder.encode(&vec![0; samples], &mut packet);
        assert!(refused.is_err(), "{samples} samples are no frame");
    }
    assert!(encoder.encode(&[0; FRAME], &mut []).is_err(), "no room");
    // A little room is used, never more.
    let mut small = [0xAA; 12];
    let size = encoder.encode(&voice(FRAME), &mut small[..10]).unwrap();
    assert!((1..=10).contains(&size));
    assert_eq!(small[10..], [0xAA; 2]);
    assert!(
        encoder.encode(&[0; FRAME], &mut packet).is_ok(),
        "and it goes on"
    );

    let size = encoder.encode(&voice(FRAME), &mut packet).unwrap();
    let mut decoder = OpusDecoder::new().unwrap();
    let mut pcm = [7; FRAME];
    assert!(
        decoder.decode(&[], &mut pcm).is_err(),
        "nothing isn't a packet"
    );
    assert!(decoder.decode(&vec![0; 100_000], &mut pcm).is_err());
    let too_small = decoder.decode(&packet[..size], &mut pcm[..FRAME - 1]);
    assert!(too_small.is_err());
    assert_eq!(pcm, [7; FRAME], "nothing was written");
    let said = too_small.unwrap_err().to_string();
    assert!(said.contains("buffer too small"), "{said}");
    assert_eq!(decoder.decode(&packet[..size], &mut pcm), Ok(FRAME));
}

/// Strangers' packets reach the decoder as they are: it answers or refuses, and never
/// writes past what it says.
#[test]
fn any_bytes_can_be_decoded_or_refused() {
    let mut rng = fastrand::Rng::with_seed(0x5EED_0905);
    let mut encoder = OpusEncoder::new(BITRATE).unwrap();
    let sound = voice(FRAME);
    let mut decoder = OpusDecoder::new().unwrap();
    let mut decoded = 0;
    for round in 0..5_000 {
        let mut packet = vec![0; 1_500];
        if rng.bool() {
            let size = encoder.encode(&sound, &mut packet).unwrap();
            packet.truncate(size);
            for _ in 0..rng.usize(1..5) {
                let at = rng.usize(..size);
                packet[at] = rng.u8(..);
            }
        } else {
            packet.truncate(rng.usize(1..400));
            rng.fill(&mut packet);
        }
        let mut pcm = [i16::MIN; MAX_PACKET_SAMPLES + 1];
        if let Ok(samples) = decoder.decode(&packet, &mut pcm[..MAX_PACKET_SAMPLES]) {
            assert!((1..=MAX_PACKET_SAMPLES).contains(&samples), "{samples}");
            decoded += 1;
        }
        assert_eq!(pcm[MAX_PACKET_SAMPLES], i16::MIN);
        if round % 100 == 0 {
            decoder.reset().unwrap();
        }
    }
    assert!(decoded > 1_000, "{decoded}");
}

/// A packet goes into a file exactly when libopus finds frames in it: what the server lets
/// through as a voice message, an app can play.
#[test]
fn a_file_takes_the_packets_libopus_takes() {
    let mut rng = fastrand::Rng::with_seed(0x5EED_0905);
    let mut decoder = OpusDecoder::new().unwrap();
    let mut pcm = [0; MAX_PACKET_SAMPLES];
    let mut taken = [0; 4];
    for _ in 0..200_000 {
        // Mostly short, so sizes run past the end, and sometimes longer than a frame.
        let size = match rng.u8(..8) {
            0 => rng.usize(1..4_000),
            _ => rng.usize(1..24),
        };
        let mut packet = vec![0; size];
        rng.fill(&mut packet);
        if size > 1 && rng.bool() {
            // Few frames, which is what fits.
            packet[1] = packet[1] & 0xC0 | rng.u8(..8);
        }
        let file = Writer::new(0).push(&packet);
        let played = decoder.decode(&packet, &mut pcm);
        assert_eq!(
            file.is_ok(),
            played.is_ok(),
            "{file:?}, {played:?}: {packet:?}"
        );
        taken[usize::from(packet[0] & 3)] += usize::from(file.is_ok());
    }
    assert!(taken.iter().all(|kind| *kind > 3_000), "{taken:?}");
}

/// Made, used, failed and dropped many times, also on another thread than its own.
#[test]
fn encoders_and_decoders_come_and_go() {
    for _ in 0..500 {
        assert!(OpusEncoder::new(0).is_err());
        let mut encoder = OpusEncoder::new(BITRATE).unwrap();
        let mut decoder = OpusDecoder::new().unwrap();
        let mut packet = [0; 1_500];
        let size = encoder.encode(&[0; FRAME], &mut packet).unwrap();
        assert!(encoder.encode(&[0; 5], &mut packet).is_err());
        let used = std::thread::spawn(move || {
            let mut pcm = [0; FRAME];
            assert!(decoder.decode(&[], &mut pcm).is_err());
            decoder.decode(&packet[..size], &mut pcm)
        });
        assert_eq!(used.join().unwrap(), Ok(FRAME));
    }
}

/// The build looks for libopus's functions in the library it links (`build.rs`): in each
/// system's kind of library, two functions and a third that isn't there.
#[test]
fn a_library_without_a_function_we_need_is_noticed() {
    let archive = |name: &str, index: &[u8]| {
        let mut bytes = b"!<arch>\n".to_vec();
        bytes.extend(format!("{name:<16}{:<32}{:<10}`\n", "0", index.len()).as_bytes());
        bytes.extend(index);
        bytes
    };
    let names = b"opus_encode\0opus_encoder_create\0";
    // The last position's bytes aren't zero: they mustn't look like part of a name.
    let gnu = [&[0, 0, 0, 2, 1, 1, 1, 1, 65, 65, 65, 65][..], names].concat();
    let mut gnu64 = [0; 24];
    gnu64[7] = 2;
    gnu64[8..].fill(65);
    let gnu64 = [&gnu64[..], names].concat();
    let bsd_names = b"_opus_encode\0_opus_encoder_create\0\0\0";
    let mut bsd = b"__.SYMDEF\0\0\0".to_vec();
    bsd.extend(16_u32.to_le_bytes());
    bsd.extend([66; 16]);
    bsd.extend((bsd_names.len() as u32).to_le_bytes());
    bsd.extend(bsd_names);

    let needed = ["opus_encode", "opus_encoder_create", "opus_encoder"];
    for (kind, library) in [
        ("Linux and Windows", archive("/", &gnu)),
        ("Linux, over 4 GB", archive("/SYM64/", &gnu64)),
        ("macOS", archive("#1/12", &bsd)),
    ] {
        let missing = archive::missing(&mut library.as_slice(), &needed).unwrap();
        assert_eq!(missing, Some(vec!["opus_encoder".to_owned()]), "{kind}");
    }
    let without_index = archive("bands.o/", b"code");
    assert_eq!(
        archive::missing(&mut without_index.as_slice(), &needed).unwrap(),
        None
    );
    assert!(archive::missing(&mut &b"MZ, not a library"[..], &needed).is_err());
}
