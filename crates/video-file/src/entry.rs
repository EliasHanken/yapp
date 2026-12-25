//! What a track says of its codec (a "sample entry"): the fields and parts a decoder needs,
//! and nothing else. The names of the camera and of the program that encoded it go here.

use crate::Error;
use crate::about::Codec;
use crate::coded::{self, Size};
use crate::parts::{Fields, Name, Put, find, need, part, parts};
use crate::track::Role;

/// The most different ways of encoding in one track. One is usual.
const MAX_ENTRIES: u32 = 16;
/// The most a codec needs to be told beforehand, in one part.
const MAX_SETUP: usize = 4096;

/// A track's descriptions, written anew.
pub(crate) struct Entries {
    pub(crate) written: Vec<u8>,
    pub(crate) count: u32,
    pub(crate) picture: Option<Picture>,
    /// `None` too if it's a kind of sound that doesn't play in a message.
    pub(crate) sound: Option<Sound>,
}

/// What a picture track's descriptions say of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Picture {
    pub(crate) codec: Codec,
    /// The size of its pictures.
    pub(crate) size: (u16, u16),
    /// See [`crate::About::coded`].
    pub(crate) coded: Option<Size>,
}

/// What a sound track's descriptions say of it, where all of them say the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sound {
    channels: u32,
    rate: u32,
}

impl Picture {
    /// This one, or this and another in the same track: pictures up to the larger of both.
    fn and(self, other: Picture) -> Picture {
        let same = self.codec == other.codec && self.size == other.size;
        Picture {
            coded: self.coded.zip(other.coded).filter(|_| same).map(larger),
            ..self
        }
    }
}

fn larger((a, b): (Size, Size)) -> Size {
    (a.0.max(b.0), a.1.max(b.1))
}

/// The largest size `read` finds in `sets`, if each is `size` but for what's cropped off:
/// less than one block of the largest kind.
fn coded_as(
    sets: &[&[u8]],
    read: fn(&[u8]) -> Result<Size, Error>,
    size: (u16, u16),
) -> Option<Size> {
    let cropped = |coded: u32, shown: u16| matches!(coded.checked_sub(shown.into()), Some(0..64));
    let sizes = sets.iter().map(|set| {
        let coded = read(set).ok();
        coded.filter(|coded| cropped(coded.0, size.0) && cropped(coded.1, size.1))
    });
    sizes.reduce(|a, b| a.zip(b).map(larger)).flatten()
}

/// The descriptions of `role`'s track, from the bytes of its `stsd`. `whole` says of each
/// data reference whether it's this very file.
pub(crate) fn rewrite(stsd: &[u8], role: Role, whole: &[bool]) -> Result<Entries, Error> {
    let mut fields = Fields::new(stsd);
    let version = fields.version()?.0;
    let count = fields.u32()?;
    if !(1..=MAX_ENTRIES).contains(&count) {
        return Err(Error::Damaged);
    }
    let mut out = Vec::new();
    out.put_u32(u32::from(version) << 24);
    out.put_u32(count);
    let mut seen = None;
    let mut heard = Vec::new();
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
            Role::Picture => {
                let (this, written) = picture(&codec, fields)?;
                seen = Some(seen.map_or(this, |seen: Picture| seen.and(this)));
                written
            }
            Role::Sound => {
                let (this, written) = sound(&codec, fields, version)?;
                heard.push(this);
                written
            }
        };
        part(&mut out, &codec, |out| {
            out.put(&[0; 6]);
            out.put_u16(1);
            out.put(&written);
        });
    }
    Ok(Entries {
        written: out,
        count,
        picture: seen,
        sound: match heard[..] {
            [first, ref others @ ..] if others.iter().all(|other| *other == first) => first,
            _ => None,
        },
    })
}

