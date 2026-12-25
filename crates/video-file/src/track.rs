//! One track: its pictures or its sound, when they play and which way up they are.

use std::time::Duration;

use crate::Error;
use crate::about::{Cut, LONGEST, MOST_A_SECOND, Turn, most_in};
use crate::entry::{self, Entries, Picture};
use crate::movie::UPRIGHT;
use crate::parts::{Fields, Name, Put, find, is_long, need, part, parts};
use crate::tables::{Places, Tables};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Picture,
    Sound,
}

/// The most stretches a track can be cut into. Phones and encoders write one or two.
const MAX_EDITS: usize = 1024;

/// How many pictures of what was cut off may have to be decoded before the first that shows:
/// ten seconds of them. Cameras and encoders start afresh every few seconds.
const MOST_BEFORE: usize = 10 * MOST_A_SECOND as usize;

/// A track that's kept, as far as it goes into the new file.
pub(crate) struct Track<'a> {
    role: Role,
    pub(crate) length: u64,
    /// Those of the same group stand in for each other. 0 is none.
    pub(crate) group: u16,
    /// Volume and a reserved field, then the matrix that turns it, then width and height.
    volume: [u8; 4],
    shape: [u8; 44],
    /// Which stretches of it play, in which order: what keeps sound and picture in step.
    edits: Option<&'a [u8]>,
    timescale: u32,
    media_length: u64,
    entries: Entries,
    pub(crate) tables: Tables<'a>,
}

/// What a track is, before it's looked at closely.
pub(crate) struct Seen<'a> {
    trak: &'a [u8],
    pub(crate) role: Option<Role>,
    /// Players leave one alone that isn't.
    pub(crate) enabled: bool,
}

impl<'a> Seen<'a> {
    pub(crate) fn of(trak: &'a [u8]) -> Result<Self, Error> {
        let (_, flags) = Fields::new(need(trak, b"tkhd")?).version()?;
        let mut handler = Fields::new(need(need(trak, b"mdia")?, b"hdlr")?);
        handler.take(8)?;
        let role = match &handler.array()? {
            b"vide" => Some(Role::Picture),
            b"soun" => Some(Role::Sound),
            _ => None,
        };
        Ok(Seen {
            trak,
            role,
            enabled: flags & 1 != 0,
        })
    }

    /// All of it. `None` if it has no samples.
    pub(crate) fn read(&self, role: Role) -> Result<Option<Track<'a>>, Error> {
        let mut head = Fields::new(need(self.trak, b"tkhd")?);
        let (long, _) = head.long()?;
        head.time(long)?;
        head.time(long)?;
        head.take(8)?;
        let length = head.time(long)?;
        // Reserved, and its layer.
        head.take(10)?;
        let group = head.u16()?;
        let (volume, mut shape) = (head.array()?, head.array()?);

        let mdia = need(self.trak, b"mdia")?;
        let mut media = Fields::new(need(mdia, b"mdhd")?);
        let (long, _) = media.long()?;
        media.time(long)?;
        media.time(long)?;
        let timescale = media.u32()?;
        if timescale == 0 {
            return Err(Error::Damaged);
        }
        let media_length = media.time(long)?;

        let minf = need(mdia, b"minf")?;
        let whole = references(minf)?;
        let stbl = need(minf, b"stbl")?;
        let entries = entry::rewrite(need(stbl, b"stsd")?, role, &whole)?;
        let Some(tables) = Tables::read(stbl, entries.count)? else {
            return Ok(None);
        };
        if let Some(picture) = &entries.picture {
            fill_in_size(&mut shape, picture.size);
        }
        // One that comes later than all of them last wouldn't be waited for.
        if tables.longest_delay() > tables.length.saturating_add(timescale.into()) {
            return Err(Error::Damaged);
        }
        let edits = match find(self.trak, b"edts")? {
            Some(edts) => find(edts, b"elst")?.map(edits).transpose()?,
            None => None,
        };
        Ok(Some(Track {
            role,
            length,
            group,
            volume,
            shape,
            edits,
            timescale,
            media_length,
            entries,
            tables,
        }))
    }
}

