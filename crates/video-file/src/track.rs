//! One track: its pictures or its sound, when they play and which way up they are.

use crate::Error;
use crate::entry;
use crate::parts::{Fields, Name, Put, find, is_long, need, part, parts};
use crate::tables::{Places, Tables};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Picture,
    Sound,
}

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
    entries: Vec<u8>,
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
        let (volume, shape) = (head.array()?, head.array()?);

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
        let count = Fields::new(&entries[4..]).u32()?;
        let Some(tables) = Tables::read(stbl, count)? else {
            return Ok(None);
        };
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

/// The edit list, up to the end of what it says it holds.
fn edits(elst: &[u8]) -> Result<&[u8], Error> {
    let mut fields = Fields::new(elst);
    let (long, _) = fields.long()?;
    let count = fields.u32()? as usize;
    let row = if long { 20 } else { 12 };
    let rows = count.checked_mul(row).ok_or(Error::Damaged)?;
    fields.take(rows)?;
    Ok(&elst[..8 + rows])
}

impl Track<'_> {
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
                        part(out, b"stsd", |out| out.put(&self.entries));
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