fn picture(name: &Name, mut fields: Fields) -> Result<(Picture, Vec<u8>), Error> {
    let mut out = Vec::new();
    // Version and revision, who made the encoder, and qualities from 1991.
    fields.take(16)?;
    out.put(&[0; 16]);
    let size = (fields.u16()?, fields.u16()?);
    out.put_u16(size.0);
    out.put_u16(size.1);
    // Density, a reserved field and the pictures in a sample.
    out.put(fields.take(14)?);
    // The encoder's or the camera's name.
    fields.take(32)?;
    out.put(&[0; 32]);
    // Depth, and that no table of colours follows.
    out.put(fields.take(4)?);
    let rest = fields.rest();
    let setup = |name| need(rest, name);
    let (codec, mut coded) = match name {
        b"avc1" | b"avc3" => {
            let sets = avc(&mut out, setup(b"avcC")?)?;
            (Codec::H264, coded_as(&sets, coded::h264, size))
        }
        b"hvc1" | b"hev1" => {
            let sets = hevc(&mut out, setup(b"hvcC")?)?;
            (Codec::Hevc, coded_as(&sets, coded::hevc, size))
        }
        b"av01" => {
            let heads = av1(&mut out, setup(b"av1C")?)?;
            (Codec::Av1, coded_as(&heads, coded::av1, size))
        }
        _ => return Err(Error::OtherKind),
    };
    // These may name another size in between their pictures, which nobody here reads.
    if matches!(name, b"avc3" | b"hev1") {
        coded = None;
    }
    for look in parts(rest) {
        let (name, body) = look?;
        let known = |(n, sizes): &(&Name, &[usize])| **n == name && sizes.contains(&body.len());
        if LOOKS.iter().any(known) {
            part(&mut out, &name, |out| out.put(body));
        }
    }
    Ok((Picture { codec, size, coded }, out))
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

/// Takes `count` sets of a codec's settings over, each with its length before it. Each has
/// to be what `is` says of its first byte: anything can be written here, notes too.
fn sets<'a>(
    fields: &mut Fields<'a>,
    kept: &mut Vec<u8>,
    count: u16,
    is: impl Fn(u8) -> bool,
) -> Result<Vec<&'a [u8]>, Error> {
    let mut sets = Vec::new();
    for _ in 0..count {
        let length = fields.u16()?;
        let set = fields.take(length.into())?;
        if !set.first().is_some_and(|first| is(*first)) {
            return Err(Error::Damaged);
        }
        kept.put_u16(length);
        kept.put(set);
        sets.push(set);
    }
    Ok(sets)
}

/// H.264's setup, up to the end of what it says it holds. The sets for all of the pictures
/// are handed back.
fn avc<'a>(out: &mut Vec<u8>, setup: &'a [u8]) -> Result<Vec<&'a [u8]>, Error> {
    // What a set is for: all of the pictures, single ones, or their see-through part.
    let is = |kind: u8| move |first: u8| first & 0x1F == kind;
    let mut fields = Fields::new(setup);
    let mut kept = Vec::new();
    let [version, profile, compatible, level, length, count] = fields.array()?;
    if version != 1 {
        return Err(Error::Damaged);
    }
    kept.put(&[version, profile, compatible, level, length, count]);
    let whole = sets(&mut fields, &mut kept, u16::from(count & 0x1F), is(7))?;
    let more = fields.u8()?;
    kept.put(&[more]);
    sets(&mut fields, &mut kept, more.into(), is(8))?;
    // Only the high profiles have these, and not every encoder writes them.
    if !matches!(profile, 66 | 77 | 88) && fields.rest().len() >= 4 {
        let [colours, bright, coloured, extra] = fields.array()?;
        kept.put(&[colours, bright, coloured, extra]);
        sets(&mut fields, &mut kept, extra.into(), is(13))?;
    }
    as_it_is(out, b"avcC", &kept)?;
    Ok(whole)
}

