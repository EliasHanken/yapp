//! The files in ../samples are ours: half a second of silence, then half a second of a tone.
//! `varying.mp3` has a variable bit rate and LAME's tag, `plain.mp3` no tag at all.
#![allow(clippy::unwrap_used)]

use std::panic;

use super::*;

const VARYING: &[u8] = include_bytes!("../samples/varying.mp3");
const PLAIN: &[u8] = include_bytes!("../samples/plain.mp3");
const VORBIS: &[u8] = include_bytes!("../samples/tone.ogg");

const SECOND: Duration = Duration::from_secs(1);

fn read(file: &[u8]) -> Result<Duration, NoSound> {
    Original::read(file).map(|sound| sound.length())
}

/// When the tone begins, in milliseconds.
fn begins(file: &[u8]) -> usize {
    let sound = Original::read(file).unwrap();
    let parts = sound.length().as_millis() as usize;
    let loud = |part: &f32| *part > 0.5;
    sound.waveform(parts).iter().position(loud).unwrap()
}

/// `packets` as one stream in Ogg, each on a page of its own, that ends at `position`.
fn ogg(packets: &[Vec<u8>], position: u64) -> Vec<u8> {
    let mut file = Vec::new();
    for (number, packet) in packets.iter().enumerate() {
        let start = file.len();
        let flags = if number == 0 { 2 } else { 0 };
        file.extend([b'O', b'g', b'g', b'S', 0, flags]);
        file.extend(position.to_le_bytes());
        file.extend([7, 0, 0, 0]);
        file.extend((number as u32).to_le_bytes());
        file.extend([0; 4]);
        file.push((packet.len() / 255 + 1) as u8);
        file.extend(vec![255; packet.len() / 255]);
        file.push((packet.len() % 255) as u8);
        file.extend(packet);
        let sum = file[start..].iter().fold(0_u32, |sum, byte| {
            (0..8).fold(sum ^ u32::from(*byte) << 24, |sum, _| {
                sum << 1 ^ if sum >> 31 == 1 { 0x04C1_1DB7 } else { 0 }
            })
        });
        file[start + 22..start + 26].copy_from_slice(&sum.to_le_bytes());
    }
    file
}

fn vorbis_packets() -> Vec<Vec<u8>> {
    let mut packets = Vec::new();
    yapp_ogg_opus::packets::<NoSound>(VORBIS, |packet| {
        packets.push(packet.to_vec());
        Ok(())
    })
    .unwrap();
    packets
}

fn id3(size: usize, footer: bool) -> Vec<u8> {
    let mut tag = b"ID3\x04\0".to_vec();
    tag.push(if footer { 0x10 } else { 0 });
    tag.extend([21, 14, 7, 0].map(|by| (size >> by & 0x7F) as u8));
    // A picture may look like frames.
    tag.extend(PLAIN.iter().cycle().take(size));
    tag.resize(tag.len() + if footer { 10 } else { 0 }, 0);
    tag
}

#[test]
fn what_went_in_comes_out_without_what_the_encoder_put_around_it() {
    // This one's encoder filled up its last block, and doesn't say so.
    let more = read(VORBIS).unwrap() - SECOND;
    assert!(more < Duration::from_millis(2), "{more:?}");
    let vorbis = ogg(&vorbis_packets(), 44_100);
    for (name, file) in [("mp3", VARYING), ("vorbis", &vorbis)] {
        assert_eq!(read(file), Ok(SECOND), "{name}");
        assert!((499..=501).contains(&begins(file)), "{name}");
    }
    // Nothing in it says how much was put before the sound.
    let more = read(PLAIN).unwrap() - SECOND;
    assert!(more < Duration::from_millis(120), "{more:?}");
}

