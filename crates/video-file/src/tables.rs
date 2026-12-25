//! Where a track's samples are, and when each is due. The tables are checked against each
//! other here, then go into the new file as they were, but for the places.

use std::iter::{repeat, repeat_n};
use std::ops::Range;

use crate::Error;
use crate::about::MOST_A_SECOND;
use crate::parts::{Fields, Name, Put, find, need, part, parts};

/// The most chunks a track can have: over half an hour even with one for each picture, and
/// most have fewer than two a second. Each takes far more memory than its row does.
pub(crate) const MAX_CHUNKS: usize = 1 << 17;

/// A table whose rows were counted: they're all there.
#[derive(Clone, Copy)]
struct Table<'a> {
    /// Its version and flags.
    version: u32,
    rows: &'a [u8],
    count: u32,
}

impl<'a> Table<'a> {
    fn read(body: &'a [u8], row: usize) -> Result<Self, Error> {
        let mut fields = Fields::new(body);
        let version = fields.u32()?;
        Self::counted(fields, version, row)
    }

    /// Itself, unless it has more rows than a track may have chunks.
    fn few(self) -> Result<Self, Error> {
        match self.count as usize {
            ..=MAX_CHUNKS => Ok(self),
            _ => Err(Error::Damaged),
        }
    }

    /// As [`Self::read`], from where the number of rows is.
    fn counted(mut fields: Fields<'a>, version: u32, row: usize) -> Result<Self, Error> {
        let count = fields.u32()?;
        let long = usize::try_from(count).ok().and_then(|n| n.checked_mul(row));
        let rows = fields.take(long.ok_or(Error::Damaged)?)?;
        Ok(Table {
            version,
            rows,
            count,
        })
    }

    /// Its rows, each of `N` numbers.
    fn rows<const N: usize>(&self) -> impl Iterator<Item = [u32; N]> + use<'a, N> {
        let (numbers, _) = self.rows.as_chunks::<4>();
        let (rows, _) = numbers.as_chunks::<N>();
        rows.iter().map(|row| row.map(u32::from_be_bytes))
    }

    fn write(&self, out: &mut Vec<u8>, name: &Name) {
        part(out, name, |out| {
            out.put_u32(self.version);
            out.put_u32(self.count);
            out.put(self.rows);
        });
    }
}

/// How many samples have to be decoded before one sounds right, for all or some of them.
/// Without it, macOS takes the sound's beginning off once more and it's early by 44 ms.
struct RunUp<'a> {
    kind: Name,
    /// Each a number of samples, in 16 bits.
    amounts: &'a [u8],
    /// How many samples in a row have which of them, counted from 1; 0 is none.
    rows: Table<'a>,
}

impl<'a> RunUp<'a> {
    /// The two parts of `stbl` about run-ups, if they're there and as usual.
    fn read(stbl: &'a [u8], samples: u32) -> Result<Option<Self>, Error> {
        for kind in [*b"roll", *b"prol"] {
            let of_kind = |name: &Name, version: u32| {
                (parts(stbl).filter_map(Result::ok))
                    .find(|(n, body)| {
                        n == name
                            && body.starts_with(&version.to_be_bytes())
                            && body.get(4..8) == Some(&kind)
                    })
                    .map(|(_, body)| &body[8..])
            };
            let (Some(amounts), Some(rows)) = (of_kind(b"sgpd", 1 << 24), of_kind(b"sbgp", 0))
            else {
                continue;
            };
            let mut fields = Fields::new(amounts);
            if fields.u32()? != 2 {
                continue;
            }
            let count = fields.u32()?;
            let long = usize::try_from(count).ok().and_then(|n| n.checked_mul(2));
            let amounts = fields.take(long.ok_or(Error::Damaged)?)?;
            let rows = Table::counted(Fields::new(rows), 0, 8)?;
            let grouped: u64 = rows.rows().map(|[n, _]| u64::from(n)).sum();
            if grouped > samples.into() || rows.rows().any(|[_, which]| which > count) {
                return Err(Error::Damaged);
            }
            return Ok(Some(RunUp {
                kind,
                amounts,
                rows,
            }));
        }
        Ok(None)
    }

    fn write(&self, out: &mut Vec<u8>) {
        part(out, b"sgpd", |out| {
            out.put_u32(1 << 24);
            out.put(&self.kind);
            out.put_u32(2);
            out.put_u32((self.amounts.len() / 2) as u32);
            out.put(self.amounts);
        });
        part(out, b"sbgp", |out| {
            out.put_u32(0);
            out.put(&self.kind);
            out.put_u32(self.rows.count);
            out.put(self.rows.rows);
        });
    }
}

/// Where each chunk of samples goes in the new file, and whether any is past 4 GB.
pub(crate) struct Places {
    pub(crate) begins: Vec<u64>,
    pub(crate) long: bool,
}

/// How long each sample is.
enum Sizes<'a> {
    /// All of them this long.
    Same(u32),
    Each(Table<'a>),
}