/// HEVC's setup: its numbers and the three kinds of sets a decoder needs. The others are
/// words of the encoder and the camera. Those that name the size are handed back.
fn hevc<'a>(out: &mut Vec<u8>, setup: &'a [u8]) -> Result<Vec<&'a [u8]>, Error> {
    const NEEDED: std::ops::RangeInclusive<u8> = 32..=34;
    const NAMES_THE_SIZE: u8 = 33;
    let mut fields = Fields::new(setup);
    let numbers = fields.take(22)?;
    if numbers.first() != Some(&1) {
        return Err(Error::Damaged);
    }
    let mut kinds = 0;
    let mut sized = Vec::new();
    let mut kept = Vec::new();
    for _ in 0..fields.u8()? {
        let head = fields.u8()?;
        let kind = head & 0x3F;
        let count = fields.u16()?;
        let mut these = Vec::new();
        let read = sets(&mut fields, &mut these, count, |first| {
            first >> 1 & 0x3F == kind
        })?;
        if kind == NAMES_THE_SIZE {
            sized.extend(read);
        }
        if NEEDED.contains(&kind) {
            kinds += 1;
            kept.put(&[head]);
            kept.put_u16(count);
            kept.put(&these);
        }
    }
    as_it_is(out, b"hvcC", &[numbers, &[kinds], &kept].concat())?;
    Ok(sized)
}

/// AV1's setup: four bytes, and of what follows only the head of the sequence, which is
/// handed back.
fn av1<'a>(out: &mut Vec<u8>, setup: &'a [u8]) -> Result<Vec<&'a [u8]>, Error> {
    const HEAD: u8 = 1;
    let mut fields = Fields::new(setup);
    let mut kept = fields.take(4)?.to_vec();
    if kept.first() != Some(&0x81) {
        return Err(Error::Damaged);
    }
    let mut heads = Vec::new();
    while !fields.rest().is_empty() {
        let before = fields.rest();
        let first = fields.u8()?;
        let (kind, is_longer, says_length) = (first >> 3 & 0xF, first & 4 != 0, first & 2 != 0);
        if is_longer {
            fields.u8()?;
        }
        let length = match says_length {
            true => little_length(&mut fields)?,
            false => fields.rest().len(),
        };
        let body = fields.take(length)?;
        if kind == HEAD {
            heads.push(body);
            kept.put(&before[..before.len() - fields.rest().len()]);
        }
    }
    as_it_is(out, b"av1C", &kept)?;
    Ok(heads)
}

/// A length in up to four bytes of seven bits each, the lowest first.
fn little_length(fields: &mut Fields) -> Result<usize, Error> {
    let mut length = 0;
    for n in 0..4 {
        let byte = fields.u8()?;
        length |= usize::from(byte & 0x7F) << (7 * n);
        if byte & 0x80 == 0 {
            return Ok(length);
        }
    }
    Err(Error::Damaged)
}

/// Opus's setup: eleven bytes, and for more than two channels which stream each is in.
fn opus(out: &mut Vec<u8>, setup: &[u8]) -> Result<(), Error> {
    let mut fields = Fields::new(setup);
    let head: [u8; 11] = fields.array()?;
    let [version, channels, .., family] = head;
    if version != 0 {
        return Err(Error::Damaged);
    }
    let table = match family {
        0 => &[],
        _ => fields.take(2 + usize::from(channels))?,
    };
    as_it_is(out, b"dOps", &[&head, table].concat())
}

fn as_it_is(out: &mut Vec<u8>, name: &Name, body: &[u8]) -> Result<(), Error> {
    if body.len() > MAX_SETUP {
        return Err(Error::Damaged);
    }
    part(out, name, |out| out.put(body));
    Ok(())
}

fn sound(
    codec: &Name,
    mut fields: Fields,
    stsd_version: u8,
) -> Result<(Option<Sound>, Vec<u8>), Error> {
    let mut out = Vec::new();
    let version = fields.u16()?;
    out.put_u16(version);
    // Revision, and who made the encoder.
    fields.take(6)?;
    out.put(&[0; 6]);
    // Channels, bits, two fields from MOV and the rate.
    let first = fields.take(12)?;
    out.put(first);
    // MOV has longer descriptions, and MP4 one that only says it's another version.
    let more = match (stsd_version, version) {
        (_, 0) | (1, 1) => &[],
        (0, 1) => fields.take(16)?,
        (0, 2) => fields.take(36)?,
        _ => return Err(Error::Damaged),
    };
    out.put(more);
    let rest = fields.rest();
    // MOV puts the setup one level deeper.
    let wave = find(rest, b"wave")?;
    let setup = |name| match find(rest, name)? {
        Some(found) => Ok(found),
        None => need(wave.ok_or(Error::Damaged)?, name),
    };
    let mut told = Vec::new();
    let mut plays = match codec {
        b"mp4a" => aac(&mut told, setup(b"esds")?)?,
        b"Opus" => {
            opus(&mut told, setup(b"dOps")?)?;
            None
        }
        _ => return Err(Error::OtherKind),
    }
    .filter(|sound| agrees(*sound, first, more));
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
        plays = plays.filter(|sound| speakers_of(head) == Some(sound.channels));
        if count as usize <= speakers.min(64) {
            part(&mut out, b"chan", |out| {
                out.put(&layout[..16 + count as usize * 20]);
            });
        }
    }
    Ok((plays, out))
}

