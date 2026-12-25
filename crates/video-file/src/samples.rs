//! Small made-up videos for tests, with every sort of note a phone, a camera or a drone
//! leaves. The place is invented and no camera was involved: the pictures and the sound are
//! words, so these can be taken apart but not played.

use crate::parts::{Name, Put, part};

/// The place the notes name. Nothing that's kept holds these words.
pub const PLACE: &str = "Invented Cove 17";
/// The camera the notes name, and the program that wrote the file.
pub const CAMERA: &str = "Made-up Phone 9";
/// When the notes say it was made, in seconds since 1904.
pub const MADE: u32 = 0xD1CE_BA5E;
/// The colours of an HDR video: BT.2020, HLG.
pub const HDR: &[u8] = b"nclx\0\x09\0\x12\0\x09\0";
/// The brightest light in an HDR video.
pub const LIGHT: [u8; 4] = [0x03, 0xE8, 0x01, 0x90];
/// Turned a quarter to the right, as an upright phone records.
pub const TURNED: [u32; 9] = [
    0,
    0x1_0000,
    0,
    0xFFFF_0000,
    0,
    0,
    0x0438_0000,
    0,
    0x4000_0000,
];

/// How many chunks each track has, and how many samples a chunk of each kind of track.
const CHUNKS: u32 = 3;
const PICTURES: u32 = 4;
const SOUNDS: u32 = 5;

/// Pictures of which only some show: what's left of a video that was cut without encoding it
/// again. It counts 600 to a second.
#[derive(Debug, Clone, Copy)]
pub struct Trim {
    /// How many pictures in a row are so far apart. All of them make a multiple of 3.
    pub gaps: &'static [[u32; 2]],
    /// How many in a row show so much later than that.
    pub delays: &'static [[u32; 2]],
    /// The stretches that play: how long, and from where.
    pub plays: &'static [[u32; 2]],
    /// One in so many needs no other.
    pub starts: usize,
}

/// What to make.
#[derive(Debug, Clone, Copy)]
pub struct Recipe {
    /// A MOV, as iPhones make, rather than an MP4.
    pub mov: bool,
    /// The index before the pictures and sound rather than after them.
    pub index_first: bool,
    /// 64-bit places, lengths and dates.
    pub long: bool,
    /// The codec of the picture: `avc1`, `hvc1`, `av01`, or one nobody knows.
    pub codec: Name,
    /// The size the codec's settings say. The file says 1920 by 1080.
    pub coded: (u32, u32),
    /// How many tracks of sound. The second says so in its samples, and it's off.
    pub sounds: u32,
    /// Sound alone, with a title and a cover and nothing of where it was made.
    pub song: bool,
    pub trim: Option<Trim>,
}

impl Recipe {
    /// HEVC and HDR, upright, with two tracks of sound and one of places.
    pub const PHONE: Recipe = Recipe {
        mov: true,
        index_first: false,
        long: true,
        codec: *b"hvc1",
        coded: (1920, 1088),
        sounds: 2,
        song: false,
        trim: None,
    };
    /// H.264 with one track of sound.
    pub const MP4: Recipe = Recipe {
        mov: false,
        index_first: true,
        long: false,
        codec: *b"avc1",
        coded: (1920, 1088),
        sounds: 1,
        song: false,
        trim: None,
    };
    pub const SONG: Recipe = Recipe {
        song: true,
        ..Recipe::MP4
    };

    /// The video.
    pub fn video(self) -> Vec<u8> {
        let mut file = Vec::new();
        part(&mut file, b"ftyp", |out| {
            out.put(if self.mov { b"qt  " } else { b"mp42" });
            out.put(b"\0\0\0\0");
            out.put(if self.mov { b"qt  " } else { b"isom" });
        });
        if !self.song {
            part(&mut file, b"uuid", |out| out.put(PLACE.as_bytes()));
        }
        let tracks = self.tracks();
        let (data, places) = interleaved(&tracks);
        if self.index_first {
            // Its length is the same wherever the samples are.
            let length = self.index(&tracks, &places, 0).len();
            let from = file.len() + length;
            file.put(&self.index(&tracks, &places, from as u64));
            file.put(&data);
        } else {
            let from = file.len() as u64;
            file.put(&data);
            file.put(&self.index(&tracks, &places, from));
        }
        if self.song {
            return file;
        }
        // What some phones write after the end, which is no part at all.
        file.put(b"\xFF\xFF\xFF\xFFnote");
        file.put(PLACE.as_bytes());
        file
    }

