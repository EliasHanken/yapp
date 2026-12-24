#![allow(clippy::unwrap_used)]

use std::f32::consts::TAU;
use std::time::Duration;

use yapp_protocol::soundboard::{LONGEST, MAX_BYTES};

use super::original::{NoSound, Original};
use super::*;

const SECOND: Duration = Duration::from_secs(1);

/// A tone of 440 Hz in `rate` samples a second.
fn tone(rate: u32, seconds: f32) -> Vec<f32> {
    (0..(seconds * rate as f32) as usize)
        .map(|i| (TAU * 440.0 * i as f32 / rate as f32).sin() * 0.5)
        .collect()
}

/// A chunk of a WAV file.
fn chunk(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut chunk = name.to_vec();
    chunk.extend((body.len() as u32).to_le_bytes());
    chunk.extend(body);
    chunk.resize(chunk.len().next_multiple_of(2), 0);
    chunk
}

fn format(kind: u16, channels: u16, rate: u32, bits: u16) -> Vec<u8> {
    let frame = channels * (bits / 8);
    let mut format = Vec::new();
    format.extend(kind.to_le_bytes());
    format.extend(channels.to_le_bytes());
    format.extend(rate.to_le_bytes());
    format.extend(rate.wrapping_mul(frame.into()).to_le_bytes());
    format.extend(frame.to_le_bytes());
    format.extend(bits.to_le_bytes());
    format
}

fn riff(chunks: &[Vec<u8>]) -> Vec<u8> {
    let mut file = b"RIFF\0\0\0\0WAVE".to_vec();
    file.extend(chunks.concat());
    file
}

/// `sound` on every one of `channels` channels of a WAV file.
fn wav(sound: &[f32], kind: u16, channels: u16, rate: u32, bits: u16) -> Vec<u8> {
    let mut data = Vec::new();
    for s in sound {
        for _ in 0..channels {
            match (kind, bits) {
                (1, 8) => data.push((s * 127.0 + 128.0) as u8),
                (1, 16) => data.extend(((s * 32_767.0) as i16).to_le_bytes()),
                (1, 24) => data.extend(&((s * 8_388_607.0) as i32).to_le_bytes()[..3]),
                (1, 32) => data.extend(((f64::from(*s) * 2_147_483_647.0) as i32).to_le_bytes()),
                _ => data.extend(s.to_le_bytes()),
            }
        }
    }
    riff(&[
        chunk(b"fmt ", &format(kind, channels, rate, bits)),
        chunk(b"data", &data),
    ])
}

fn usual(sound: &[f32]) -> Vec<u8> {
    wav(sound, 1, 1, 48_000, 16)
}

/// How much of `samples` is a tone of `pitch`, from 0 to 1.
fn share(samples: &[f32], pitch: f32) -> f32 {
    let (mut sin, mut cos, mut all) = (0.0, 0.0, 0.0);
    for (i, s) in samples.iter().enumerate() {
        let at = TAU * pitch * i as f32 / 48_000.0;
        sin += s * at.sin();
        cos += s * at.cos();
        all += s * s;
    }
    2.0 * (sin * sin + cos * cos) / (all * samples.len() as f32)
}

/// How long `file` says it plays, which is what the server takes.
fn lasts(file: &[u8]) -> Duration {
    yapp_ogg_opus::Recording::read(file, yapp_protocol::soundboard::LONGEST)
        .unwrap()
        .length()
}

/// What others hear of `file` from its middle on, away from where it fades.
fn heard(file: &[u8]) -> Vec<f32> {
    let even = EvenSound::read(file).unwrap();
    let samples = even.samples();
    samples[samples.len() / 4..samples.len() * 3 / 4].to_vec()
}

#[test]
fn every_usual_wav_becomes_a_sound_at_its_own_pitch() {
    for rate in [
        8_000, 11_025, 16_000, 22_050, 44_100, 44_056, 48_000, 96_000, 192_000,
    ] {
        let file = wav(&tone(rate, 1.0), 1, 2, rate, 16);
        let original = Original::read(&file).unwrap();
        assert_eq!(original.length(), SECOND, "{rate}");
        let sound = original.cut(Duration::ZERO, SECOND).unwrap();
        assert_eq!(lasts(&sound), SECOND, "{rate}");
        let share = share(&heard(&sound), 440.0);
        assert!(share > 0.99, "{rate} Hz: {share}");
    }
    for (kind, bits, channels) in [(1, 8, 1), (1, 24, 2), (1, 32, 6), (3, 32, 1)] {
        let file = wav(&tone(48_000, 1.0), kind, channels, 48_000, bits);
        let sound = Original::read(&file).unwrap().cut(Duration::ZERO, SECOND);
        let share = share(&heard(&sound.unwrap()), 440.0);
        assert!(share > 0.98, "{bits} bits, {channels} channels: {share}");
    }
}

