//! The whole file: finding its index, choosing its tracks, and writing the new one.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;

use crate::Error;
use crate::about::About;
use crate::parts::{Fields, Name, Put, find, is_long, need, part, parts};
use crate::tables::Places;
use crate::track::{Role, Seen, Track};

/// The longest index that's read, in bytes: more than an hour of video needs. All that's
/// held in memory is this and a few times as much again, since a track's chunks are counted
/// too (`tables::MAX_CHUNKS`).
pub const MAX_INDEX: u64 = 8 << 20;
/// The most parts looked through for the index, and the most tracks. A few are usual.
const MAX_PARTS: usize = 4096;
const MAX_TRACKS: usize = 64;

/// A video that can be written again without its notes.
#[derive(Debug)]
pub struct Video {
    /// The new file up to its pictures and sound.
    head: Vec<u8>,
    /// What follows from the old file, in this order.
    samples: Vec<Range<u64>>,
    length: u64,
    about: About,
    mov: bool,
}

impl Video {
    /// Looks through `file`, whose pictures and sound stay where they are. It stays the same
    /// until [`Self::write`] is done.
    pub fn read(file: &mut (impl Read + Seek)) -> Result<Video, Error> {
        let end = file.seek(SeekFrom::End(0))?;
        let outside = Outside::read(file, end)?;
        let movie = Movie::read(&outside.index).map_err(|e| match e {
            Error::NotAVideo if outside.notes => Error::OtherKind,
            e => e,
        })?;
        movie.arrange(&outside.data, outside.mov)
    }

    /// What a name of the new file ends in, with its dot.
    pub fn ending(&self) -> &'static str {
        match self.mov {
            true => ".mov",
            false => ".mp4",
        }
    }

    pub fn about(&self) -> About {
        self.about
    }

    /// How long the new file is, in bytes.
    pub fn length(&self) -> u64 {
        self.length
    }

    /// Writes the new file to `out`, from the same `file` that was read.
    pub fn write(&self, file: &mut (impl Read + Seek), out: &mut impl Write) -> Result<(), Error> {
        out.write_all(&self.head)?;
        for range in &self.samples {
            file.seek(SeekFrom::Start(range.start))?;
            let long = range.end - range.start;
            if io::copy(&mut file.by_ref().take(long), out)? != long {
                return Err(Error::Damaged);
            }
        }
        Ok(())
    }
}

/// The parts the file itself is made of.
struct Outside {
    /// The body of its `moov`.
    index: Vec<u8>,
    /// The bodies of its `mdat`s, where the pictures and the sound are, in their order.
    data: Vec<Range<u64>>,
    /// Whether it's a MOV rather than an MP4.
    mov: bool,
    /// Whether there's something else that can be a note.
    notes: bool,
}

impl Outside {
    fn read(file: &mut (impl Read + Seek), end: u64) -> Result<Outside, Error> {
        let mut at = 0;
        let mut found = None;
        let mut data = Vec::new();
        // One from before there were kinds of file is a MOV.
        let mut mov = true;
        let mut notes = false;
        for _ in 0..MAX_PARTS {
            if end - at < 8 {
                break;
            }
            let (name, body) = match part_at(file, at, end) {
                Ok(part) => part,
                // Some phones write notes of their own after the last part. They stay behind.
                Err(Error::Damaged) if found.is_some() => {
                    notes = true;
                    break;
                }
                Err(e) => return Err(e),
            };
            match &name {
                b"ftyp" => {
                    let mut brand = [0; 4];
                    file.seek(SeekFrom::Start(body.start))?;
                    file.read_exact(&mut brand)?;
                    mov = brand == *b"qt  ";
                }
                // It goes on in parts like this one, each with an index of its own.
                b"moof" => return Err(Error::OtherKind),
                b"moov" => {
                    let long = body.end - body.start;
                    if found.is_some() || long > MAX_INDEX {
                        return Err(Error::Damaged);
                    }
                    let mut index = vec![0; long as usize];
                    file.seek(SeekFrom::Start(body.start))?;
                    file.read_exact(&mut index)?;
                    found = Some(index);
                }
                b"mdat" => data.push(body.clone()),
                b"free" | b"skip" | b"wide" => {}
                _ => notes = true,
            }
            at = body.end;
        }
        Ok(Outside {
            index: found.ok_or(Error::Damaged)?,
            data,
            mov,
            notes,
        })
    }
}