    fn tracks(&self) -> Vec<Made> {
        let mut tracks = Vec::new();
        if !self.song {
            let all = |trim: Trim| trim.gaps.iter().map(|[count, _]| count).sum::<u32>();
            let in_each = self.trim.map_or(PICTURES, |trim| all(trim) / CHUNKS);
            tracks.push(Made {
                trim: self.trim,
                ..Made::new(*b"vide", "picture", in_each)
            });
        }
        for n in 0..self.sounds {
            let what = ["sound", "other sound"][n.min(1) as usize];
            let track = Made::new(*b"soun", what, SOUNDS);
            tracks.push(Made {
                on: n == 0,
                ..track
            });
        }
        if !self.song {
            tracks.push(Made::new(*b"meta", PLACE, 1));
        }
        tracks
    }

    /// The `moov`, for samples whose part begins at `from`.
    fn index(&self, tracks: &[Made], places: &[Vec<u64>], from: u64) -> Vec<u8> {
        let mut out = Vec::new();
        part(&mut out, b"moov", |out| {
            part(out, b"mvhd", |out| {
                self.dates(out);
                out.put_u32(600);
                out.put_time(self.long, 1200);
                out.put(b"\0\x01\0\0\x01\0\0\0\0\0\0\0\0\0\0\0");
                put_all(out, &[0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000]);
                out.put(&[0; 24]);
                out.put_u32(9);
            });
            for ((track, places), id) in tracks.iter().zip(places).zip(1..) {
                let begins: Vec<u64> = places.iter().map(|p| p + from).collect();
                self.track(out, track, &begins, id);
            }
            self.notes(out);
        });
        out
    }

    fn dates(&self, out: &mut Vec<u8>) {
        out.put_long(self.long, 0);
        out.put_time(self.long, MADE.into());
        out.put_time(self.long, MADE.into());
    }

    fn track(&self, out: &mut Vec<u8>, track: &Made, places: &[u64], id: u32) {
        let picture = track.role == *b"vide";
        part(out, b"trak", |out| {
            part(out, b"tkhd", |out| {
                out.put_long(self.long, if track.on { 7 } else { 6 });
                out.put_time(self.long, MADE.into());
                out.put_time(self.long, MADE.into());
                out.put_u32(id);
                out.put_u32(0);
                out.put_time(self.long, 1200);
                out.put(&[0; 12]);
                out.put(if picture { &[0; 4] } else { b"\x01\0\0\0" });
                put_all(out, &TURNED);
                put_all(out, &[1920 << 16, 1080 << 16]);
            });
            part(out, b"edts", |out| {
                part(out, b"elst", |out| {
                    // The sound begins a moment before the picture, and that's cut off.
                    let plays = match (self.trim, picture) {
                        (Some(trim), true) => trim.plays,
                        (_, true) => &[[1200, 40]],
                        (_, false) => &[[1200, 2112]],
                    };
                    out.put_long(self.long, 0);
                    out.put_u32(plays.len() as u32);
                    for [length, begins] in plays {
                        out.put_time(self.long, (*length).into());
                        out.put_time(self.long, (*begins).into());
                        out.put_u32(0x1_0000);
                    }
                });
            });
            part(out, b"tref", |out| part(out, b"cdsc", |out| out.put_u32(1)));
            part(out, b"mdia", |out| {
                part(out, b"mdhd", |out| {
                    self.dates(out);
                    out.put_u32(if picture { 600 } else { 48_000 });
                    out.put_time(self.long, 1200);
                    out.put(b"\x15\xC7\0\0");
                });
                part(out, b"hdlr", |out| {
                    out.put(b"\0\0\0\0mhlr");
                    out.put(&track.role);
                    out.put(b"appl\0\0\0\0\0\0\0\0");
                    out.put(CAMERA.as_bytes());
                });
                part(out, b"minf", |out| {
                    part(out, b"dinf", |out| {
                        part(out, b"dref", |out| {
                            out.put(b"\0\0\0\0\0\0\0\x01\0\0\0\x0Curl \0\0\0\x01");
                        });
                    });
                    part(out, b"stbl", |out| {
                        part(out, b"stsd", |out| {
                            out.put(b"\0\0\0\0\0\0\0\x01");
                            self.entry(out, track.role);
                        });
                        track.tables(out, places, self.long);
                    });
                });
            });
            self.notes(out);
        });
    }