#[test]
fn tags_are_stepped_over_whatever_they_hold() {
    let cover = id3(3_000_000, false);
    let two = [id3(500, true), id3(9, false)].concat();
    let after = [b"TAG".to_vec(), vec![b' '; 125]].concat();
    for file in [
        [&cover, VARYING].concat(),
        [&two, VARYING, &after].concat(),
        [&cover, &[0; 5_000][..], VARYING].concat(),
    ] {
        assert_eq!(begins(&file), begins(VARYING));
    }
    assert_eq!(read(&cover[..2_000_000]), Err(NoSound::Damaged));
    assert_eq!(read(&cover), Err(NoSound::Damaged), "nothing behind it");
    let other = [&two[..], b"fLaC and so on"].concat();
    assert_eq!(read(&other), Err(NoSound::OtherFile));
}

/// A tag of APEv2, which stands at the end.
fn ape(value: &[u8], header: bool) -> Vec<u8> {
    let item = [
        &(value.len() as u32).to_le_bytes(),
        &[2, 0, 0, 0][..],
        b"Cover Art\0",
        value,
    ];
    let item = item.concat();
    let end = |flags: u32| {
        let size = item.len() as u32 + 32;
        let numbers = [2_000, size, 1, flags << 24, 0, 0].map(u32::to_le_bytes);
        [b"APETAGEX", numbers.as_flattened()].concat()
    };
    match header {
        true => [end(0xA0), item.clone(), end(0x80)].concat(),
        false => [item.clone(), end(0)].concat(),
    }
}