/// Whether each place a track's samples can be in is the file itself.
fn references(minf: &[u8]) -> Result<Vec<bool>, Error> {
    let mut fields = Fields::new(need(need(minf, b"dinf")?, b"dref")?);
    fields.take(8)?;
    let own = |part: Result<(Name, &[u8]), Error>| {
        let (_, flags) = Fields::new(part?.1).version()?;
        Ok(flags & 1 != 0)
    };
    parts(fields.rest()).map(own).collect()
}

/// A track that says no width or height is shown at its codec's: `size`. It's written down,
/// so that nobody after us sees a picture of nothing.
fn fill_in_size(shape: &mut [u8; 44], size: (u16, u16)) {
    let (sides, _) = shape[36..].as_chunks_mut::<4>();
    for (side, coded) in sides.iter_mut().zip([size.0, size.1]) {
        // Whole pixels, before 16 bits of what's after the point.
        if side.starts_with(&[0, 0]) {
            *side = (u32::from(coded) << 16).to_be_bytes();
        }
    }
}

/// One line of an edit list.
struct Stretch {
    /// As the movie counts.
    length: u64,
    /// Where it begins in the track, as that counts. Nothing plays for as long if that's
    /// before it.
    begins: Option<u64>,
    /// 16 bits before the point and 16 after.
    speed: [u8; 4],
}

fn stretches(elst: &[u8]) -> impl Iterator<Item = Stretch> + '_ {
    let long = elst.first() == Some(&1);
    let rows = elst.get(8..).unwrap_or_default();
    rows.chunks_exact(if long { 20 } else { 12 })
        .map(move |row| {
            let mut fields = Fields::new(row);
            let mut time = || fields.time(long).unwrap_or(0);
            let (length, begins) = (time(), time());
            let last = if long {
                i64::MAX as u64
            } else {
                i32::MAX as u64
            };
            Stretch {
                length,
                begins: (begins <= last).then_some(begins),
                speed: row.last_chunk().copied().unwrap_or_default(),
            }
        })
}

/// `count` of so many a second.
fn time(count: u64, scale: u32) -> Duration {
    let nanos = u128::from(count) * 1_000_000_000 / u128::from(scale.max(1));
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}

/// The one stretch an edit list has play, in a movie and a track that count so many a second.
/// `None` if there are several, or none.
fn one_cut(elst: &[u8], movie: u32, track: u32) -> Option<Cut> {
    let mut before = 0_u64;
    let mut cut: Option<(u64, u64)> = None;
    let mut over = false;
    for one in stretches(elst) {
        cut = match (one.begins, cut) {
            (None, None) => {
                before = before.saturating_add(one.length);
                None
            }
            // Nothing after it isn't anything, unless something follows.
            (None, some) => {
                over = true;
                some
            }
            (Some(begins), None) => Some((begins, one.length)),
            // It goes on where the last one stopped, as near as the movie counts.
            (Some(begins), Some((from, length))) => {
                let stopped = time(from, track).saturating_add(time(length, movie));
                let apart = time(begins, track).abs_diff(stopped);
                if over || length == 0 || apart > time(1, movie) + time(1, track) {
                    return None;
                }
                Some((from, length.saturating_add(one.length)))
            }
        };
    }
    match cut {
        None if before > 0 => None,
        None => Some(Cut::default()),
        Some((begins, length)) => Some(Cut {
            begins: time(begins, track),
            after: time(before, movie),
            length: (length > 0).then(|| time(length, movie)),
        }),
    }
}

/// The edit list, up to the end of what it says it holds.
fn edits(elst: &[u8]) -> Result<&[u8], Error> {
    let mut fields = Fields::new(elst);
    let (long, _) = fields.long()?;
    let count = fields.u32()? as usize;
    if count > MAX_EDITS {
        return Err(Error::Damaged);
    }
    let row = if long { 20 } else { 12 };
    let rows = count.checked_mul(row).ok_or(Error::Damaged)?;
    fields.take(rows)?;
    Ok(&elst[..8 + rows])
}