    fn notes(&self, out: &mut Vec<u8>) {
        match self.song {
            true => part(out, b"udta", |out| {
                part(out, b"titl", |out| out.put(b"A made-up song"));
                part(out, b"covr", |out| {
                    out.put(b"\xFF\xD8\xFF\xE0");
                    out.put(&[7; 40_000]);
                });
            }),
            false => notes(out),
        }
    }

    fn entry(&self, out: &mut Vec<u8>, role: Name) {
        const BEFORE: &[u8] = b"\0\0\0\0\0\0\0\x01";
        match &role {
            b"vide" => part(out, &self.codec, |out| {
                out.put(BEFORE);
                out.put(b"\0\0\0\0appl\0\0\0\0\0\0\0\0");
                out.put(b"\x07\x80\x04\x38\0\x48\0\0\0\x48\0\0\0\0\0\0\0\x01");
                let mut name = [0; 32];
                name[0] = CAMERA.len() as u8;
                name[1..=CAMERA.len()].copy_from_slice(CAMERA.as_bytes());
                out.put(&name);
                out.put(b"\0\x18\xFF\xFF");
                match &self.codec {
                    b"hvc1" => part(out, b"hvcC", |out| {
                        out.put(&[1; 22]);
                        // Three kinds of set: two that are needed, and a note.
                        out.put(b"\x03\xA0\0\x01\0\x02\x40\x01\xA1\0\x01");
                        let set = hevc_set(self.coded.0, self.coded.1);
                        out.put_u16(set.len() as u16);
                        out.put(&set);
                        out.put(b"\x27\0\x01");
                        out.put(&[0, CAMERA.len() as u8 + 2, 0x4E, 0x01]);
                        out.put(CAMERA.as_bytes());
                        out.put(PLACE.as_bytes());
                    }),
                    b"av01" => part(out, b"av1C", |out| {
                        // The head of the sequence, and a note.
                        out.put(b"\x81\x05\x0C\0\x0A");
                        let head = av1_head(self.coded.0, self.coded.1);
                        out.put(&[head.len() as u8]);
                        out.put(&head);
                        out.put(b"\x2A");
                        out.put(&[CAMERA.len() as u8]);
                        out.put(CAMERA.as_bytes());
                    }),
                    _ => part(out, b"avcC", |out| {
                        out.put(b"\x01\x4D\0\x28\xFF\xE1");
                        let set = h264_set(self.coded.0, self.coded.1);
                        out.put_u16(set.len() as u16);
                        out.put(&set);
                        out.put(b"\x01\0\x02\x68P");
                        out.put(PLACE.as_bytes());
                    }),
                }
                part(out, b"colr", |out| out.put(HDR));
                part(out, b"clli", |out| out.put(&LIGHT));
                part(out, b"pasp", |out| out.put(b"\0\0\0\x01\0\0\0\x01"));
                part(out, b"note", |out| out.put(PLACE.as_bytes()));
            }),
            b"soun" => part(out, b"mp4a", |out| {
                out.put(BEFORE);
                out.put(if self.mov { b"\0\x01" } else { b"\0\0" });
                out.put(b"\0\0appl\0\x02\0\x10\0\0\0\0\xBB\x80\0\0");
                match self.mov {
                    true => {
                        out.put(&[0; 16]);
                        part(out, b"wave", |out| {
                            part(out, b"frma", |out| out.put(b"mp4a"));
                            part(out, b"esds", esds);
                            part(out, b"note", |out| out.put(PLACE.as_bytes()));
                        });
                    }
                    false => part(out, b"esds", esds),
                }
            }),
            _ => part(out, b"mebx", |out| {
                out.put(BEFORE);
                out.put(PLACE.as_bytes());
            }),
        }
    }
}