/// The name of the part beginning at `at`, and where its body is.
fn part_at(file: &mut (impl Read + Seek), at: u64, end: u64) -> Result<(Name, Range<u64>), Error> {
    let mut head = [0; 16];
    let there = (end - at).min(16) as usize;
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(&mut head[..there])?;
    let mut fields = Fields::new(&head[..there]);
    let (short, name) = (fields.u32()?, fields.array()?);
    let (length, body) = match short {
        0 => (end - at, 8),
        1 => (fields.u64()?, 16),
        n => (n.into(), 8),
    };
    let next = at.checked_add(length).filter(|next| *next <= end);
    match next {
        Some(next) if length >= body => Ok((name, at + body..next)),
        _ => Err(Error::Damaged),
    }
}

/// The matrix that leaves everything as it is.
const UPRIGHT: [u8; 36] =
    *b"\0\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x40\0\0\0";

/// What's kept of the index.
struct Movie<'a> {
    timescale: u32,
    /// Speed and volume, and the matrix that turns all of it.
    playing: [u8; 6],
    matrix: [u8; 36],
    /// The picture, then the sound if there is one.
    tracks: Vec<Track<'a>>,
    about: About,
}

impl<'a> Movie<'a> {
    fn read(moov: &'a [u8]) -> Result<Self, Error> {
        // In pieces, or an index that's packed.
        if find(moov, b"mvex")?.is_some() || find(moov, b"cmov")?.is_some() {
            return Err(Error::OtherKind);
        }
        let mut head = Fields::new(need(moov, b"mvhd")?);
        let (long, _) = head.long()?;
        head.time(long)?;
        head.time(long)?;
        let timescale = head.u32()?;
        if timescale == 0 {
            return Err(Error::Damaged);
        }
        head.time(long)?;
        let playing = head.array()?;
        head.take(10)?;
        let matrix = head.array()?;

        let mut seen = Vec::new();
        for part in parts(moov) {
            let (name, body) = part?;
            if name == *b"trak" {
                if seen.len() == MAX_TRACKS {
                    return Err(Error::Damaged);
                }
                seen.push(Seen::of(body)?);
            }
        }
        let Some(picture) = choose(&seen, Role::Picture)? else {
            return Err(without_pictures(moov, &seen));
        };
        let sound = choose(&seen, Role::Sound)?;
        let (pictures, (width, height)) = picture.picture().ok_or(Error::NotAVideo)?;
        let upright = matrix == UPRIGHT;
        let lengths = [Some(&picture), sound.as_ref()].into_iter().flatten();
        let about = About {
            length: (lengths.map(|t| t.plays_for(timescale)).max()).unwrap_or_default(),
            width,
            height,
            // Nobody turns the whole film as well.
            coded: pictures.coded.filter(|_| upright),
            codec: pictures.codec,
            pictures: picture.samples(),
            sound: sound.is_some(),
        };
        Ok(Movie {
            about,
            timescale,
            playing,
            matrix,
            tracks: [Some(picture), sound].into_iter().flatten().collect(),
        })
    }

    /// The new file, from an old one whose pictures and sound are in `data`.
    fn arrange(&self, data: &[Range<u64>], mov: bool) -> Result<Video, Error> {
        // In the order they had, so playing goes through the file from front to back.
        let mut chunks = Vec::new();
        for (track, kept) in self.tracks.iter().enumerate() {
            let places = kept.tables.places.iter().enumerate();
            chunks.extend(places.map(|(n, place)| (place.clone(), track, n)));
        }
        chunks.sort_unstable_by_key(|(place, ..)| (place.start, place.end));

        let mut begins: Vec<Vec<u64>> = (self.tracks.iter())
            .map(|t| vec![0; t.tables.places.len()])
            .collect();
        let mut samples: Vec<Range<u64>> = Vec::new();
        let mut long = 0;
        let mut last = 0;
        let mut data = data.iter().peekable();
        for (place, track, n) in chunks {
            // Bytes used twice would let a small file make a huge one.
            if place.start < last {
                return Err(Error::Damaged);
            }
            // Anywhere else are notes, or the index with all of them.
            while data.next_if(|data| data.end < place.end).is_some() {}
            if !data.peek().is_some_and(|data| data.start <= place.start) {
                return Err(Error::Damaged);
            }
            last = place.end;
            begins[track][n] = long;
            long += place.end - place.start;
            if place.is_empty() {
                continue;
            }
            match samples.last_mut() {
                Some(before) if before.end == place.start => before.end = place.end,
                _ => samples.push(place),
            }
        }

        let mut places: Vec<Places> = (begins.into_iter())
            .map(|begins| Places {
                begins,
                long: false,
            })
            .collect();
        // How long the head is depends on whether its places are, and they on it.
        let mut head = self.head(&places, long, mov);
        if head.len() as u64 + long > u32::MAX.into() {
            places.iter_mut().for_each(|p| p.long = true);
            head = self.head(&places, long, mov);
        }
        let from = head.len() as u64;
        for begin in places.iter_mut().flat_map(|p| &mut p.begins) {
            *begin += from;
        }
        Ok(Video {
            head: self.head(&places, long, mov),
            samples,
            length: from + long,
            about: self.about,
            mov,
        })
    }

