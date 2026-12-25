//! What YAPP and its decoder say to each other over the decoder's two pipes: an [`Ask`], and
//! an answer to it, in turn. Numbers are little-endian.
//!
//! Neither trusts the other. The decoder may have been taken over by what it decodes, and
//! then answers what it likes. So each side knows beforehand how much an answer or a question
//! can hold, and makes room for no more, whatever it's told.

use std::io::{self, Read, Write};
use std::sync::Arc;
use std::time::Duration;

use yapp_client_core::call::{Picture, ShareFrame};
use yapp_protocol::videos::MAX_BYTES;
use yapp_video_file::{Cut, Cuts, LONG_SIDE, LONGEST, MAX_INDEX, Turn};

use super::shape::PIXEL;
use crate::videos::{Frame, Refused, Sound, Wanted};

/// First in what the decoder says: that it is one. Then of which version of YAPP.
const HELLO: [u8; 7] = *b"YAPPvid";

/// The largest file it takes: one that plays, whose copy of ours has an index of its own.
const LARGEST_FILE: u64 = MAX_BYTES + MAX_INDEX;
/// The highest rate speakers have.
const HIGHEST_RATE: u32 = 384_000;
/// Samples of one stretch of sound at `rate`: a second of both channels.
fn most_samples(rate: u32) -> u32 {
    rate.saturating_mul(2)
}

/// The bytes of a reason.
const LONGEST_REASON: usize = 200;
/// How long after the end of the longest video its last picture may be due.
const LATE: Duration = Duration::from_secs(10);

const FILE: u8 = b'V';
const OPEN: u8 = b'O';
const FRAME: u8 = b'F';
const SOUND: u8 = b'S';
const OPENED: u8 = b'o';
const A_FRAME: u8 = b'f';
const A_SOUND: u8 = b's';
const NO_MORE: u8 = b'-';
const DAMAGED: u8 = b'd';
const NOT_HERE: u8 = b'h';

/// What the file no longer says of how it's to be shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Changes {
    pub(crate) turn: Turn,
    pub(crate) cuts: Cuts,
}

/// What YAPP asks for.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Ask {
    /// From now on it's about this video. The only one without an answer.
    File(Vec<u8>),
    /// The size is the one it's shown in, once turned, and the time the one it's then, once cut.
    Open(Wanted, Changes),
    Frame,
    Sound,
}