pub(crate) struct Tables<'a> {
    /// How long each sample shows, and how much later than it's decoded.
    times: Table<'a>,
    delays: Option<Table<'a>>,
    /// The least and the longest delay: five numbers.
    delay_range: Option<&'a [u8]>,
    /// The samples that can be started from; all can, if it isn't said.
    starts: Option<Table<'a>>,
    /// Those that nearly can, in a MOV.
    part_starts: Option<Table<'a>>,
    /// Which samples others need, in a byte for each.
    needed: Option<&'a [u8]>,
    run_up: Option<RunUp<'a>>,
    chunks: Table<'a>,
    sizes: Sizes<'a>,
    pub(crate) samples: u32,
    /// How long all of them take, as its track counts.
    pub(crate) length: u64,
    /// Where each chunk of samples is in the old file.
    pub(crate) places: Vec<Range<u64>>,
}

impl<'a> Tables<'a> {
    /// The tables in `stbl`, whose track has `entries` descriptions. `None` if it has no
    /// samples.
    pub(crate) fn read(stbl: &'a [u8], entries: u32) -> Result<Option<Self>, Error> {
        let mut fields = Fields::new(need(stbl, b"stsz")?);
        fields.u32()?;
        let same = fields.u32()?;
        let samples = fields.u32()?;
        if samples == 0 {
            return Ok(None);
        }
        let sizes = match same {
            0 => {
                let each = Table::read(&need(stbl, b"stsz")?[4..], 4)?;
                Sizes::Each(Table { version: 0, ..each })
            }
            same => Sizes::Same(same),
        };
        let times = Table::read(need(stbl, b"stts")?, 8)?;
        let table = |name, row| find(stbl, name)?.map(|t| Table::read(t, row)).transpose();
        let delays = table(b"ctts", 8)?;
        for counted in [Some(&times), delays.as_ref()].into_iter().flatten() {
            let all: u64 = counted.rows().map(|[count, _]| u64::from(count)).sum();
            if all != samples.into() {
                return Err(Error::Damaged);
            }
        }
        let starts = table(b"stss", 4)?;
        let part_starts = table(b"stps", 4)?;
        for starts in [&starts, &part_starts].into_iter().flatten() {
            let mut last = 0;
            for [sample] in starts.rows() {
                if sample <= last || sample > samples {
                    return Err(Error::Damaged);
                }
                last = sample;
            }
        }
        let delay_range = find(stbl, b"cslg")?.filter(|r| match r.first() {
            Some(0) => r.len() == 24,
            Some(1) => r.len() == 44,
            _ => false,
        });
        let length = |[count, each]: [u32; 2]| u64::from(count) * u64::from(each);
        let mut tables = Tables {
            length: times.rows().map(length).fold(0, u64::saturating_add),
            times,
            delays,
            delay_range,
            starts,
            part_starts,
            needed: find(stbl, b"sdtp")?.filter(|n| n.len() == 4 + samples as usize),
            run_up: RunUp::read(stbl, samples)?,
            chunks: Table::read(need(stbl, b"stsc")?, 12)?,
            sizes,
            samples,
            places: Vec::new(),
        };
        tables.places = tables.find_chunks(stbl, entries)?;
        Ok(Some(tables))
    }

    /// When each sample is decoded. As many as there are: that can be a great many.
    fn decoded(&self) -> impl Iterator<Item = u64> {
        let gaps = (self.times.rows()).flat_map(|[count, each]| repeat_n(each, count as usize));
        gaps.scan(0_u64, |next, gap| {
            let at = *next;
            *next = at.saturating_add(gap.into());
            Some(at)
        })
    }

    /// When each sample shows.
    pub(crate) fn due(&self) -> impl Iterator<Item = i128> {
        let delays = (self.delays.iter().flat_map(Table::rows))
            .flat_map(|[count, by]| repeat_n(by.cast_signed(), count as usize))
            .chain(repeat(0));
        let decoded = self.decoded().map(i128::from);
        decoded.zip(delays).map(|(at, by)| at + i128::from(by))
    }

    /// Whether no second of it has many more pictures than [`MOST_A_SECOND`], where a track
    /// counts `second` to one. Not each by itself: phones' own times are uneven.
    pub(crate) fn are_apart(&self, second: u32) -> bool {
        const MANY: usize = MOST_A_SECOND as usize * 5 / 4;
        let later = self.decoded().skip(MANY);
        (self.decoded().zip(later)).all(|(at, later)| later - at >= second.into())
    }

    /// How many samples have to be decoded before the one that's `n`th, counted from 0.
    pub(crate) fn needed_before(&self, n: usize) -> usize {
        let Some(starts) = &self.starts else {
            return 0;
        };
        // Counted from 1, and in order.
        let starts = starts.rows().map(|[start]| start as usize - 1);
        n - starts.take_while(|start| *start <= n).last().unwrap_or(0)
    }

