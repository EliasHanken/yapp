//! The whole file: finding its index, choosing its tracks, and writing the new one.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;

use crate::Error;
use crate::about::{About, Cut, Cuts, Sound, Turn};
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
        Video::read_as(file, |_| ())
    }

    /// As [`Self::read`], but the new file has its pictures as they're encoded, and doesn't
    /// say how they're to be turned: that's handed back. Some players turn them and others
    /// don't.
    pub fn read_unturned(file: &mut (impl Read + Seek)) -> Result<(Video, Turn), Error> {
        let mut turn = Turn::default();
        let video = Video::read_as(file, |movie| turn = movie.unturn())?;
        Ok((video, turn))
    }

    /// As [`Self::read_unturned`], and the new file plays all of its pictures and sound from
    /// where they begin: what's to be left out is handed back too. Some players go by what a
    /// file says of that and others don't. `None` if it's put together from several stretches.
    pub fn read_plain(file: &mut (impl Read + Seek)) -> Result<(Video, Turn, Option<Cuts>), Error> {
        let mut plain = (Turn::default(), None);
        let video = Video::read_as(file, |movie| plain = (movie.unturn(), movie.uncut()))?;
        Ok((video, plain.0, plain.1))
    }

    fn read_as(
        file: &mut (impl Read + Seek),
        change: impl FnOnce(&mut Movie),
    ) -> Result<Video, Error> {
        let end = file.seek(SeekFrom::End(0))?;
        let outside = Outside::read(file, end)?;
        let mut movie = Movie::read(&outside.index).map_err(|e| match e {
            Error::NotAVideo if outside.notes => Error::OtherKind,
            e => e,
        })?;
        change(&mut movie);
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
pub(crate) const UPRIGHT: [u8; 36] =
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
            left_over: picture.left_over(timescale),
            sound: match &sound {
                None => Sound::None,
                Some(sound) if sound.sounds_plain() => Sound::Plain,
                Some(_) => Sound::Other,
            },
            own_speed: picture.has_own_speed()
                && sound.as_ref().is_none_or(|sound| sound.has_own_speed()),
        };
        Ok(Movie {
            about,
            timescale,
            playing,
            matrix,
            tracks: [Some(picture), sound].into_iter().flatten().collect(),
        })
    }

    fn unturn(&mut self) -> Turn {
        // The picture is first.
        self.tracks
            .first_mut()
            .map(Track::unturn)
            .unwrap_or_default()
    }

    fn uncut(&mut self) -> Option<Cuts> {
        let mut cuts = (self.tracks.iter_mut())
            .map(|track| track.uncut(self.timescale))
            // Each track's list goes, whatever another's says.
            .collect::<Vec<_>>()
            .into_iter();
        Some(Cuts {
            pictures: cuts.next().flatten()?,
            sound: cuts.next().unwrap_or(Some(Cut::default()))?,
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

/// Whether one of these parts, or one in them, holds a place. Letters alone don't say so:
/// "loci" is in every song about velocity.
fn holds_a_place(bytes: &[u8], depth: u32) -> bool {
    parts(bytes).any(|part| match part {
        Ok((name, body)) => match &name {
            // As MOV and MP4 write it, and what may be anything.
            b"\xA9xyz" | b"loci" | b"uuid" => true,
            b"trak" | b"mdia" | b"minf" | b"udta" | b"ilst" | b"meta" => {
                // MP4's `meta` has a version before its parts, and MOV's doesn't.
                let has_version = name == *b"meta" && body.get(4..8) != Some(b"hdlr");
                let inside = body.get(if has_version { 4 } else { 0 }..);
                depth == 0 || holds_a_place(inside.unwrap_or_default(), depth - 1)
            }
            _ => false,
        },
        // It can't be told, so it's asked about.
        Err(_) => true,
    })
}

/// What a file is that shows no pictures: no video if it's sound alone, whose title and
/// cover are meant to be seen, and otherwise one that can't be cleaned.
fn without_pictures(moov: &[u8], seen: &[Seen]) -> Error {
    /// How Apple calls it in a list of notes, and how a picture does.
    const WORDS: [&[u8]; 2] = [b"com.apple.quicktime.location", b"GPSLatitude"];
    /// Deeper than any list of notes is.
    const DEEP: u32 = 8;
    let names_a_place = holds_a_place(moov, DEEP)
        || WORDS
            .iter()
            .any(|word| moov.windows(word.len()).any(|w| w == *word));
    match seen {
        [] => Error::Damaged,
        _ if names_a_place || seen.iter().any(|t| t.role != Some(Role::Sound)) => Error::OtherKind,
        _ => Error::NotAVideo,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `inner` in parts called `names`, the last the innermost, each beginning with `before`.
    fn within(names: &[(&Name, &[u8])], inner: &[u8]) -> Vec<u8> {
        names
            .iter()
            .rev()
            .fold(inner.to_vec(), |inner, (name, before)| {
                let mut out = Vec::new();
                part(&mut out, name, |out| {
                    out.put(before);
                    out.put(&inner);
                });
                out
            })
    }

    #[test]
    fn a_place_is_found_wherever_notes_are_kept() {
        let place = within(&[(b"\xA9xyz", b"+52.3")], b"");
        let handler = within(&[(b"hdlr", b"mdta")], b"");
        for around in [
            &[(b"udta", &b""[..])][..],
            &[(b"trak", b""), (b"udta", b"")],
            &[(b"udta", b""), (b"meta", b"\0\0\0\0"), (b"ilst", b"")],
            &[(b"meta", &handler), (b"ilst", b"")],
        ] {
            assert!(holds_a_place(&within(around, &place), 8), "{around:?}");
            let title = within(&[(b"\xA9nam", b"\0\0\0\x0Cloci")], b"");
            assert!(!holds_a_place(&within(around, &title), 8), "{around:?}");
        }
        assert!(holds_a_place(b"\0\0\0\x40udta", 8), "it's cut off");
    }

    /// Parts in parts in parts end, and can't be told.
    #[test]
    fn endless_parts_are_not_followed() {
        let mut deep = Vec::new();
        for left in (1..=1_u32 << 17).rev() {
            deep.put_u32(left * 8);
            deep.put(b"udta");
        }
        assert!(holds_a_place(&deep, 8));
    }
}