fn wrong(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn number<const N: usize>(from: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    from.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn byte(from: &mut impl Read) -> io::Result<u8> {
    number::<1>(from).map(|[byte]| byte)
}

fn time(from: &mut impl Read) -> io::Result<Duration> {
    let time = Duration::from_micros(u64::from_le_bytes(number(from)?));
    match time <= LONGEST + LATE {
        true => Ok(time),
        false => Err(wrong("nothing is due that late")),
    }
}

fn micros(time: Duration) -> [u8; 8] {
    u64::try_from(time.as_micros())
        .unwrap_or(u64::MAX)
        .to_le_bytes()
}

/// Passes on the video itself, `length` bytes of `file`.
pub(super) fn put_file(to: &mut impl Write, file: impl Read, length: u64) -> io::Result<()> {
    to.write_all(&[FILE])?;
    to.write_all(&length.to_le_bytes())?;
    if io::copy(&mut file.take(length), to)? != length {
        return Err(wrong("the file got shorter"));
    }
    to.flush()
}

/// In nanoseconds. Longer than any there is, it's as long as can be said.
fn put_time(to: &mut impl Write, time: Duration) -> io::Result<()> {
    let nanos = u64::try_from(time.as_nanos()).unwrap_or(u64::MAX);
    to.write_all(&nanos.to_le_bytes())
}

fn put_cut(to: &mut impl Write, cut: Cut) -> io::Result<()> {
    put_time(to, cut.begins)?;
    put_time(to, cut.after)?;
    // As long as can be said is to its end.
    put_time(to, cut.length.unwrap_or(Duration::MAX))
}

fn cut(from: &mut impl Read) -> io::Result<Cut> {
    let mut next = || Ok::<_, io::Error>(u64::from_le_bytes(number(from)?));
    let (begins, after, length) = (next()?, next()?, next()?);
    Ok(Cut {
        begins: Duration::from_nanos(begins),
        after: Duration::from_nanos(after),
        length: (length < u64::MAX).then(|| Duration::from_nanos(length)),
    })
}

pub(super) fn put_open(to: &mut impl Write, wanted: Wanted, changes: Changes) -> io::Result<()> {
    let Changes { turn, cuts } = changes;
    to.write_all(&[OPEN])?;
    to.write_all(&micros(wanted.from))?;
    for n in [wanted.width, wanted.height, wanted.rate.unwrap_or(0)] {
        to.write_all(&n.to_le_bytes())?;
    }
    to.write_all(&[turn.on_its_side, turn.right_to_left, turn.upside_down].map(u8::from))?;
    put_cut(to, cuts.pictures)?;
    put_cut(to, cuts.sound)?;
    to.flush()
}

pub(super) fn ask_frame(to: &mut impl Write) -> io::Result<()> {
    to.write_all(&[FRAME])?;
    to.flush()
}

pub(super) fn ask_sound(to: &mut impl Write) -> io::Result<()> {
    to.write_all(&[SOUND])?;
    to.flush()
}

/// The next thing asked for; `None` once YAPP is gone, or done with it.
pub(super) fn asked(from: &mut impl Read) -> io::Result<Option<Ask>> {
    let what = match byte(from) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        what => what?,
    };
    Ok(Some(match what {
        FILE => {
            let length = u64::from_le_bytes(number(from)?);
            if length > LARGEST_FILE {
                return Err(wrong("too large a file"));
            }
            let mut file = Vec::with_capacity(length as usize);
            if from.take(length).read_to_end(&mut file)? as u64 != length {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            Ask::File(file)
        }
        OPEN => {
            let from_there = time(from)?;
            let mut next = || Ok::<_, io::Error>(u32::from_le_bytes(number(from)?));
            let (width, height, rate) = (next()?, next()?, next()?);
            let fits = |side: u32| (2..=LONG_SIDE).contains(&side) && side.is_multiple_of(2);
            if !fits(width) || !fits(height) || rate > HIGHEST_RATE {
                return Err(wrong("nothing is shown or heard like that"));
            }
            let [on_its_side, right_to_left, upside_down] = number(from)?.map(|turn| turn != 0);
            let wanted = Wanted {
                from: from_there,
                width,
                height,
                rate: (rate > 0).then_some(rate),
            };
            let turn = Turn {
                on_its_side,
                right_to_left,
                upside_down,
            };
            let cuts = Cuts {
                pictures: cut(from)?,
                sound: cut(from)?,
            };
            Ask::Open(wanted, Changes { turn, cuts })
        }
        FRAME => Ask::Frame,
        SOUND => Ask::Sound,
        _ => return Err(wrong("nothing one can ask for")),
    }))
}

/// Says why not, cut short if it's long.
pub(super) fn put_refused(to: &mut impl Write, refused: &Refused) -> io::Result<()> {
    let (tag, why) = match refused {
        Refused::Damaged(why) => (DAMAGED, why.as_str()),
        Refused::Here(why) => (NOT_HERE, why.as_str()),
        Refused::Failed(why) => (NOT_HERE, *why),
    };
    let why = &why[..why.floor_char_boundary(LONGEST_REASON)];
    // Fits: it's shorter than 256.
    to.write_all(&[tag, why.len() as u8])?;
    to.write_all(why.as_bytes())?;
    to.flush()
}

pub(super) fn put_opened(to: &mut impl Write) -> io::Result<()> {
    to.write_all(&[OPENED])?;
    to.flush()
}

fn put_no_more(to: &mut impl Write) -> io::Result<()> {
    to.write_all(&[NO_MORE])?;
    to.flush()
}

/// A picture due `at`, in the size `wanted`: there's no way to say another.
pub(super) fn put_frame(
    to: &mut impl Write,
    frame: Option<(Duration, Vec<u8>)>,
    wanted: Wanted,
) -> io::Result<()> {
    let Some((at, pixels)) = frame else {
        return put_no_more(to);
    };
    if pixels.len() != picture_bytes(wanted) {
        return Err(wrong("a picture of another size"));
    }
    to.write_all(&[A_FRAME])?;
    to.write_all(&micros(at))?;
    to.write_all(&pixels)?;
    to.flush()
}

/// `sound` at `rate`.
pub(super) fn put_sound(to: &mut impl Write, sound: Option<&Sound>, rate: u32) -> io::Result<()> {
    let Some(sound) = sound else {
        return put_no_more(to);
    };
    let count = u32::try_from(sound.samples.len()).ok();
    let Some(count) = count.filter(|n| *n <= most_samples(rate)) else {
        return Err(wrong("too much sound at once"));
    };
    let mut bytes = Vec::with_capacity(sound.samples.len() * 4);
    bytes.extend(sound.samples.iter().flat_map(|s| s.to_le_bytes()));
    to.write_all(&[A_SOUND])?;
    to.write_all(&micros(sound.at))?;
    to.write_all(&count.to_le_bytes())?;
    to.write_all(&bytes)?;
    to.flush()
}

fn picture_bytes(wanted: Wanted) -> usize {
    wanted.width as usize * wanted.height as usize * PIXEL
}

/// What an answer may be, before what comes with it is read.
enum Answer {
    Expected,
    NoMore,
    Refused(Refused),
}

fn answer(from: &mut impl Read, expected: u8) -> io::Result<Answer> {
    Ok(match byte(from)? {
        tag if tag == expected => Answer::Expected,
        NO_MORE => Answer::NoMore,
        tag @ (DAMAGED | NOT_HERE) => {
            let length = byte(from)?;
            let mut why = vec![0; usize::from(length)];
            from.read_exact(&mut why)?;
            // It's written to a log.
            let why: String = (String::from_utf8_lossy(&why).chars())
                .filter(|c| !c.is_control())
                .collect();
            Answer::Refused(match tag {
                DAMAGED => Refused::Damaged(why),
                _ => Refused::Here(why),
            })
        }
        _ => return Err(wrong("nothing one can answer")),
    })
}

/// What was asked for, or that there's no more of it, or why it doesn't play.
pub(super) type Got<T> = Result<Option<T>, Refused>;

pub(super) fn put_hello(to: &mut impl Write, version: &str) -> io::Result<()> {
    let length = u8::try_from(version.len()).map_err(|_| wrong("too long a version"))?;
    to.write_all(&HELLO)?;
    to.write_all(&[length])?;
    to.write_all(version.as_bytes())?;
    to.flush()
}

/// Whether it's one of ours, of this `version`.
pub(super) fn hello(from: &mut impl Read, version: &str) -> io::Result<bool> {
    if number(from)? != HELLO {
        return Ok(false);
    }
    let mut its = vec![0; usize::from(byte(from)?)];
    from.read_exact(&mut its)?;
    Ok(its == version.as_bytes())
}

pub(super) fn opened(from: &mut impl Read) -> io::Result<Got<()>> {
    Ok(match answer(from, OPENED)? {
        Answer::Expected => Ok(Some(())),
        Answer::NoMore => return Err(wrong("nothing one can answer")),
        Answer::Refused(why) => Err(why),
    })
}

/// A picture, in the size that was `wanted`: as many bytes as that makes are read, and it
/// can't say otherwise.
pub(super) fn frame(from: &mut impl Read, wanted: Wanted) -> io::Result<Got<Frame>> {
    match answer(from, A_FRAME)? {
        Answer::Expected => {}
        Answer::NoMore => return Ok(Ok(None)),
        Answer::Refused(why) => return Ok(Err(why)),
    }
    let at = time(from)?;
    let mut pixels = vec![0; picture_bytes(wanted)];
    from.read_exact(&mut pixels)?;
    // All of it is seen: the byte beside the colours says nothing, and is often 0.
    for pixel in pixels.as_chunks_mut::<PIXEL>().0 {
        pixel[3] = u8::MAX;
    }
    let picture = ShareFrame {
        width: wanted.width,
        height: wanted.height,
        picture: Picture::Bgra(Arc::new(pixels)),
    };
    Ok(Ok(Some(Frame { at, picture })))
}

/// Sound at the `rate` that was wanted, a second of it at most.
pub(super) fn sound(from: &mut impl Read, rate: u32) -> io::Result<Got<Sound>> {
    match answer(from, A_SOUND)? {
        Answer::Expected => {}
        Answer::NoMore => return Ok(Ok(None)),
        Answer::Refused(why) => return Ok(Err(why)),
    }
    let at = time(from)?;
    let count = u32::from_le_bytes(number(from)?);
    if count > most_samples(rate) || !count.is_multiple_of(2) {
        return Err(wrong("no such stretch of sound"));
    }
    let mut bytes = vec![0; count as usize * 4];
    from.read_exact(&mut bytes)?;
    let (samples, _) = bytes.as_chunks::<4>();
    let samples = samples.iter().map(|bytes| {
        let sample = f32::from_le_bytes(*bytes);
        // Neither louder than the speakers go, nor something that isn't a number.
        match sample.is_finite() {
            true => sample.clamp(-1.0, 1.0),
            false => 0.0,
        }
    });
    Ok(Ok(Some(Sound {
        at,
        samples: samples.collect(),
    })))
}