    /// The new file up to its samples, of which there are `long` bytes.
    fn head(&self, places: &[Places], long: u64, mov: bool) -> Vec<u8> {
        let mut out = Vec::new();
        part(&mut out, b"ftyp", |out| match mov {
            true => out.put(b"qt  \0\0\0\0qt  "),
            false => out.put(b"isom\0\0\x02\0isomiso2mp41"),
        });
        part(&mut out, b"moov", |out| {
            self.write_head(out);
            for ((track, places), id) in self.tracks.iter().zip(places).zip(1..) {
                track.write(out, id, places, mov);
            }
        });
        match u32::try_from(long + 8) {
            Ok(short) => {
                out.put_u32(short);
                out.put(b"mdat");
            }
            Err(_) => {
                out.put_u32(1);
                out.put(b"mdat");
                out.put_u64(long + 16);
            }
        }
        out
    }

    fn write_head(&self, out: &mut Vec<u8>) {
        // As long as the longest of what's left.
        let length = self.tracks.iter().map(|t| t.length).max().unwrap_or(0);
        let long = is_long(&[length]);
        part(out, b"mvhd", |out| {
            out.put_long(long, 0);
            // Made and changed: never said.
            out.put_time(long, 0);
            out.put_time(long, 0);
            out.put_u32(self.timescale);
            out.put_time(long, length);
            out.put(&self.playing);
            out.put(&[0; 10]);
            out.put(&self.matrix);
            out.put(&[0; 24]);
            out.put_u32(self.tracks.len() as u32 + 1);
        });
    }
}

/// The track that plays by itself. One that's off is neither seen nor heard, so whoever
/// sends the video doesn't know of it: it stays behind. Of several that are on, all play,
/// unless they stand in for each other: then the first does.
fn choose<'a>(seen: &[Seen<'a>], role: Role) -> Result<Option<Track<'a>>, Error> {
    let mut chosen: Option<Track> = None;
    for track in seen.iter().filter(|t| t.enabled && t.role == Some(role)) {
        let Some(track) = track.read(role)? else {
            continue;
        };
        match &chosen {
            None => chosen = Some(track),
            Some(first) if first.group != 0 && first.group == track.group => {}
            Some(_) => return Err(Error::OtherKind),
        }
    }
    Ok(chosen)
}

/// Whether a part called `name` may be somewhere in `bytes`, however deep: its letters, after
/// a length that fits. Letters alone would find "loci" in a song about velocity.
fn may_hold(bytes: &[u8], name: &Name) -> bool {
    bytes.windows(8).enumerate().any(|(at, head)| {
        let (length, letters) = head.split_at(4);
        let length = length.iter().fold(0, |sum, b| sum << 8 | usize::from(*b));
        // 0 is up to the end, and 1 has its length after the letters.
        letters == name && (length < 2 || (8..=bytes.len() - at).contains(&length))
    })
}

/// What a file is that shows no pictures: no video if it's sound alone, whose title and
/// cover are meant to be seen, and otherwise one that can't be cleaned.
fn without_pictures(moov: &[u8], seen: &[Seen]) -> Error {
    /// The parts that hold a place in a MOV and in an MP4.
    const PARTS: [&Name; 2] = [b"\xA9xyz", b"loci"];
    /// How Apple calls it in a list of notes, and how a picture does.
    const WORDS: [&[u8]; 2] = [b"com.apple.quicktime.location", b"GPSLatitude"];
    let names_a_place = PARTS.iter().any(|name| may_hold(moov, name))
        || WORDS
            .iter()
            .any(|word| moov.windows(word.len()).any(|w| w == *word));
    match seen {
        [] => Error::Damaged,
        _ if names_a_place || seen.iter().any(|t| t.role != Some(Role::Sound)) => Error::OtherKind,
        _ => Error::NotAVideo,
    }
}
