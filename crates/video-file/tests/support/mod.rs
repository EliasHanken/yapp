//! A second reader, so what the crate writes isn't only checked by the crate itself. It
//! trusts the file: it's for good ones.
#![allow(dead_code)]

use std::io::Cursor;

use yapp_video_file::{Error, Video};

/// `bytes` written again without its notes.
pub fn cleaned(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let mut file = Cursor::new(bytes);
    let video = Video::read(&mut file)?;
    let mut out = Vec::new();
    video.write(&mut file, &mut out)?;
    assert_eq!(out.len() as u64, video.length(), "as long as it said");
    Ok(out)
}

pub fn holds(bytes: &[u8], words: &[u8]) -> bool {
    bytes.windows(words.len()).any(|w| w == words)
}

pub fn number(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
}

/// The parts of `bytes`: name, body.
pub fn parts(mut bytes: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut found = Vec::new();
    while bytes.len() >= 8 {
        let (head, long) = match number(bytes, 0) {
            1 => (16, number(bytes, 12) as usize),
            0 => (8, bytes.len()),
            n => (8, n as usize),
        };
        let Some(part) = bytes.get(..long) else { break };
        found.push((bytes[4..8].try_into().unwrap(), &part[head..]));
        bytes = &bytes[long..];
    }
    found
}

/// The body of the part at `path`, such as `moov/mvhd`.
pub fn at<'a>(bytes: &'a [u8], path: &str) -> Option<&'a [u8]> {
    path.split('/').try_fold(bytes, |inside, name| {
        let mut these = parts(inside).into_iter();
        Some(these.find(|(n, _)| n == name.as_bytes())?.1)
    })
}

pub fn tracks(file: &[u8]) -> Vec<&[u8]> {
    let moov = at(file, "moov").unwrap();
    let all = parts(moov).into_iter();
    all.filter(|(n, _)| n == b"trak").map(|(_, t)| t).collect()
}

pub fn role(track: &[u8]) -> &[u8] {
    &at(track, "mdia/hdlr").unwrap()[8..12]
}

/// The bytes of each sample of `track`, found by its tables.
pub fn samples<'a>(file: &'a [u8], track: &[u8]) -> Vec<&'a [u8]> {
    let table = |name: &str| at(track, &format!("mdia/minf/stbl/{name}"));
    let sizes = table("stsz").unwrap();
    let kinds = table("stsc").unwrap();
    let places: Vec<usize> = match (table("stco"), table("co64")) {
        (Some(t), _) => (0..number(t, 4) as usize)
            .map(|n| number(t, 8 + 4 * n) as usize)
            .collect(),
        (_, Some(t)) => (0..number(t, 4) as usize)
            .map(|n| (number(t, 8 + 8 * n) as usize) << 32 | number(t, 12 + 8 * n) as usize)
            .collect(),
        _ => panic!("no places"),
    };
    let mut found = Vec::new();
    for (chunk, mut place) in places.into_iter().enumerate() {
        let row = (0..number(kinds, 4) as usize)
            .rfind(|r| number(kinds, 8 + 12 * r) as usize <= chunk + 1)
            .unwrap();
        for _ in 0..number(kinds, 12 + 12 * row) {
            let long = match number(sizes, 4) {
                0 => number(sizes, 12 + 4 * found.len()),
                same => same,
            } as usize;
            found.push(&file[place..place + long]);
            place += long;
        }
    }
    found
}