/// Whether the numbers beside a codec's setup are of `sound` as well: `first` those that
/// all have, and `more` those only MOV has.
fn agrees(sound: Sound, first: &[u8], more: &[u8]) -> bool {
    /// Samples encoded together: 1024, or twice as many of the higher rate.
    const MOST_TOGETHER: u32 = 2048;
    let number = |bytes: &[u8], at: usize| {
        let four = bytes.get(at..).and_then(|b| b.first_chunk());
        four.map(|four| u32::from_be_bytes(*four))
    };
    let channels = |n: u32| (1..=MOST_CHANNELS).contains(&n);
    let old = || {
        // HE-AAC may name either of its rates, and 16 bits hold neither 88.2 nor 96 kHz.
        let rate = number(first, 8).map(|rate| rate >> 16);
        channels(number(first, 0).unwrap_or(0) >> 16)
            && rate.is_some_and(|rate| rate == 0 || RATES.contains(&rate))
    };
    match more.len() {
        0 => old(),
        16 => old() && number(more, 0).is_some_and(|n| n <= MOST_TOGETHER),
        // Its rate is a float, and there's a place for one stream of samples only.
        _ => {
            let rate = more[4..].first_chunk().map(|b| f64::from_be_bytes(*b));
            rate.is_some_and(|rate| rate.fract() == 0.0 && RATES.contains(&(rate as u32)))
                && number(more, 12) == Some(sound.channels)
                && number(more, 32).is_some_and(|n| n <= MOST_TOGETHER)
        }
    }
}

/// How many channels the head of a `chan` names, if it says that in one way only: by a
/// number that ends in it, by a bit for each, or by describing each.
fn speakers_of(head: &[u8]) -> Option<u32> {
    const DESCRIBED: u32 = 0;
    const AS_BITS: u32 = 1 << 16;
    let mut fields = Fields::new(head.get(4..)?);
    let (kind, bits, described) = (fields.u32().ok()?, fields.u32().ok()?, fields.u32().ok()?);
    let undescribed = |count: u32| (described == 0).then_some(count);
    match kind {
        DESCRIBED => Some(described),
        AS_BITS => undescribed(bits.count_ones()),
        _ => undescribed(kind & 0xFFFF),
    }
}

/// What plays in a message, as many cameras, phones and screen recorders make it.
const MOST_CHANNELS: u32 = 8;
const RATES: std::ops::RangeInclusive<u32> = 8_000..=96_000;

/// What AAC's own setup says, if it's AAC-LC or HE-AAC, in a way that says all of it.
fn plain_aac(setup: &[u8]) -> Option<Sound> {
    const LOW_COMPLEXITY: u32 = 2;
    const HIGH_EFFICIENCY: u32 = 5;
    /// What's in use is 2 to 5 bytes; what follows the first few is up to its decoder.
    const LONGEST: usize = 8;
    if setup.len() > LONGEST {
        return None;
    }
    let bits = setup
        .iter()
        .fold(0, |bits, byte| bits << 8 | u64::from(*byte));
    let mut left = setup.len() as u32 * 8;
    let mut next = |count: u32| {
        left = left.checked_sub(count)?;
        Some((bits >> left) as u32 & ((1 << count) - 1))
    };
    // The kinds and rates that are written out don't occur, so they aren't read.
    let rate = |index: u32| {
        const RATES: [u32; 12] = [
            96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
            8_000,
        ];
        RATES.get(index as usize).copied()
    };
    let kind = next(5)?;
    let mut said = rate(next(4)?)?;
    let channels = match next(4)? {
        n @ 1..=6 => n,
        7 => 8,
        // Its first samples say it.
        _ => return None,
    };
    let inner = match kind {
        HIGH_EFFICIENCY => {
            said = rate(next(4)?)?;
            next(5)?
        }
        _ => kind,
    };
    // 1024 samples together, needing no other stream, and nothing more to say.
    (inner == LOW_COMPLEXITY && next(3)? == 0).then_some(Sound {
        channels,
        rate: said,
    })
}