#[test]
fn tags_at_the_end_are_no_sound() {
    let id3v1 = [b"TAG".to_vec(), vec![b' '; 125]].concat();
    let short = &PLAIN[..PLAIN.len() / 3];
    // Pictures that look like frames, and that look like broken ones.
    let broken = [0xFF, 0xFB, 0x90, 0x64].repeat(20_000);
    for sound in [VARYING, PLAIN, short] {
        for picture in [PLAIN, &broken] {
            for tags in [
                id3v1.clone(),
                ape(picture, true),
                [ape(picture, true), id3v1.clone()].concat(),
                [ape(picture, false), id3v1.clone()].concat(),
            ] {
                assert_eq!(read(&[sound, &tags].concat()), read(sound));
            }
        }
    }
    // One that says it's longer than the file, and nothing but tags.
    let mut lie = ape(&[], false);
    let size = lie.len() - 20;
    lie[size..size + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(read(&[VARYING, &lie].concat()).is_ok());
    for tags in [&lie, &id3v1, &ape(&broken, true)] {
        assert!(read(&[&id3(9, false), &tags[..]].concat()).is_err());
    }
}

#[test]
fn a_header_that_lies_about_the_length_changes_nothing() {
    let frames = 8 + VARYING.windows(4).position(|w| w == b"Xing").unwrap();
    for lie in [0_u32, 1, 1_000_000, u32::MAX] {
        let mut file = VARYING.to_vec();
        file[frames..frames + 4].copy_from_slice(&lie.to_be_bytes());
        let more = read(&file).unwrap().checked_sub(SECOND).unwrap();
        assert!(more < Duration::from_millis(60), "{lie}: {more:?}");
    }
    let packets = vorbis_packets();
    for lie in [0, 1, u64::MAX - 1] {
        let more = read(&ogg(&packets, lie)).unwrap().checked_sub(SECOND);
        assert!(more.unwrap() < Duration::from_millis(60), "{lie}");
    }
    // A short one, whose end isn't known.
    let short = read(&ogg(&packets[..10], 0)).unwrap();
    assert!(short > Duration::from_millis(100), "{short:?}");
}

#[test]
fn a_file_is_too_long_by_what_it_plays() {
    // The first frame of each says there's one second.
    assert_eq!(read(&VARYING.repeat(310)), Err(NoSound::TooLong));
    let mut packets = vorbis_packets();
    let sound = packets.split_off(3);
    packets.extend(sound.iter().cycle().take(sound.len() * 310).cloned());
    assert_eq!(read(&ogg(&packets, 44_100)), Err(NoSound::TooLong));
}

#[test]
fn an_mp3_that_was_cut_off_plays_what_is_there() {
    let half = read(&VARYING[..VARYING.len() * 2 / 3]).unwrap();
    assert!(half > SECOND / 2 && half < SECOND, "{half:?}");
    for end in (0..VARYING.len()).step_by(53) {
        if let Ok(length) = read(&VARYING[..end]) {
            assert!(length <= SECOND + Duration::from_millis(60), "{end}");
        }
    }
    for end in (4..VORBIS.len()).step_by(53) {
        assert!(read(&VORBIS[..end]).is_err(), "{end}");
    }
}

#[test]
fn a_vorbis_header_is_checked_before_it_is_used() {
    let with = |change: &dyn Fn(&mut Vec<Vec<u8>>)| {
        let mut packets = vorbis_packets();
        change(&mut packets);
        read(&ogg(&packets, 44_100))
    };
    assert_eq!(with(&|_| {}), Ok(SECOND));
    assert_eq!(with(&|p| p[0][11] = 9), Err(NoSound::OtherVorbis));
    assert_eq!(with(&|p| p[0][11] = 0), Err(NoSound::OtherVorbis));
    for rate in [0, 7_999, 192_001, u32::MAX] {
        let change = |p: &mut Vec<Vec<u8>>| p[0][12..16].copy_from_slice(&rate.to_le_bytes());
        assert_eq!(with(&change), Err(NoSound::OtherVorbis), "{rate}");
    }
    assert_eq!(with(&|p| p[0].truncate(13)), Err(NoSound::Damaged));
    assert_eq!(with(&|p| p.truncate(2)), Err(NoSound::Damaged));
    assert_eq!(with(&|p| drop(p.remove(2))), Err(NoSound::Damaged));
    assert_eq!(with(&|p| p.truncate(3)), Err(NoSound::Empty));
    assert_eq!(
        with(&|p| p[2] = codebooks(1, 1 << 17, 32)),
        Err(NoSound::Damaged)
    );
}

/// The decoder takes its setup from behind the thirty bytes of the first header.
#[test]
fn a_setup_behind_the_first_header_is_not_used() {
    let harmless = codebooks(20, 1 << 12, 8);
    let hidden = |setup: &[u8]| {
        let mut packets = vorbis_packets();
        packets[0].extend(setup);
        packets[2] = harmless.clone();
        read(&ogg(&packets, 44_100))
    };
    assert_eq!(hidden(&vorbis_packets()[2]), Err(NoSound::Damaged));
    let bomb = codebooks(256, 1 << 17, 32);
    assert_eq!(hidden(&bomb), Err(NoSound::Damaged));
    // What is measured is what the decoder is given.
    let first = vorbis_packets()[0].clone();
    assert_eq!(
        setup::check(&[first, bomb, harmless.clone()].concat()),
        None
    );
}

/// A setup header with `count` codebooks, whose entries all have codes equally long, and
/// nothing after them.
fn codebooks(count: u32, entries: u32, dimensions: u32) -> Vec<u8> {
    // Each number of a type 1 table takes one bit here.
    let fits = |n: &u32| n.checked_pow(dimensions).is_some_and(|all| all <= entries);
    let numbers = (1..=entries).take_while(fits).count();
    let mut bits = Vec::new();
    let mut put = |value: u32, size: u32| bits.extend((0..size).map(|i| value >> i & 1 == 1));
    put(count - 1, 8);
    for _ in 0..count {
        put(0x56_43_42, 24);
        put(dimensions, 16);
        put(entries, 24);
        put(1, 1);
        put(entries.ilog2() - 1, 5);
        put(entries, entries.ilog2() + 1);
        put(1, 4);
        // The smallest number, the step, how many bits a number has, and a flag.
        (0..64 + 4 + 1).for_each(|_| put(0, 1));
        (0..numbers).for_each(|_| put(0, 1));
    }
    let byte = |bits: &[bool]| bits.iter().rev().fold(0, |n, bit| n << 1 | u8::from(*bit));
    let body: Vec<u8> = bits.chunks(8).map(byte).collect();
    [b"\x05vorbis".to_vec(), body].concat()
}

#[test]
fn codebooks_that_would_take_much_memory_are_refused() {
    let real = &vorbis_packets()[2];
    let check = |setup: &[u8]| setup::check(&[&[0; FIRST], setup].concat());
    assert_eq!(check(real), Some(()));
    assert_eq!(check(&codebooks(20, 1 << 12, 8)), Some(()));
    // Four gigabytes in ten kilobytes; many small ones; and what can't be.
    let bomb = codebooks(256, 1 << 17, 32);
    assert!(bomb.len() < 10_000);
    assert_eq!(check(&bomb), None);
    assert_eq!(check(&codebooks(256, 1 << 10, 8)), None);
    assert_eq!(check(&codebooks(1, 1 << 12, 2_000)), None);
    assert_eq!(check(&codebooks(1, 1 << 4, 0)), None);
    for end in 0..real.len() / 2 {
        check(&real[..end]);
    }
}

/// Whatever the bytes: an answer or an error, and no panic gets out.
#[test]
fn files_changed_at_random_get_an_answer() {
    let mut panics = 0;
    let mut answer = |file: &[u8], decode: fn(Vec<u8>, Instant) -> Result<Original, NoSound>| {
        let answer = read(file);
        // A panic is told as damage. Which of these are?
        if answer == Err(NoSound::Damaged) {
            let (file, until) = (file.to_vec(), Instant::now() + 20 * SECOND);
            panics += usize::from(panic::catch_unwind(|| decode(file, until)).is_err());
        }
        answer.unwrap_or(SECOND)
    };
    let mut rng = fastrand::Rng::with_seed(0x3A3);
    let change = |bytes: &mut Vec<u8>, rng: &mut fastrand::Rng| {
        for _ in 0..rng.usize(1..6) {
            let at = rng.usize(..bytes.len());
            bytes[at] = rng.u8(..);
        }
    };
    for good in [VARYING, PLAIN] {
        for _ in 0..150 {
            let mut file = good.to_vec();
            change(&mut file, &mut rng);
            assert!(answer(&file, mp3) < 2 * SECOND);
        }
    }
    let packets = vorbis_packets();
    for _ in 0..300 {
        let mut packets = packets.clone();
        // Its headers as often as its sound.
        let last = if rng.bool() { 3 } else { packets.len() };
        let at = rng.usize(..last);
        change(&mut packets[at], &mut rng);
        assert!(answer(&ogg(&packets, 44_100), vorbis) < 10 * SECOND);
    }
    for _ in 0..50 {
        let mut noise: Vec<u8> = (0..20_000).map(|_| rng.u8(..)).collect();
        noise[..2].copy_from_slice(&[0xFF, 0xFB]);
        assert!(answer(&noise, mp3) < 60 * SECOND);
    }
    // Not one of the 650. A new version of the decoders may change that.
    assert_eq!(panics, 0);
}

#[test]
fn a_decoder_that_panics_or_never_ends_takes_nothing_with_it() {
    let short = Duration::from_millis(10);
    let panics = apart(&[], short, |_, _| panic!("as a decoder might"));
    assert_eq!(panics.err(), Some(NoSound::Damaged));
    let hangs = apart(&[], short, |_, _| {
        thread::sleep(5 * SECOND);
        Err(NoSound::Empty)
    });
    assert_eq!(hangs.err(), Some(NoSound::TooSlow));
    for (file, read) in [(VARYING, mp3 as fn(_, _) -> _), (VORBIS, vorbis)] {
        let late = apart(file, Duration::ZERO, read);
        assert_eq!(late.err(), Some(NoSound::TooSlow));
    }
}