    /// The most any sample is moved by, sooner or later, from when it's decoded.
    pub(crate) fn longest_delay(&self) -> u64 {
        let rows = self.delays.iter().flat_map(Table::rows::<2>);
        // Old MOVs write one below zero without saying that they can be.
        let by = rows.map(|[_, by]| by.cast_signed().unsigned_abs());
        by.max().unwrap_or(0).into()
    }

    /// Where each chunk is: from where they begin, how many samples each has, and how long
    /// those are.
    fn find_chunks(&self, stbl: &[u8], entries: u32) -> Result<Vec<Range<u64>>, Error> {
        let begins: Vec<u64> = match find(stbl, b"stco")? {
            Some(short) => {
                let short = Table::read(short, 4)?.few()?;
                short.rows().map(|[at]| at.into()).collect()
            }
            None => {
                let long = Table::read(need(stbl, b"co64")?, 8)?.few()?;
                let whole = |[high, low]: [u32; 2]| u64::from(high) << 32 | u64::from(low);
                long.rows().map(whole).collect()
            }
        };
        let mut kinds = self.chunks.rows::<3>().peekable();
        let mut lengths = match &self.sizes {
            Sizes::Each(each) => Some(each.rows::<1>()),
            Sizes::Same(_) => None,
        };
        let mut left = u64::from(self.samples);
        let mut in_each = 0;
        let mut places = Vec::with_capacity(begins.len());
        for (n, begin) in (1..).zip(begins) {
            if let Some([_, samples, entry]) = kinds.next_if(|[first, ..]| *first == n) {
                if samples == 0 || !(1..=entries).contains(&entry) {
                    return Err(Error::Damaged);
                }
                in_each = samples;
            }
            // None yet: the first chunk says nothing.
            if in_each == 0 {
                return Err(Error::Damaged);
            }
            left = left.checked_sub(in_each.into()).ok_or(Error::Damaged)?;
            let long: u64 = match (&self.sizes, &mut lengths) {
                (Sizes::Same(same), _) => u64::from(*same) * u64::from(in_each),
                (_, Some(lengths)) => (lengths.take(in_each as usize))
                    .map(|[length]| u64::from(length))
                    .sum(),
                (_, None) => 0,
            };
            places.push(begin..begin.checked_add(long).ok_or(Error::Damaged)?);
        }
        // A sample in no chunk, or a chunk that isn't there.
        if left > 0 || kinds.next().is_some() {
            return Err(Error::Damaged);
        }
        Ok(places)
    }

    /// Writes them, with each chunk beginning at its one of `places`.
    pub(crate) fn write(&self, out: &mut Vec<u8>, places: &Places) {
        self.times.write(out, b"stts");
        if let Some(delays) = &self.delays {
            delays.write(out, b"ctts");
        }
        if let Some(range) = self.delay_range {
            part(out, b"cslg", |out| out.put(range));
        }
        if let Some(starts) = &self.starts {
            starts.write(out, b"stss");
        }
        if let Some(starts) = &self.part_starts {
            starts.write(out, b"stps");
        }
        if let Some(needed) = self.needed {
            part(out, b"sdtp", |out| out.put(needed));
        }
        if let Some(run_up) = &self.run_up {
            run_up.write(out);
        }
        self.chunks.write(out, b"stsc");
        part(out, b"stsz", |out| {
            out.put_u32(0);
            match &self.sizes {
                Sizes::Same(same) => {
                    out.put_u32(*same);
                    out.put_u32(self.samples);
                }
                Sizes::Each(each) => {
                    out.put_u32(0);
                    out.put_u32(each.count);
                    out.put(each.rows);
                }
            }
        });
        part(out, if places.long { b"co64" } else { b"stco" }, |out| {
            out.put_u32(0);
            out.put_u32(places.begins.len() as u32);
            for begin in &places.begins {
                match places.long {
                    true => out.put_u64(*begin),
                    false => out.put_u32(*begin as u32),
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tables of `count` samples of a byte each, every one a chunk of its own, whose places
    /// are `long` or not.
    fn of_single_ones(count: u32, long: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut table = |name: &Name, numbers: &[u32]| {
            part(&mut out, name, |out| {
                numbers.iter().for_each(|n| out.put_u32(*n));
            });
        };
        table(b"stsz", &[0, 1, count]);
        table(b"stts", &[0, 1, count, 1]);
        table(b"stsc", &[0, 1, 1, 1, 1]);
        let mut places = vec![0, count];
        for at in 0..count {
            places.extend(long.then_some(0));
            places.push(at);
        }
        table(if long { b"co64" } else { b"stco" }, &places);
        out
    }

    /// Each takes a few times the memory its row does.
    #[test]
    fn only_so_many_chunks_are_kept() {
        let most = MAX_CHUNKS as u32;
        for long in [false, true] {
            let enough = of_single_ones(most, long);
            assert!(matches!(Tables::read(&enough, 1), Ok(Some(_))), "{long}");
            let more = of_single_ones(most + 1, long);
            let refused = matches!(Tables::read(&more, 1), Err(Error::Damaged));
            assert!(refused, "{long}");
        }
    }
}