#[test]
fn a_pitch_too_high_for_48_khz_doesnt_come_back_as_a_lower_one() {
    // 40 kHz would come back as 8.
    let high: Vec<f32> = (0..96_000)
        .map(|i| (TAU * 40_000.0 * i as f32 / 96_000.0).sin() * 0.5)
        .collect();
    let file = wav(&high, 1, 1, 96_000, 16);
    let sound = Original::read(&file).unwrap().cut(Duration::ZERO, SECOND);
    // All that's left is where it begins and ends, if anything.
    let left = sound.map(|s| share(&heard(&s), 8_000.0));
    assert!(left.clone().is_err() || left.unwrap() < 0.01);
}

#[test]
fn the_part_chosen_is_what_is_heard() {
    // Quiet, but for the third second.
    let mut sound = vec![0.0; 2 * 48_000];
    sound.extend(tone(48_000, 1.0));
    sound.extend(vec![0.0; 48_000]);
    let original = Original::read(&usual(&sound)).unwrap();
    assert_eq!(
        original.waveform(4),
        [0.0, 0.0, 1.0, 0.0],
        "as tall as its loudest part"
    );
    assert_eq!(
        original.cut(Duration::ZERO, 2 * SECOND),
        Err(NoSound::Silent)
    );
    let part = original.cut(2 * SECOND, SECOND).unwrap();
    assert!(share(&heard(&part), 440.0) > 0.99);
    // Past the end, it's the last there is.
    let last = original.cut(60 * SECOND, 2 * SECOND).unwrap();
    assert_eq!(lasts(&last), 2 * SECOND);
    let all = original.cut(Duration::ZERO, 60 * SECOND).unwrap();
    assert_eq!(lasts(&all), 4 * SECOND);
}

#[test]
fn the_longest_noise_fits_what_the_server_takes() {
    let mut rng = fastrand::Rng::with_seed(7);
    let noise: Vec<f32> = (0..6 * 48_000).map(|_| rng.f32() * 2.0 - 1.0).collect();
    let original = Original::read(&usual(&noise)).unwrap();
    let sound = original.cut(Duration::ZERO, 6 * SECOND).unwrap();
    assert!(sound.len() as u64 <= MAX_BYTES, "{}", sound.len());
    assert_eq!(lasts(&sound), LONGEST);
}

#[test]
fn nothing_else_of_the_file_is_in_the_sound() {
    let mut file = usual(&tone(48_000, 1.0));
    let secret = b"INFOIART\x08\0\0\0Ada's Mac";
    file.splice(12..12, chunk(b"LIST", secret));
    let sound = Original::read(&file).unwrap().cut(Duration::ZERO, SECOND);
    let sound = sound.unwrap();
    assert!(!sound.windows(3).any(|w| w == b"Ada"));

    // A sound is an Ogg Opus file too, so what is read comes back the same way.
    let again = Original::read(&sound).unwrap();
    assert_eq!(again.length(), SECOND);
    let sound = again.cut(Duration::ZERO, SECOND).unwrap();
    assert!(share(&heard(&sound), 440.0) > 0.99);
}