/// The kinds of descriptor in an `esds`.
const STREAM: u8 = 3;
const DECODER: u8 = 4;
const SETUP: u8 = 5;

/// AAC's setup: which kind of sound it is, its rates, and the few bytes its decoder needs.
/// What it is, if it's a kind that plays in a message.
fn aac(out: &mut Vec<u8>, esds: &[u8]) -> Result<Option<Sound>, Error> {
    const AAC: u8 = 0x40;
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
    let is_aac = rates.first() == Some(&AAC);
    Ok(setup.filter(|_| is_aac).and_then(plain_aac))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// What `write` makes of `setup`, without the part around it.
    fn kept<'a, T>(
        write: impl Fn(&mut Vec<u8>, &'a [u8]) -> Result<T, Error>,
        setup: &'a [u8],
    ) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        write(&mut out, setup)?;
        Ok(out.split_off(8))
    }

    /// Nothing is put after a codec's setup, or in it, that its decoder doesn't need.
    #[test]
    fn a_setup_ends_where_it_should() {
        let two = b"\0\x02\x01\x38\0\0\xBB\x80\0\0\0";
        assert_eq!(
            kept(opus, &[two, &b"a place"[..]].concat()),
            Ok(two.to_vec())
        );
        let six = b"\0\x06\x01\x38\0\0\xBB\x80\0\0\x01\x04\x02\0\x04\x01\x02\x03\x05";
        assert_eq!(
            kept(opus, &[six, &b"a place"[..]].concat()),
            Ok(six.to_vec())
        );
        assert_eq!(kept(opus, &six[..15]), Err(Error::Damaged));

        let head = b"\x81\x05\x0C\0\x0A\x02SH";
        let noted = [head, &b"\x2A\x07a place"[..]].concat();
        assert_eq!(kept(av1, &noted), Ok(head.to_vec()));
        // The last may leave its length out.
        assert_eq!(
            kept(av1, b"\x81\x05\x0C\0\x28a place"),
            Ok(head[..4].to_vec())
        );
        assert_eq!(kept(av1, &noted[..12]), Err(Error::Damaged));

        let high = b"\x01\x64\0\x28\xFF\xE1\0\x02\x67P\x01\0\x02\x68P\xFD\xF8\xF8\0";
        assert_eq!(
            kept(avc, &[high, &b"a place"[..]].concat()),
            Ok(high.to_vec())
        );
        // 4:4:4 has them too.
        let full = [&high[..1], b"\xF4", &high[2..]].concat();
        assert_eq!(kept(avc, &[&full, &b"a place"[..]].concat()), Ok(full));
        let note = b"\x01\x64\0\x28\xFF\xE1\0\x02\x06P\0";
        assert_eq!(
            kept(avc, note),
            Err(Error::Damaged),
            "a note among the sets"
        );
    }

    /// A set is of the kind its list says, or a note could go as one.
    #[test]
    fn a_list_of_sets_holds_only_its_kind() {
        let numbers = [&[1][..], &[0; 21]].concat();
        let list = |set: &[u8]| [&numbers, &b"\x01\xA0\0\x01\0\x04"[..], set].concat();
        let needed = list(b"\x40\x01VP");
        assert_eq!(kept(hevc, &needed), Ok(needed));
        assert_eq!(kept(hevc, &list(b"\x4E\x01VP")), Err(Error::Damaged));
    }

    #[test]
    fn only_the_usual_aac_is_known() {
        let is = |channels, rate| Some(Sound { channels, rate });
        for (setup, sound) in [
            (&b"\x12\x10"[..], is(2, 44_100)),
            (b"\x11\x88", is(1, 48_000)),
            (b"\x11\xB8", is(8, 48_000)),
            // With a note that it isn't HE-AAC, as ffmpeg writes it.
            (b"\x12\x10\x56\xE5\0", is(2, 44_100)),
            // HE-AAC at 24 kHz, played at 48.
            (b"\x2B\x11\x88\0", is(2, 48_000)),
            // Main, Scalable, its first samples say the channels, a rate written out, 960
            // samples together, another stream needed.
            (b"\x0A\x10", None),
            (b"\x32\x10", None),
            (b"\x12\x00", None),
            (b"\x17\x80\x56\x22\x10", None),
            (b"\x12\x14", None),
            (b"\x12\x12", None),
            (b"\x12", None),
            (b"", None),
            (b"\x12\x10\0\0\0\0\0\0\0", None),
        ] {
            assert_eq!(plain_aac(setup), sound, "{setup:x?}");
        }
    }

    /// Whatever is said twice is said the same, or what decodes it could take either.
    #[test]
    fn a_sound_says_the_same_everywhere() {
        let two = Sound {
            channels: 2,
            rate: 48_000,
        };
        let first = b"\0\x02\0\x10\0\0\0\0\xBB\x80\0\0";
        assert!(agrees(two, first, &[]));
        assert!(agrees(two, first, &[0; 16]));
        assert!(!agrees(two, b"\0\x09\0\x10\0\0\0\0\xBB\x80\0\0", &[]));
        assert!(!agrees(two, b"\0\x02\0\x10\0\0\0\0\0\x01\0\0", &[]));
        assert!(!agrees(two, first, &[0xFF; 16]));
        let long = |rate: f64, channels: u32, together: u32| {
            let mut more = b"\0\0\0\x48".to_vec();
            more.extend(rate.to_be_bytes());
            more.extend(channels.to_be_bytes());
            more.extend([0; 16]);
            more.extend(together.to_be_bytes());
            agrees(two, first, &more)
        };
        assert!(long(48_000.0, 2, 1024));
        for (rate, channels, together) in [
            (48_000.0, 6, 1024),
            (f64::NAN, 2, 1024),
            (1e300, 2, 1024),
            (48_000.0, 2, u32::MAX),
        ] {
            assert!(
                !long(rate, channels, together),
                "{rate} {channels} {together}"
            );
        }

        let chan = |kind: u32, bits: u32, described: u32| {
            let numbers = [0, kind, bits, described].map(u32::to_be_bytes);
            speakers_of(numbers.as_flattened())
        };
        assert_eq!(chan(101 << 16 | 2, 0, 0), Some(2));
        assert_eq!(chan(0, 0, 2), Some(2));
        assert_eq!(chan(1 << 16, 3, 0), Some(2));
        assert_eq!(chan(101 << 16 | 2, 0, 9), None);
    }

    /// What a decoder goes by has to be what the file says, but for a cropped edge.
    #[test]
    fn a_size_counts_only_if_all_agree() {
        let sets: Vec<_> = [(1920, 1088), (1984, 1088), (1904, 1088), (16_384, 16_384)]
            .map(|(width, height)| crate::samples::h264_set(width, height))
            .into();
        let sets: Vec<&[u8]> = sets.iter().map(Vec::as_slice).collect();
        let read = |sets: &[&[u8]]| coded_as(sets, coded::h264, (1920, 1080));
        assert_eq!(read(&sets[..1]), Some((1920, 1088)));
        for other in &sets[1..] {
            assert_eq!(read(&[sets[0], other]), None);
        }
        assert_eq!(read(&[]), None, "it isn't said");
        let one = Picture {
            codec: Codec::H264,
            size: (1920, 1080),
            coded: Some((1920, 1088)),
        };
        let taller = Picture {
            coded: Some((1920, 1104)),
            ..one
        };
        assert_eq!(one.and(taller).coded, Some((1920, 1104)));
        let huge = Picture {
            size: (16_384, 16_384),
            coded: Some((16_384, 16_384)),
            ..one
        };
        assert_eq!(one.and(huge).coded, None, "a second description");
    }
}
