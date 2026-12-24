//! What a track says of its codec (a "sample entry"): the fields and parts a decoder needs,
//! and nothing else. The names of the camera and of the program that encoded it go here.

use crate::Error;
use crate::parts::{Fields, Name, Put, find, need, part, parts};
use crate::track::Role;

/// The most different ways of encoding in one track. One is usual.
const MAX_ENTRIES: u32 = 16;
/// The most a codec needs to be told beforehand, in one part.
const MAX_SETUP: usize = 4096;

/// The descriptions of `role`'s track, from the bytes of its `stsd`, written anew. `whole`
/// says of each data reference whether it's this very file.
pub(crate) fn rewrite(stsd: &[u8], role: Role, whole: &[bool]) -> Result<Vec<u8>, Error> {
    let mut fields = Fields::new(stsd);
    let version = fields.version()?.0;
    let count = fields.u32()?;
    if !(1..=MAX_ENTRIES).contains(&count) {
        return Err(Error::Damaged);
    }
    let mut out = Vec::new();
    out.put_u32(u32::from(version) << 24);
    out.put_u32(count);
    let mut entries = parts(fields.rest());
    for _ in 0..count {
        let (codec, body) = entries.next().ok_or(Error::Damaged)??;
        let mut fields = Fields::new(body);
        fields.take(6)?;
        let from = usize::from(fields.u16()?).checked_sub(1);
        match from.and_then(|n| whole.get(n)) {
            Some(true) => {}
            // Its pictures or sound are in another file, or at an address.
            Some(false) => return Err(Error::OtherKind),
            None => return Err(Error::Damaged),
        }
        let written = match role {
            Role::Picture => picture(&codec, fields)?,
            Role::Sound => sound(&codec, fields, version)?,
        };
        part(&mut out, &codec, |out| {
            out.put(&[0; 6]);
            out.put_u16(1);
            out.put(&written);
        });
    }
    Ok(out)
}

fn picture(codec: &Name, mut fields: Fields) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    // Version and revision, who made the encoder, and qualities from 1991.
    fields.take(16)?;
    out.put(&[0; 16]);
    // Width, height, density, a reserved field and the pictures in a sample.
    out.put(fields.take(18)?);
    // The encoder's or the camera's name.
    fields.take(32)?;
    out.put(&[0; 32]);
    // Depth, and that no table of colours follows.
    out.put(fields.take(4)?);
    let rest = fields.rest();
    let setup = |name| need(rest, name);
    match codec {
        b"avc1" | b"avc3" => avc(&mut out, setup(b"avcC")?)?,
        b"hvc1" | b"hev1" => hevc(&mut out, setup(b"hvcC")?)?,
        b"av01" => as_it_is(&mut out, b"av1C", setup(b"av1C")?)?,
        _ => return Err(Error::OtherKind),
    }
    for look in parts(rest) {
        let (name, body) = look?;
        let known = |(n, sizes): &(&Name, &[usize])| **n == name && sizes.contains(&body.len());
        if LOOKS.iter().any(known) {
            part(&mut out, &name, |out| out.put(body));
        }
    }
    Ok(out)
}

/// What says how the decoded pictures are to look, each with the sizes it can have: all of
/// them numbers. A colour profile isn't among them, since it can name who made it.
const LOOKS: [(&Name, &[usize]); 11] = [
    // The colour space, as MOV (`nclc`) and as MP4 (`nclx`) write it.
    (b"colr", &[10, 11]),
    (b"gama", &[4]),
    // Pixels that aren't square, the part that shows, interlacing.
    (b"pasp", &[8]),
    (b"clap", &[32]),
    (b"fiel", &[2]),
    // HDR: the screen it was made on, its brightest light and the room it's meant for...
    (b"mdcv", &[24]),
    (b"clli", &[4]),
    (b"amve", &[8]),
    // ...and Dolby Vision, as phones record it.
    (b"dvcC", &[24]),
    (b"dvvC", &[24]),
    (b"btrt", &[12]),
];

/// Takes `count` sets of a codec's settings over, each with its length before it.
fn sets(fields: &mut Fields, kept: &mut Vec<u8>, count: u16) -> Result<(), Error> {
    for _ in 0..count {
        let length = fields.u16()?;
        kept.put_u16(length);
        kept.put(fields.take(length.into())?);
    }
    Ok(())
}

/// H.264's setup, up to the end of what it says it holds.
fn avc(out: &mut Vec<u8>, setup: &[u8]) -> Result<(), Error> {
    let mut fields = Fields::new(setup);
    let mut kept = Vec::new();
    let [version, profile, compatible, level, length, count] = fields.array()?;
    if version != 1 {
        return Err(Error::Damaged);
    }
    kept.put(&[version, profile, compatible, level, length, count]);
    sets(&mut fields, &mut kept, u16::from(count & 0x1F))?;
    let more = fields.u8()?;
    kept.put(&[more]);
    sets(&mut fields, &mut kept, more.into())?;
    // Only the high profiles have these, and not every encoder writes them.
    if matches!(profile, 100 | 110 | 122 | 144) && fields.rest().len() >= 4 {
        let [colours, bright, coloured, extra] = fields.array()?;
        kept.put(&[colours, bright, coloured, extra]);
        sets(&mut fields, &mut kept, extra.into())?;
    }
    as_it_is(out, b"avcC", &kept)
}