/// AAC's setup: a stream (3) with its decoder (4) and that one's two bytes (5).
fn esds(out: &mut Vec<u8>) {
    out.put(b"\0\0\0\0\x03\x19\0\x07\0\x04\x11\x40\x15\0\0\0\0\x01\xF4\0\0\x01\xF4\0\x05\x02\x11\x90\x06\x01\x02");
}

/// The notes a movie or a track can end with, old and new.
fn notes(out: &mut Vec<u8>) {
    part(out, b"udta", |out| {
        part(out, &[0xA9, b'x', b'y', b'z'], |out| {
            out.put(b"\0\x10\x15\xC7");
            out.put(PLACE.as_bytes());
        });
        part(out, &[0xA9, b'm', b'o', b'd'], |out| {
            out.put(CAMERA.as_bytes())
        });
    });
    part(out, b"meta", |out| {
        part(out, b"keys", |out| {
            out.put(b"com.apple.quicktime.location.ISO6709")
        });
        part(out, b"ilst", |out| out.put(PLACE.as_bytes()));
    });
}

fn put_all(out: &mut Vec<u8>, numbers: &[u32]) {
    numbers.iter().for_each(|n| out.put_u32(*n));
}

/// A track to write.
struct Made {
    role: Name,
    /// It plays unless something else is chosen.
    on: bool,
    /// Its samples, by chunks.
    chunks: Vec<Vec<Vec<u8>>>,
    trim: Option<Trim>,
}

impl Made {
    fn new(role: Name, what: &str, in_each: u32) -> Self {
        // Each of another length than those around it, so a sample at the wrong place shows.
        let sample = |n: u32| format!("[{what} {}]", "x".repeat(n as usize % 50 + 1)).into_bytes();
        let chunk = |c: u32| (0..in_each).map(|n| sample(c * in_each + n)).collect();
        Made {
            role,
            on: true,
            chunks: (0..CHUNKS).map(chunk).collect(),
            trim: None,
        }
    }

    fn tables(&self, out: &mut Vec<u8>, places: &[u64], long: bool) {
        let samples: Vec<&Vec<u8>> = self.chunks.iter().flatten().collect();
        let count = samples.len() as u32;
        let rows = |out: &mut Vec<u8>, rows: &[[u32; 2]]| {
            put_all(out, &[0, rows.len() as u32]);
            put_all(out, rows.as_flattened());
        };
        let even = [[count, 20]];
        let gaps = self.trim.map_or(&even[..], |trim| trim.gaps);
        part(out, b"stts", |out| rows(out, gaps));
        if self.role == *b"vide" {
            let usual = [[1, 40], [count - 1, 20]];
            let delays = self.trim.map_or(&usual[..], |trim| trim.delays);
            part(out, b"ctts", |out| rows(out, delays));
            let starts = (1..=count).step_by(self.trim.map_or(4, |trim| trim.starts));
            // Usually 1 and 5: 9 is one that nearly can.
            let starts: Vec<u32> = match self.trim {
                None => starts.take(2).collect(),
                Some(_) => starts.collect(),
            };
            part(out, b"stss", |out| {
                put_all(out, &[0, starts.len() as u32]);
                put_all(out, &starts);
            });
            part(out, b"stps", |out| put_all(out, &[0, 1, 9]));
            part(out, b"sdtp", |out| {
                out.put(&[0; 4]);
                out.put(&vec![0x18; count as usize]);
            });
        }
        if self.role == *b"soun" {
            part(out, b"sgpd", |out| {
                out.put(b"\x01\0\0\0roll\0\0\0\x02\0\0\0\x01\xFF\xFF");
            });
            part(out, b"sbgp", |out| {
                out.put(b"\0\0\0\0roll");
                put_all(out, &[1, count, 1]);
            });
        }
        let in_each = self.chunks[0].len() as u32;
        part(out, b"stsc", |out| put_all(out, &[0, 1, 1, in_each, 1]));
        part(out, b"stsz", |out| {
            put_all(out, &[0, 0, count]);
            samples.iter().for_each(|s| out.put_u32(s.len() as u32));
        });
        part(out, if long { b"co64" } else { b"stco" }, |out| {
            put_all(out, &[0, places.len() as u32]);
            places.iter().for_each(|p| out.put_time(long, *p));
        });
    }
}