#[test]
fn a_wav_may_say_little_about_itself_but_must_be_one() {
    let sound = tone(48_000, 1.0);
    // Its form said further on, as with 24 bits; and a size never filled in.
    let mut extensible = format(0xFFFE, 1, 48_000, 16);
    extensible.extend([22, 0, 16, 0, 4, 0, 0, 0]);
    extensible.extend(1_u16.to_le_bytes());
    extensible.extend([0; 14]);
    let mut data = usual(&sound).split_off(36);
    data[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    let file = riff(&[chunk(b"fmt ", &extensible), data.clone()]);
    assert_eq!(Original::read(&file).unwrap().length(), SECOND);

    data[4..8].copy_from_slice(&0_u32.to_le_bytes());
    let file = riff(&[chunk(b"fmt ", &extensible), data.clone()]);
    assert_eq!(Original::read(&file).unwrap().length(), SECOND);

    let read = |chunks: &[Vec<u8>]| Original::read(&riff(chunks)).err();
    let with = |format: Vec<u8>| read(&[chunk(b"fmt ", &format), data.clone()]);
    assert_eq!(with(format(1, 1, 48_000, 16)), None);
    for (what, format) in [
        ("a codec", format(2, 1, 48_000, 16)),
        ("no channels", format(1, 0, 48_000, 16)),
        ("too many channels", format(1, 9, 48_000, 16)),
        ("no rate", format(1, 1, 0, 16)),
        ("too high a rate", format(1, 1, u32::MAX, 16)),
        ("odd bits", format(1, 1, 48_000, 12)),
    ] {
        assert_eq!(with(format), Some(NoSound::OtherWav), "{what}");
    }
    let mut lying = format(1, 2, 48_000, 16);
    lying[12] = 1;
    assert_eq!(with(lying), Some(NoSound::Damaged), "a frame too small");
    assert_eq!(with(vec![1, 0]), Some(NoSound::Damaged), "cut short");
    assert_eq!(read(&[]), Some(NoSound::Damaged), "nothing in it");
    assert_eq!(read(&[data]), Some(NoSound::Damaged), "no form");
    let none = [
        chunk(b"fmt ", &format(1, 1, 48_000, 16)),
        chunk(b"data", &[]),
    ];
    assert_eq!(read(&none), Some(NoSound::Empty));
}

#[test]
fn what_it_cant_use_is_said_plainly() {
    let read = |file: &[u8]| Original::read(file).err();
    assert_eq!(read(b"ID3\x04rest of it"), Some(NoSound::Mp3));
    assert_eq!(read(&[0xFF, 0xFB, 0x90, 0x64]), Some(NoSound::Mp3));
    assert_eq!(read(&[0xFF, 0xF1, 0x50, 0x80]), Some(NoSound::OtherFile));
    let text: Vec<u8> = "\u{FEFF}notes"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert_eq!(read(&text), Some(NoSound::OtherFile), "begins like an MP3");
    assert_eq!(read(b""), Some(NoSound::OtherFile));
    assert_eq!(read(b"RIFF1234AVI rest"), Some(NoSound::OtherFile));
    assert_eq!(read(b"OggS, or so it says"), Some(NoSound::Damaged));
    // A page with one packet, where its header and its table end.
    let ogg = |packet: &[u8]| {
        let mut page = b"OggS\0\x02".to_vec();
        page.resize(26, 0);
        page.extend([1, packet.len() as u8]);
        page.extend(packet);
        page
    };
    assert_eq!(read(&ogg(b"\x01vorbis\0\0")), Some(NoSound::Vorbis));
    assert!(NoSound::Mp3.to_string().contains("WAV"));
    let long = wav(&vec![0.1; 301 * 8_000], 1, 1, 8_000, 8);
    assert_eq!(read(&long), Some(NoSound::TooLong));
    let large = vec![0; Original::MAX_BYTES as usize + 1];
    assert_eq!(read(&large), Some(NoSound::TooLarge));
}

/// Whatever the bytes: an answer or an error, and what passes makes a sound or says why not.
#[test]
fn files_changed_at_random_never_panic() {
    let mut rng = fastrand::Rng::with_seed(0x50D4);
    let short = tone(48_000, 0.2);
    let ogg = Original::read(&usual(&short)).unwrap();
    let ogg = ogg.cut(Duration::ZERO, SECOND).unwrap();
    for good in [usual(&short), wav(&short, 3, 2, 44_100, 32), ogg] {
        for _ in 0..1_000 {
            let mut bytes = good.clone();
            for _ in 0..rng.usize(1..5) {
                // Mostly where the file says what it is.
                let most = if rng.bool() {
                    60.min(bytes.len())
                } else {
                    bytes.len()
                };
                let at = rng.usize(..most);
                bytes[at] = rng.u8(..);
            }
            if rng.u8(..4) == 0 {
                bytes.truncate(rng.usize(..bytes.len()));
            }
            let Ok(original) = Original::read(&bytes) else {
                continue;
            };
            assert!(original.length() <= Original::LONGEST);
            assert_eq!(original.waveform(50).len(), 50);
            let start = Duration::from_millis(rng.u64(..500));
            if let Ok(sound) = original.cut(start, SECOND) {
                assert!(sound.len() as u64 <= MAX_BYTES);
                assert!(EvenSound::read(&sound).is_ok());
            }
        }
    }
}