/// HEVC's setup, up to the end of what it says it holds.
fn hevc(out: &mut Vec<u8>, setup: &[u8]) -> Result<(), Error> {
    let mut fields = Fields::new(setup);
    let mut kept = fields.take(22)?.to_vec();
    if kept.first() != Some(&1) {
        return Err(Error::Damaged);
    }
    let kinds = fields.u8()?;
    kept.put(&[kinds]);
    for _ in 0..kinds {
        kept.put(&[fields.u8()?]);
        let count = fields.u16()?;
        kept.put_u16(count);
        sets(&mut fields, &mut kept, count)?;
    }
    as_it_is(out, b"hvcC", &kept)
}

fn as_it_is(out: &mut Vec<u8>, name: &Name, body: &[u8]) -> Result<(), Error> {
    if body.len() > MAX_SETUP {
        return Err(Error::Damaged);
    }
    part(out, name, |out| out.put(body));
    Ok(())
}

fn sound(codec: &Name, mut fields: Fields, stsd_version: u8) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let version = fields.u16()?;
    out.put_u16(version);
    // Revision, and who made the encoder.
    fields.take(6)?;
    out.put(&[0; 6]);
    // Channels, bits, two fields from MOV and the rate.
    out.put(fields.take(12)?);
    // MOV has longer descriptions, and MP4 one that only says it's another version.
    match (stsd_version, version) {
        (_, 0) | (1, 1) => {}
        (0, 1) => out.put(fields.take(16)?),
        (0, 2) => out.put(fields.take(36)?),
        _ => return Err(Error::Damaged),
    }
    let rest = fields.rest();
    // MOV puts the setup one level deeper.
    let wave = find(rest, b"wave")?;
    let setup = |name| match find(rest, name)? {
        Some(found) => Ok(found),
        None => need(wave.ok_or(Error::Damaged)?, name),
    };
    let mut told = Vec::new();
    match codec {
        b"mp4a" => aac(&mut told, setup(b"esds")?)?,
        b"Opus" => as_it_is(&mut told, b"dOps", setup(b"dOps")?)?,
        _ => return Err(Error::OtherKind),
    }
    match wave {
        Some(_) => part(&mut out, b"wave", |out| {
            part(out, b"frma", |out| out.put(codec));
            if codec == b"mp4a" {
                part(out, b"mp4a", |out| out.put_u32(0));
            }
            out.put(&told);
            part(out, &[0; 4], |_| {});
        }),
        None => out.put(&told),
    }
    // Which speaker each channel is for: a number, or one for each channel and its place.
    if let Some(layout) = find(rest, b"chan")? {
        let mut fields = Fields::new(layout);
        let head = fields.take(16)?;
        let speakers = fields.clone().rest().len() / 20;
        let count = Fields::new(&head[12..]).u32()?;
        if count as usize <= speakers.min(64) {
            part(&mut out, b"chan", |out| {
                out.put(&layout[..16 + count as usize * 20]);
            });
        }
    }
    Ok(out)
}

/// The kinds of descriptor in an `esds`.
const STREAM: u8 = 3;
const DECODER: u8 = 4;
const SETUP: u8 = 5;

/// AAC's setup: which kind of sound it is, its rates, and the few bytes its decoder needs.
fn aac(out: &mut Vec<u8>, esds: &[u8]) -> Result<(), Error> {
    let mut fields = Fields::new(esds);
    fields.version()?;
    let mut stream = Fields::new(descriptor(&mut fields, STREAM)?);
    stream.u16()?;
    // It depends on another stream, is at an address, or has another's clock.
    if stream.u8()? & 0xE0 != 0 {
        return Err(Error::OtherKind);
    }
    let mut decoder = Fields::new(descriptor(&mut stream, DECODER)?);
    let rates = decoder.take(13)?;
    let setup = match decoder.rest() {
        [] => None,
        _ => Some(descriptor(&mut decoder, SETUP)?),
    };
    if setup.is_some_and(|s| s.len() > MAX_SETUP) {
        return Err(Error::Damaged);
    }
    part(out, b"esds", |out| {
        out.put_u32(0);
        put_descriptor(out, STREAM, |out| {
            out.put(&[0; 3]);
            put_descriptor(out, DECODER, |out| {
                out.put(rates);
                if let Some(setup) = setup {
                    put_descriptor(out, SETUP, |out| out.put(setup));
                }
            });
            // How its parts are cut: as MP4 says it always is.
            put_descriptor(out, 6, |out| out.put(&[2]));
        });
    });
    Ok(())
}

/// The next descriptor, which has to be `kind`: a byte, its length in up to four bytes of
/// seven bits each, and its bytes.
fn descriptor<'a>(fields: &mut Fields<'a>, kind: u8) -> Result<&'a [u8], Error> {
    if fields.u8()? != kind {
        return Err(Error::Damaged);
    }
    let mut length = 0;
    for _ in 0..4 {
        let byte = fields.u8()?;
        length = length << 7 | usize::from(byte & 0x7F);
        if byte & 0x80 == 0 {
            return fields.take(length);
        }
    }
    Err(Error::Damaged)
}

fn put_descriptor(out: &mut Vec<u8>, kind: u8, body: impl FnOnce(&mut Vec<u8>)) {
    let mut inside = Vec::new();
    body(&mut inside);
    out.put(&[kind]);
    for seven in [21, 14, 7] {
        out.put(&[0x80 | (inside.len() >> seven) as u8 & 0x7F]);
    }
    out.put(&[inside.len() as u8 & 0x7F]);
    out.put(&inside);
}