/// Whether pictures are only turned by quarters, mirrored and moved: neither enlarged nor
/// slanted.
fn is_quarter_turn(matrix: [u32; 9]) -> bool {
    const ONE: u32 = 1 << 16;
    const WHOLE: u32 = 1 << 30;
    let [a, b, u, c, d, v, _, _, w] = matrix;
    let one = |n: u32| n == ONE || n == ONE.wrapping_neg();
    let straight = one(a) && one(d) && (b, c) == (0, 0);
    let turned = one(b) && one(c) && (a, d) == (0, 0);
    (straight || turned) && (u, v, w) == (0, 0, WHOLE)
}

impl Track<'_> {
    /// How long it plays, in a movie that counts `movie` to a second: its edits, or else
    /// all of its samples.
    pub(crate) fn plays_for(&self, movie: u32) -> Duration {
        let edited: u64 = match self.edits {
            Some(elst) => stretches(elst).fold(0, |sum, one| sum.saturating_add(one.length)),
            None => 0,
        };
        let (count, scale) = match edited {
            0 => (self.tables.length, self.timescale),
            some => (some, movie),
        };
        Duration::try_from_secs_f64(count as f64 / f64::from(scale.max(1))).unwrap_or(Duration::MAX)
    }

    /// Whether all of it plays at the speed it was recorded at.
    pub(crate) fn has_own_speed(&self) -> bool {
        let edits = self.edits.unwrap_or_default();
        stretches(edits).all(|one| one.speed == [0, 1, 0, 0])
    }

    /// How many of its samples don't show, being from before it was cut without encoding it
    /// again, in a movie that counts `movie` to a second. 0 unless the time each takes bears
    /// them out, and few have to be decoded to get to the first that shows.
    pub(crate) fn left_over(&self, movie: u32) -> u32 {
        let mut kept = stretches(self.edits.unwrap_or_default())
            .filter_map(|one| Some((one.begins?, one.length)));
        let (Some((begins, length)), None) = (kept.next(), kept.next()) else {
            return 0;
        };
        let samples = self.samples();
        // First, so that no more than so many are looked at.
        let most = most_in(time(self.tables.length, self.timescale).min(LONGEST));
        if u64::from(samples) > most || !self.tables.are_apart(self.timescale) {
            return 0;
        }
        let length = u128::from(length) * u128::from(self.timescale) / u128::from(movie.max(1));
        let begins = i128::from(begins);
        let ends = begins.saturating_add_unsigned(length);
        let mut shown = (self.tables.due().enumerate())
            .filter(|(_, at)| (begins..ends).contains(at))
            .map(|(n, _)| n);
        // If none is, then it's not what it says.
        match shown.next() {
            Some(first) if self.tables.needed_before(first) <= MOST_BEFORE => {
                samples.saturating_sub(1 + shown.count() as u32)
            }
            _ => 0,
        }
    }

    pub(crate) fn samples(&self) -> u32 {
        self.tables.samples
    }

    /// Whether it's a kind of sound that plays in a message.
    pub(crate) fn sounds_plain(&self) -> bool {
        self.entries.sound.is_some()
    }

    /// Has its pictures shown as they're encoded. How they were to be turned, if that's a way
    /// [`is_quarter_turn`] knows.
    pub(crate) fn unturn(&mut self) -> Turn {
        let (matrix, _) = self.shape[..36].as_chunks::<4>();
        // Down and to the right are positive; see QuickTime's "Matrices".
        let [a, b, _, c, d] = std::array::from_fn(|n| i32::from_be_bytes(matrix[n]));
        self.shape[..36].copy_from_slice(&UPRIGHT);
        let on_its_side = a == 0;
        let (across, down) = if on_its_side { (c, b) } else { (a, d) };
        Turn {
            on_its_side,
            right_to_left: across < 0,
            upside_down: down < 0,
        }
    }

    /// Has all of it play, in a movie that counts `movie` to a second. The one stretch of it
    /// that was to; `None` if there were several.
    pub(crate) fn uncut(&mut self, movie: u32) -> Option<Cut> {
        let edits = self.edits.take();
        // Pictures decoded ahead of their time show that much later than they're counted to.
        let shown = (self.tables.length).saturating_add(self.tables.longest_delay());
        self.media_length = self.media_length.max(shown);
        let whole = u128::from(self.media_length) * u128::from(movie);
        self.length = u64::try_from(whole.div_ceil(self.timescale.into())).unwrap_or(u64::MAX);
        one_cut(edits.unwrap_or_default(), movie, self.timescale)
    }

    /// Its pictures, and the size they're shown at. Theirs isn't known if they're shown in
    /// a way nobody films in.
    pub(crate) fn picture(&self) -> Option<(Picture, (u32, u32))> {
        let mut picture = self.entries.picture?;
        let (width, height) = picture.size;
        let number = |at: usize| {
            let four = self.shape[at..].first_chunk();
            u32::from_be_bytes(four.copied().unwrap_or_default())
        };
        // Often not its codec's: pixels needn't be square.
        let shown = (number(36) >> 16, number(40) >> 16);
        // Films are squeezed to half their width at most.
        let near = |shown: u32, coded: u16| {
            let coded = u32::from(coded);
            shown <= coded * 2 && coded <= shown.saturating_mul(2)
        };
        let matrix = std::array::from_fn(|n| number(4 * n));
        if !is_quarter_turn(matrix) || !near(shown.0, width) || !near(shown.1, height) {
            picture.coded = None;
        }
        // A quarter turn has nothing on the matrix's diagonal.
        let on_its_side = number(0) == 0 && number(16) == 0 && number(4) != 0;
        Some(match on_its_side {
            true => (picture, (shown.1, shown.0)),
            false => (picture, shown),
        })
    }

    /// Writes it as track `id`, with its chunks of samples at `places`.
    pub(crate) fn write(&self, out: &mut Vec<u8>, id: u32, places: &Places, mov: bool) {
        part(out, b"trak", |out| {
            self.write_head(out, id);
            if let Some(edits) = self.edits {
                part(out, b"edts", |out| {
                    part(out, b"elst", |out| out.put(edits));
                });
            }
            part(out, b"mdia", |out| {
                self.write_media_head(out, mov);
                part(out, b"minf", |out| {
                    match self.role {
                        Role::Picture => part(out, b"vmhd", |out| {
                            out.put_u32(1);
                            out.put(&[0; 8]);
                        }),
                        Role::Sound => part(out, b"smhd", |out| out.put(&[0; 8])),
                    }
                    part(out, b"dinf", |out| {
                        part(out, b"dref", |out| {
                            out.put_u32(0);
                            out.put_u32(1);
                            // This very file.
                            part(out, b"url ", |out| out.put_u32(1));
                        });
                    });
                    part(out, b"stbl", |out| {
                        part(out, b"stsd", |out| out.put(&self.entries.written));
                        self.tables.write(out, places);
                    });
                });
            });
        });
    }

    fn write_head(&self, out: &mut Vec<u8>, id: u32) {
        let long = is_long(&[self.length]);
        part(out, b"tkhd", |out| {
            // On, and part of the movie.
            out.put_long(long, 3);
            // Made and changed: never said.
            out.put_time(long, 0);
            out.put_time(long, 0);
            out.put_u32(id);
            out.put_u32(0);
            out.put_time(long, self.length);
            out.put(&[0; 12]);
            out.put(&self.volume);
            out.put(&self.shape);
        });
    }

    fn write_media_head(&self, out: &mut Vec<u8>, mov: bool) {
        /// "und", in five bits a letter: the language isn't said.
        const NO_LANGUAGE: u16 = 0x55C4;
        let long = is_long(&[self.media_length]);
        part(out, b"mdhd", |out| {
            out.put_long(long, 0);
            out.put_time(long, 0);
            out.put_time(long, 0);
            out.put_u32(self.timescale);
            out.put_time(long, self.media_length);
            out.put_u16(NO_LANGUAGE);
            out.put_u16(0);
        });
        part(out, b"hdlr", |out| {
            out.put_u32(0);
            // Old players know a MOV's parts by this word.
            out.put(if mov { b"mhlr" } else { &[0; 4] });
            out.put(match self.role {
                Role::Picture => b"vide",
                Role::Sound => b"soun",
            });
            // Nor the name of the program that wrote it: an empty one.
            out.put(&[0; 13]);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_quarter_turns_and_mirrors_are_known() {
        const ONE: u32 = 1 << 16;
        const LESS: u32 = ONE.wrapping_neg();
        let shape = |a, b, c, d| [a, b, 0, c, d, 0, 1080 << 16, 0, 1 << 30];
        for (a, b, c, d) in [
            (ONE, 0, 0, ONE),
            (0, ONE, LESS, 0),
            (LESS, 0, 0, LESS),
            (0, LESS, ONE, 0),
            (LESS, 0, 0, ONE),
        ] {
            assert!(is_quarter_turn(shape(a, b, c, d)));
        }
        for (a, b, c, d) in [
            (ONE * 100, 0, 0, ONE),
            (ONE, 1, 0, ONE),
            (ONE, ONE, ONE, ONE),
            (0, 0, 0, 0),
            (46_341, 46_341, 46_341, 46_341),
        ] {
            assert!(!is_quarter_turn(shape(a, b, c, d)), "{a} {b} {c} {d}");
        }
        let mut leaning = shape(ONE, 0, 0, ONE);
        leaning[2] = 1;
        assert!(!is_quarter_turn(leaning));
    }

    #[test]
    fn only_one_stretch_is_cut_out() {
        // A movie counts 1,000 a second and the track 48,000.
        let cut = |rows: &[(u32, i32)]| {
            let mut elst = vec![0; 8];
            for (length, begins) in rows {
                elst.extend(length.to_be_bytes());
                elst.extend(begins.to_be_bytes());
                elst.extend([0, 1, 0, 0]);
            }
            one_cut(&elst, 1_000, 48_000).map(|c| {
                let length = c.length.map(|length| length.as_millis());
                (c.begins.as_millis(), c.after.as_millis(), length)
            })
        };
        assert_eq!(cut(&[]), Some((0, 0, None)));
        assert_eq!(cut(&[(2_000, 4_800)]), Some((100, 0, Some(2_000))));
        assert_eq!(cut(&[(0, 4_800)]), Some((100, 0, None)), "to its end");
        // It begins later than the video, or ends earlier.
        let later = Some((100, 300, Some(2_000)));
        assert_eq!(cut(&[(100, -1), (200, -1), (2_000, 4_800)]), later);
        let earlier = [(2_000, 4_800), (500, -1)];
        assert_eq!(cut(&earlier), Some((100, 0, Some(2_000))));
        // In two, but nothing is missing between them: the second is 1 ms off by rounding.
        let goes_on = [(2_000, 4_800), (500, 100_830)];
        assert_eq!(cut(&goes_on), Some((100, 0, Some(2_500))));
        for several in [
            &[(2_000, 4_800), (500, 110_000)][..],
            &[(2_000, 4_800), (500, 4_800)],
            &[(2_000, 4_800), (500, -1), (500, 100_800)],
            &[(0, 4_800), (500, 100_800)],
            &[(500, -1)],
        ] {
            assert_eq!(cut(several), None, "{several:?}");
        }
        // The long version, with times no video has.
        let mut long = vec![1, 0, 0, 0, 0, 0, 0, 1];
        long.extend([0x7F; 16]);
        long.extend([0, 1, 0, 0]);
        assert!(one_cut(&long, 1, 1).is_some());
        long.splice(0..8, [1, 0, 0, 0, 0, 0, 0, 2]);
        long.extend_from_within(8..28);
        assert_eq!(one_cut(&long, 1, 1), None);
    }

    #[test]
    fn only_so_many_edits_are_kept() {
        let list = |count: usize| {
            let mut out = vec![0; 8 + 12 * count];
            out[4..8].copy_from_slice(&(count as u32).to_be_bytes());
            out
        };
        assert!(edits(&list(MAX_EDITS)).is_ok());
        assert_eq!(edits(&list(MAX_EDITS + 1)), Err(Error::Damaged));
    }
}