/// The `mdat` with the chunks of all tracks in turn, notes between them, and where in it
/// each chunk begins.
fn interleaved(tracks: &[Made]) -> (Vec<u8>, Vec<Vec<u64>>) {
    let mut out = Vec::new();
    let mut places = vec![Vec::new(); tracks.len()];
    part(&mut out, b"mdat", |out| {
        for n in 0..CHUNKS as usize {
            for (track, places) in tracks.iter().zip(&mut places) {
                places.push(out.len() as u64);
                out.put(&track.chunks[n].concat());
            }
            out.put(PLACE.as_bytes());
        }
    });
    (out, places)
}

/// Bits as codecs write them, from the highest of each byte on.
#[derive(Default)]
pub struct Writer(Vec<bool>);

impl Writer {
    /// `n` in this many bits.
    pub fn put(&mut self, bits: u32, n: u32) -> &mut Self {
        self.0.extend((0..bits).rev().map(|at| n >> at & 1 == 1));
        self
    }

    /// `n` with as many zeros before it as it takes to tell how long it is.
    pub fn number(&mut self, n: u32) -> &mut Self {
        let bits = 32 - (n + 1).leading_zeros();
        self.put(bits - 1, 0).put(bits, n + 1)
    }

    /// All of it, with the bit that says it's the end, and a three wherever two zeros and a
    /// small number would come after each other.
    pub fn done(&mut self) -> Vec<u8> {
        self.put(1, 1);
        let mut out = Vec::new();
        for byte in self.bytes() {
            if out.ends_with(&[0, 0]) && byte <= 3 {
                out.push(3);
            }
            out.push(byte);
        }
        out
    }

    fn bytes(&self) -> Vec<u8> {
        let byte = |bits: &[bool]| {
            (0..8).fold(0, |sum, at| {
                sum << 1 | u8::from(bits.get(at) == Some(&true))
            })
        };
        self.0.chunks(8).map(byte).collect()
    }
}

/// H.264's settings for pictures of this size, in whole blocks of 16.
pub fn h264_set(width: u32, height: u32) -> Vec<u8> {
    let mut bits = Writer::default();
    bits.put(8, 0x67).put(8, 77).put(8, 0).put(8, 40);
    bits.number(0).number(0).number(2).number(1).put(1, 0);
    bits.number(width / 16 - 1)
        .number(height / 16 - 1)
        .put(1, 1);
    bits.put(3, 0b100);
    bits.done()
}

/// HEVC's.
pub fn hevc_set(width: u32, height: u32) -> Vec<u8> {
    let mut bits = Writer::default();
    bits.put(16, 0x4201).put(8, 1);
    // The profile and what goes with it, then the level.
    bits.put(8, 1)
        .put(32, 0x6000_0000)
        .put(32, 0x9000_0000)
        .put(16, 0);
    bits.put(8, 93);
    bits.number(0)
        .number(1)
        .number(width)
        .number(height)
        .put(1, 0);
    bits.done()
}

/// The head of an AV1 sequence.
pub fn av1_head(width: u32, height: u32) -> Vec<u8> {
    let mut bits = Writer::default();
    // Its profile, no single picture, no times, one layer, and the level with its tier.
    bits.put(3, 0)
        .put(4, 0)
        .put(5, 0)
        .put(12, 0)
        .put(5, 8)
        .put(1, 0);
    bits.put(4, 15)
        .put(4, 15)
        .put(16, width - 1)
        .put(16, height - 1);
    bits.put(1, 1);
    bits.bytes()
}
