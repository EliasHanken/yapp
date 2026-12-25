//! A video written again plays as it did, and says nothing of where, when and with what it
//! was made.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::io::{Cursor, Read, Seek, SeekFrom};
use std::time::Duration;

use support::{at, cleaned, holds, number, role, samples, tracks};
use yapp_video_file::samples::{CAMERA, HDR, LIGHT, MADE, PLACE, Recipe, TURNED, Trim};
use yapp_video_file::{Codec, Cut, Cuts, Error, Kind, Sound, Turn, Video};

fn recipes() -> Vec<Recipe> {
    let mut all = Vec::new();
    for recipe in [Recipe::PHONE, Recipe::MP4] {
        for (index_first, long) in [(true, true), (true, false), (false, true), (false, false)] {
            all.push(Recipe {
                index_first,
                long,
                ..recipe
            });
        }
    }
    let codec = *b"av01";
    all.push(Recipe {
        codec,
        ..Recipe::MP4
    });
    all
}

#[test]
fn every_note_goes() {
    for recipe in recipes() {
        let video = recipe.video();
        assert_eq!(Kind::of(&video), Some(Kind::Mp4));
        let clean = cleaned(&video).unwrap();
        for (what, words) in [
            ("place", PLACE.as_bytes()),
            ("camera", CAMERA.as_bytes()),
            ("date", &MADE.to_be_bytes()),
            ("maker", b"appl"),
            ("list of notes", b"com.apple"),
        ] {
            assert!(holds(&video, words), "{recipe:?} has its {what}");
            assert!(!holds(&clean, words), "{recipe:?} kept its {what}");
        }
    }
}

#[test]
fn pictures_and_sound_stay_byte_for_byte() {
    for recipe in recipes() {
        let video = recipe.video();
        let clean = cleaned(&video).unwrap();
        let (before, after) = (tracks(&video), tracks(&clean));
        assert_eq!(after.len(), 2, "one picture and one sound");
        for (before, after) in before.iter().zip(&after) {
            assert_eq!(role(before), role(after));
            let is = samples(&clean, after);
            assert_eq!(samples(&video, before), is, "{recipe:?}");
            assert!(is.len() >= 12);
        }
    }
}

#[test]
fn nothing_else_of_the_old_file_is_kept() {
    let clean = cleaned(&Recipe::PHONE.video()).unwrap();
    let kept: usize = (tracks(&clean).iter())
        .flat_map(|t| samples(&clean, t))
        .map(<[u8]>::len)
        .sum();
    assert_eq!(at(&clean, "mdat").unwrap().len(), kept);
    assert!(!holds(&clean, b"other sound"), "only the first sound");
    let names: Vec<_> = support::parts(&clean).iter().map(|(n, _)| *n).collect();
    assert_eq!(names, [*b"ftyp", *b"moov", *b"mdat"]);
}

/// Which way up, HDR, and when each sample is due: the parts that say so are the same.
#[test]
fn it_looks_and_plays_as_before() {
    for recipe in recipes() {
        let video = recipe.video();
        let clean = cleaned(&video).unwrap();
        for (before, after) in tracks(&video).iter().zip(tracks(&clean)) {
            for table in [
                "stts", "ctts", "stss", "stps", "sdtp", "stsc", "stsz", "sgpd", "sbgp",
            ] {
                let path = format!("mdia/minf/stbl/{table}");
                assert_eq!(at(before, &path), at(after, &path), "{table}");
            }
            assert_eq!(at(before, "edts/elst"), at(after, "edts/elst"));
            assert!(at(after, "edts/elst").is_some());
            let turned: Vec<u8> = TURNED.iter().flat_map(|n| n.to_be_bytes()).collect();
            assert!(holds(at(after, "tkhd").unwrap(), &turned));
        }
        assert!(at(tracks(&clean)[1], "mdia/minf/stbl/sbgp").is_some());
        let picture = at(tracks(&clean)[0], "mdia/minf/stbl/stsd").unwrap();
        assert!(holds(picture, HDR) && holds(picture, &LIGHT));
        assert_eq!(number(at(&clean, "moov/mvhd").unwrap(), 12), 600);
    }
}

/// 1920 by 1080 and turned a quarter; the edit list plays 1200 parts of which the movie has
/// 600 in a second.
#[test]
fn it_says_what_it_is() {
    for recipe in recipes() {
        let about = Video::read(&mut Cursor::new(recipe.video()))
            .unwrap()
            .about();
        assert_eq!((about.width, about.height), (1080, 1920));
        assert_eq!(about.length, Duration::from_secs(2));
        assert_eq!((about.pictures, about.sound), (12, Sound::Plain));
        assert_eq!(about.codec == Codec::Hevc, recipe.codec == *b"hvc1");
        assert!(about.plays());
    }
}

#[test]
fn cleaning_twice_changes_nothing_more() {
    for recipe in recipes() {
        let once = cleaned(&recipe.video()).unwrap();
        assert_eq!(cleaned(&once).unwrap(), once, "{recipe:?}");
    }
}

#[test]
fn a_video_without_sound_stays_silent() {
    let recipe = Recipe {
        sounds: 0,
        ..Recipe::MP4
    };
    assert_eq!(tracks(&cleaned(&recipe.video()).unwrap()).len(), 1);
}

#[test]
fn what_is_not_known_is_refused() {
    let recipe = Recipe {
        codec: *b"apcn",
        ..Recipe::MP4
    };
    assert_eq!(cleaned(&recipe.video()), Err(Error::OtherKind));

    // Every sound of a kind that isn't known: it isn't sent mute.
    let video = Recipe::MP4.video();
    assert_eq!(
        cleaned(&changed(&video, b"mp4a", b"enca")),
        Err(Error::OtherKind)
    );
    // In pieces.
    let whole = &video[..video.len() - 8 - PLACE.len()];
    let pieces = [whole, b"\0\0\0\x08moof"].concat();
    assert_eq!(cleaned(&pieces), Err(Error::OtherKind));
}

/// The pictures are in another file, or at an address: opening it could tell who opens it.
#[test]
fn a_video_that_points_elsewhere_is_refused() {
    let video = Recipe::MP4.video();
    let elsewhere = changed(&video, b"url \0\0\0\x01", b"url \0\0\0\0");
    assert_eq!(cleaned(&elsewhere), Err(Error::OtherKind));
}

/// The song's title and cover are meant to be seen. A place isn't, nor what another track
/// may hold.
#[test]
fn sound_alone_is_no_video_unless_it_carries_more() {
    let song = Recipe::SONG.video();
    assert_eq!(cleaned(&song), Err(Error::NotAVideo));
    // They have the letters of a place's name in them, and name none.
    for title in [b"Velocity, slow", b"\0\0\0\0Velocity 1"] {
        let fast = changed(&song, b"A made-up song", title);
        assert_eq!(cleaned(&fast), Err(Error::NotAVideo), "{title:?}");
    }
    for (what, more) in [
        ("a place", changed(&song, b"titl", b"loci")),
        ("its place", changed(&song, b"titl", b"\xA9xyz")),
        (
            "a list of notes",
            [&song[..], b"\0\0\0\x0Cuuidnote"].concat(),
        ),
        (
            "a track of words",
            changed(&Recipe::MP4.video(), b"vide", b"text"),
        ),
    ] {
        assert_eq!(cleaned(&more), Err(Error::OtherKind), "{what}");
    }
}

/// `video` with track `n` on or off, and in this group of tracks that stand in for each
/// other. It's an [`Recipe::long`] one or not.
fn switched(video: &[u8], long: bool, n: usize, on: bool, group: u8) -> Vec<u8> {
    let heads = video.windows(4).enumerate().filter(|(_, w)| w == b"tkhd");
    let head = heads.map(|(at, _)| at + 4).nth(n).unwrap();
    let mut out = video.to_vec();
    out[head + 3] = if on { 7 } else { 6 };
    out[head + if long { 47 } else { 35 }] = group;
    out
}

/// Whoever sends a video in which the sound is off doesn't hear it, and isn't to send it.
#[test]
fn what_is_off_stays_behind() {
    let video = Recipe::MP4.video();
    let silent = cleaned(&switched(&video, false, 1, false, 0)).unwrap();
    assert_eq!(tracks(&silent).len(), 1);
    assert!(!holds(&silent, b"[sound x]"));
    let dark = switched(&video, false, 0, false, 0);
    assert_eq!(cleaned(&dark), Err(Error::OtherKind), "nothing to see");

    // The one that's on is of an unknown kind: the other doesn't take its place.
    let mut phone = Recipe::PHONE.video();
    let codec = phone.windows(4).position(|w| w == b"mp4a").unwrap();
    phone[codec..codec + 4].copy_from_slice(b"lpcm");
    assert_eq!(cleaned(&phone), Err(Error::OtherKind));
}

/// Players play both, such as a game and who plays it: neither is dropped unsaid.
#[test]
fn two_sounds_that_are_both_on_are_not_chosen_between() {
    let phone = Recipe::PHONE.video();
    let both = switched(&phone, true, 2, true, 0);
    assert_eq!(cleaned(&both), Err(Error::OtherKind));
    // Two languages, of which one plays.
    let either = switched(&switched(&phone, true, 1, true, 1), true, 2, true, 1);
    let clean = cleaned(&either).unwrap();
    assert!(holds(&clean, b"[sound x]") && !holds(&clean, b"[other sound x]"));
}

#[test]
fn a_movie_without_a_clock_is_damaged() {
    let mut video = Recipe::MP4.video();
    let clock = video.windows(4).position(|w| w == b"mvhd").unwrap() + 16;
    assert_eq!(number(&video, clock), 600);
    video[clock..clock + 4].fill(0);
    assert_eq!(cleaned(&video), Err(Error::Damaged));
}

/// A small file whose tables point many times at the same bytes would come out huge.
#[test]
fn bytes_used_twice_are_refused() {
    let mut video = Recipe::MP4.video();
    let place = video.windows(4).position(|w| w == b"stco").unwrap() + 12;
    let first: [u8; 4] = video[place..place + 4].try_into().unwrap();
    video[place + 4..place + 8].copy_from_slice(&first);
    assert_eq!(cleaned(&video), Err(Error::Damaged));
}

/// Its first pictures are said to be where a note is, and its last to reach past the part
/// they're in: that would send what's there as pictures.
#[test]
fn pictures_said_to_be_among_the_notes_are_refused() {
    let video = Recipe::MP4.video();
    let note = video.windows(4).position(|w| w == b"uuid").unwrap() + 4;
    let mut moved = video.clone();
    let place = video.windows(4).position(|w| w == b"stco").unwrap() + 12;
    moved[place..place + 4].copy_from_slice(&(note as u32).to_be_bytes());
    assert_eq!(cleaned(&moved), Err(Error::Damaged));

    // The sound is the last in there: a longer last one ends after the end.
    let mut longer = video.clone();
    let sizes = video.windows(4).rposition(|w| w == b"stsz").unwrap();
    let sizes = video[..sizes]
        .windows(4)
        .rposition(|w| w == b"stsz")
        .unwrap();
    let last = sizes + 16 + 4 * (number(&video, sizes + 12) as usize - 1);
    longer[last..last + 4].copy_from_slice(&200_u32.to_be_bytes());
    assert_eq!(cleaned(&longer), Err(Error::Damaged));
}

/// `bytes` with every `old` as `new`.
fn changed(bytes: &[u8], old: &[u8], new: &[u8]) -> Vec<u8> {
    let mut out = bytes.to_vec();
    let mut n = 0;
    while n + old.len() <= out.len() {
        if out[n..].starts_with(old) {
            out[n..n + old.len()].copy_from_slice(new);
        }
        n += 1;
    }
    out
}

/// A file with a hole: `head`, zeros up to `tail`, and `tail`. Nothing so large is in
/// memory or on the disk.
struct Holed {
    head: Vec<u8>,
    from: u64,
    tail: Vec<u8>,
    at: u64,
}

impl Read for Holed {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let mut read = 0;
        for byte in out.iter_mut() {
            let at = self.at + read as u64;
            *byte = match (self.head.get(at as usize), at.checked_sub(self.from)) {
                (Some(byte), _) => *byte,
                (None, None) => 0,
                (None, Some(at)) => match self.tail.get(at as usize) {
                    Some(byte) => *byte,
                    None => break,
                },
            };
            read += 1;
        }
        self.at += read as u64;
        Ok(read)
    }
}

impl Seek for Holed {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.at = match to {
            SeekFrom::Start(at) => at,
            SeekFrom::End(_) => self.from + self.tail.len() as u64,
            SeekFrom::Current(by) => self.at.saturating_add_signed(by),
        };
        Ok(self.at)
    }
}

/// Over 4 GB of something between the beginning and the samples: every place is past what
/// 32 bits can say, and in the new file it isn't.
#[test]
fn places_past_4_gb_are_read() {
    let hole = 5 << 30;
    let recipe = Recipe {
        index_first: false,
        long: true,
        ..Recipe::MP4
    };
    let video = recipe.video();
    let here = video.windows(4).position(|w| w == b"mdat").unwrap() - 4;
    let (head, tail) = video.split_at(here);
    let mut head = head.to_vec();
    head.extend_from_slice(b"\0\0\0\x01free");
    head.extend_from_slice(&u64::to_be_bytes(hole));
    let mut tail = tail.to_vec();
    let mut n = 0;
    while let Some(next) = tail[n..].windows(4).position(|w| w == b"co64") {
        n += next + 4;
        for place in 0..number(&tail, n + 4) as usize {
            let at = n + 8 + 8 * place;
            let old = u64::from_be_bytes(tail[at..at + 8].try_into().unwrap());
            tail[at..at + 8].copy_from_slice(&(old + hole).to_be_bytes());
        }
    }
    let from = here as u64 + hole;
    let mut file = Holed {
        head,
        from,
        tail,
        at: 0,
    };
    let read = Video::read(&mut file).unwrap();
    let mut clean = Vec::new();
    read.write(&mut file, &mut clean).unwrap();
    assert_eq!(clean, cleaned(&video).unwrap());
}

/// The other way round: samples so long that places in the new file need 64 bits.
#[test]
fn a_new_file_past_4_gb_says_so() {
    let silent = Recipe {
        sounds: 0,
        ..Recipe::MP4
    };
    // One sample of 3 GB in each of two chunks, from a file that's mostly a hole.
    let long: u32 = 3 << 30;
    let mut video = silent.video();
    for (name, numbers) in [
        (b"stts", &[0, 1, 2, 20][..]),
        (b"ctts", &[0, 1, 2, 20]),
        (b"stss", &[0, 1, 1]),
        (b"stps", &[0, 0]),
        (b"stsc", &[0, 1, 1, 1, 1]),
        (b"stsz", &[0, long, 2]),
        (b"stco", &[0, 2, 10_000, long + 10_000]),
    ] {
        let at = video.windows(4).position(|w| w == name).unwrap() + 4;
        for (n, number) in numbers.iter().enumerate() {
            let at = at + 4 * n;
            video[at..at + 4].copy_from_slice(&u32::to_be_bytes(*number));
        }
    }
    // It goes on to the end.
    let data = video.windows(4).position(|w| w == b"mdat").unwrap();
    video[data - 4..data].fill(0);
    let mut file = Holed {
        head: video,
        from: 7 << 30,
        tail: Vec::new(),
        at: 0,
    };
    let read = Video::read(&mut file).unwrap();
    assert!(read.length() > 6 << 30);
    let mut head = vec![0; (read.length() - (6 << 30)) as usize];
    let mut out = OnlyHead(&mut head, 0);
    // The copy of 6 GB is not made: the writer stops once it has the head.
    assert!(matches!(
        read.write(&mut file, &mut out),
        Err(Error::File(_))
    ));
    let places = at(tracks(&head)[0], "mdia/minf/stbl/co64").unwrap();
    let place = |n: usize| u64::from_be_bytes(places[8 + 8 * n..16 + 8 * n].try_into().unwrap());
    assert_eq!(place(0), head.len() as u64);
    assert_eq!(place(1), head.len() as u64 + u64::from(long));
    assert!(holds(&head[head.len() - 16..], b"\0\0\0\x01mdat"));
}

/// Takes what fits, then says it's full.
struct OnlyHead<'a>(&'a mut Vec<u8>, usize);

impl std::io::Write for OnlyHead<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let Some(room) = self.0.get_mut(self.1..self.1 + bytes.len()) else {
            return Err(std::io::ErrorKind::StorageFull.into());
        };
        room.copy_from_slice(bytes);
        self.1 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_file_that_became_shorter_since_is_noticed() {
    let video = Recipe::MP4.video();
    let read = Video::read(&mut Cursor::new(&video)).unwrap();
    let cut = &video[..video.len() - 200];
    let written = read.write(&mut Cursor::new(cut), &mut Vec::new());
    assert_eq!(written, Err(Error::Damaged));
}

/// The track says 1920 by 1080, and would be taken at its word.
#[test]
fn pictures_of_another_size_than_the_file_says_dont_play() {
    let about = |bytes: &[u8]| {
        let video = Video::read(&mut Cursor::new(bytes));
        video.expect("a video").about()
    };
    for codec in [*b"avc1", *b"hvc1", *b"av01"] {
        let good = Recipe {
            codec,
            ..Recipe::MP4
        };
        assert_eq!(about(&good.video()).coded, Some((1920, 1088)));
        let huge = Recipe {
            coded: (16_384, 16_384),
            ..good
        };
        assert!(!about(&huge.video()).plays(), "{codec:?}");
    }
    let good = Recipe::MP4.video();
    // A hundred by a hundred, and a hundred times as large.
    let small = changed(
        &good,
        &[[7, 0x80, 0, 0], [4, 0x38, 0, 0]].concat(),
        &[[0, 100, 0, 0], [0, 100, 0, 0]].concat(),
    );
    let turned = [0, 1, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0, 0];
    let enlarged = changed(
        &good,
        &turned,
        &[0, 100, 0, 0, 0, 0, 0, 0, 0xFF, 0x9C, 0, 0],
    );
    for bytes in [small, enlarged] {
        assert_ne!(bytes, good);
        assert!(!about(&bytes).plays());
    }
}

/// The last picture due in weeks: whoever waits for it keeps the microphone off till then.
#[test]
fn a_picture_that_comes_absurdly_late_is_refused() {
    let good = Recipe::MP4.video();
    let table = good.windows(4).position(|w| w == b"ctts").unwrap() + 12;
    for (late, ok) in [(600, true), (0x7FFF_FFFF, false), (0x8000_0000_u32, false)] {
        let mut video = good.clone();
        video[table + 4..table + 8].copy_from_slice(&late.to_be_bytes());
        let read = Video::read(&mut Cursor::new(video)).map(|_| ());
        assert_eq!(
            read,
            if ok { Ok(()) } else { Err(Error::Damaged) },
            "{late}"
        );
    }
}

/// These may change their size in between their pictures: nobody read it beforehand.
#[test]
fn a_size_left_to_the_pictures_doesnt_play() {
    let about = |bytes: &[u8]| {
        let video = Video::read(&mut Cursor::new(bytes));
        video.expect("a video").about()
    };
    for (stated, left) in [(*b"avc1", b"avc3"), (*b"hvc1", b"hev1")] {
        let video = Recipe {
            codec: stated,
            ..Recipe::MP4
        }
        .video();
        assert!(about(&video).plays());
        let video = changed(&video, &stated, left);
        assert_eq!(about(&video).coded, None);
        assert!(!about(&video).plays(), "{left:?}");
    }
}

/// Without a size of its own it's shown at its codec's, and the new file says so: a system
/// that takes 0 at its word draws nothing, or worse.
#[test]
fn a_size_that_isnt_said_is_written_down() {
    let good = Recipe::MP4.video();
    let sides = [[7, 0x80, 0, 0], [4, 0x38, 0, 0]];
    // The picture's: its track is the first.
    let at = good.windows(8).position(|w| w == sides.concat()).unwrap();
    for said in [
        [[0; 4], [0; 4]],
        [[0; 4], sides[1]],
        [sides[0], [0; 4]],
        // Half a pixel.
        [[0, 0, 0x80, 0], sides[1]],
    ] {
        let mut video = good.clone();
        video[at..at + 8].copy_from_slice(&said.concat());
        assert_eq!(cleaned(&video), cleaned(&good), "{said:?}");
    }
}

/// Not every system's decoder copes with a stretch that's sped up, or that stands still.
#[test]
fn another_speed_doesnt_play() {
    let plays = |bytes: &[u8]| {
        let video = Video::read(&mut Cursor::new(bytes)).expect("a video");
        assert_eq!(video.about().plays(), video.about().own_speed);
        video.about().own_speed
    };
    for good in [Recipe::MP4.video(), Recipe::PHONE.video()] {
        assert!(plays(&good));
        // The end of each track's one edit. The third track is one nobody plays.
        let starts = good.windows(4).enumerate().filter(|(_, w)| *w == b"elst");
        let ends = starts.map(|(at, _)| {
            let long = u32::from_be_bytes(*good[at - 4..].first_chunk().unwrap());
            at - 4 + long as usize
        });
        let ends: Vec<usize> = ends.take(2).collect();
        assert_eq!(ends.len(), 2);
        for end in ends {
            // Still, a little faster, half, double, and backwards.
            for speed in [0, 0x1_0001, 0x8000, 0x2_0000, 0xFFFF_0000_u32] {
                let mut video = good.clone();
                video[end - 4..end].copy_from_slice(&speed.to_be_bytes());
                assert!(!plays(&video), "{speed:#x} up to {end}");
            }
        }
    }
}

/// Phones' clocks are uneven: what they call 60 a second is a hair more or less.
#[test]
fn a_little_over_60_a_second_plays() {
    let plays = |gaps, delays| {
        let recipe = Recipe {
            sounds: 0,
            trim: Some(Trim {
                gaps,
                delays,
                plays: &[[36_000, 0]],
                starts: 60,
            }),
            ..Recipe::MP4
        };
        let video = Video::read(&mut Cursor::new(recipe.video()));
        let about = video.expect("a video").about();
        assert_eq!(
            (about.length, about.left_over),
            (Duration::from_secs(60), 0)
        );
        about.plays()
    };
    assert!(
        plays(&[[3_492, 10], [120, 9]], &[[3_612, 0]]),
        "60.2 a second"
    );
    assert!(
        !plays(&[[360, 10], [3_600, 9]], &[[3_960, 0]]),
        "66 a second"
    );
}

/// Cut without being encoded again, as phones do it: all of the pictures are still in there.
/// Those that don't show have had their own time.
#[test]
fn a_trimmed_video_plays() {
    // A minute with 60 pictures a second, of which six seconds from the middle are left.
    const TENTH: Trim = Trim {
        gaps: &[[3_600, 10]],
        delays: &[[3_600, 20]],
        plays: &[[3_600, 18_020]],
        starts: 250,
    };
    let about = |trim: Trim| {
        let recipe = Recipe {
            trim: Some(trim),
            // Only the pictures' length counts then.
            sounds: 0,
            ..Recipe::MP4
        };
        let video = Video::read(&mut Cursor::new(recipe.video()));
        video.expect("a video").about()
    };
    let a_second_less = Trim {
        gaps: &[[660, 10]],
        delays: &[[660, 20]],
        plays: &[[6_000, 620]],
        ..TENTH
    };
    let uneven = Trim {
        gaps: &[[1_200, 10], [600, 8], [600, 12], [1_200, 10]],
        plays: &[[3_600, 24_020]],
        ..TENTH
    };
    let after_a_moment = Trim {
        plays: &[[60, u32::MAX], [3_600, 18_020]],
        ..TENTH
    };
    let seldom_afresh = Trim {
        starts: 1_200,
        ..TENTH
    };
    for (what, trim, shown) in [
        ("a second less", a_second_less, 600),
        ("a tenth", TENTH, 360),
        ("by an uneven clock", uneven, 360),
        ("after a moment of nothing", after_a_moment, 360),
        ("ten seconds to decode before it", seldom_afresh, 360),
    ] {
        let about = about(trim);
        let all: u32 = trim.gaps.iter().map(|[count, _]| count).sum();
        assert_eq!(
            (about.pictures, about.left_over),
            (all, all - shown),
            "{what}"
        );
        assert!(about.plays(), "{what}");
    }

    // They say that they're one, and aren't.
    let in_no_time = Trim {
        gaps: &[[3_597, 0], [3, 12_000]],
        plays: &[[3_600, 12_020]],
        ..TENTH
    };
    let in_one_second = Trim {
        gaps: &[[1_200, 20], [600, 1], [1_800, 20]],
        plays: &[[3_600, 30_020]],
        ..TENTH
    };
    let twice_as_many = Trim {
        gaps: &[[3_600, 5]],
        plays: &[[3_600, 9_020]],
        ..TENTH
    };
    let all_at_once = Trim {
        delays: &[
            [360, 32_400],
            [360, 28_800],
            [360, 25_200],
            [360, 21_600],
            [360, 18_000],
            [360, 14_400],
            [360, 10_800],
            [360, 7_200],
            [360, 3_600],
            [360, 0],
        ],
        plays: &[[3_600, 32_400]],
        ..TENTH
    };
    let over_ten_minutes = Trim {
        gaps: &[[37_803, 10]],
        delays: &[[37_803, 20]],
        ..TENTH
    };
    let nothing = Trim {
        plays: &[[3_600, 360_000]],
        ..TENTH
    };
    let in_two = Trim {
        plays: &[[1_800, 20], [1_800, 18_020]],
        ..TENTH
    };
    let never_afresh = Trim {
        starts: 3_600,
        ..TENTH
    };
    for (what, trim) in [
        ("no time between most", in_no_time),
        ("ten times too many in one second", in_one_second),
        ("120 a second", twice_as_many),
        ("all of them in what shows", all_at_once),
        ("more than the longest video has", over_ten_minutes),
        ("nothing shows", nothing),
        ("in two parts", in_two),
        ("half a minute to decode before it", never_afresh),
    ] {
        assert!(!about(trim).plays(), "{what}");
    }
}

/// For a player that would turn them, or not, and doesn't say which: it isn't told.
#[test]
fn pictures_can_be_left_as_they_are_encoded() {
    let good = Recipe::MP4.video();
    let mut file = Cursor::new(&good);
    let (video, turn) = Video::read_unturned(&mut file).unwrap();
    let upright = Turn {
        on_its_side: true,
        right_to_left: true,
        upside_down: false,
    };
    assert_eq!(turn, upright, "a phone held upright");
    assert_eq!((video.about().width, video.about().height), (1080, 1920));
    let mut written = Vec::new();
    video.write(&mut file, &mut written).unwrap();
    let (again, turn) = Video::read_unturned(&mut Cursor::new(&written)).unwrap();
    assert_eq!(turn, Turn::default());
    let about = again.about();
    assert_eq!(
        (about.width, about.height, about.plays()),
        (1920, 1080, true)
    );
}

/// For a player that may go by its edit list or not: it's told of none, and all is in there.
#[test]
fn what_is_cut_off_can_be_left_in() {
    let good = Recipe::MP4.video();
    let plain = |bytes: &[u8]| {
        let mut file = Cursor::new(bytes);
        let (video, _, cuts) = Video::read_plain(&mut file).expect("a video");
        let mut written = Vec::new();
        video.write(&mut file, &mut written).expect("written");
        (written, cuts)
    };
    let (written, cuts) = plain(&good);
    let cuts = cuts.expect("one stretch");
    // 40 of 600 a second, and 2,112 of 48,000; both for 1,200 of the movie's 600.
    let length = Some(Duration::from_secs(2));
    let begins = |nanos| Cut {
        begins: Duration::from_nanos(nanos),
        after: Duration::ZERO,
        length,
    };
    assert_eq!(cuts.pictures, begins(66_666_666));
    assert_eq!(cuts.sound, begins(44_000_000));
    assert!(!written.windows(4).any(|w| w == b"edts"));
    assert_eq!(plain(&written).1, Some(Cuts::default()));
    // The same pictures and sound, whatever is said of them.
    let ends = |bytes: &[u8]| bytes[bytes.len() - 64..].to_vec();
    let mut usual = Vec::new();
    let mut file = Cursor::new(&good);
    let video = Video::read(&mut file).expect("a video");
    video.write(&mut file, &mut usual).expect("written");
    assert_eq!(ends(&written), ends(&usual));
}

/// What decodes it may do that in the app itself: only the usual reaches it.
#[test]
fn unusual_sound_doesnt_play() {
    let sound = |bytes: &[u8]| {
        let about = Video::read(&mut Cursor::new(bytes))
            .expect("a video")
            .about();
        assert_eq!(about.plays(), about.sound != Sound::Other);
        about.sound
    };
    for good in [Recipe::MP4.video(), Recipe::PHONE.video()] {
        assert_eq!(sound(&good), Sound::Plain);
        // AAC's own setup: two bytes for 48 kHz and two channels.
        let setup = |to: &[u8]| changed(&good, b"\x05\x02\x11\x90", to);
        for other in [
            // Another kind, channels said in its first samples, more than there are.
            &b"\x05\x02\x09\x90"[..],
            b"\x05\x02\x11\x80",
            b"\x05\x02\x11\xD8",
        ] {
            assert_eq!(sound(&setup(other)), Sound::Other, "{other:x?}");
        }
        // MP3, called AAC; and more channels than it has.
        let mp3 = changed(&good, b"\x04\x11\x40\x15", b"\x04\x11\x6B\x15");
        assert_eq!(sound(&mp3), Sound::Other);
        let many = changed(
            &good,
            b"\0\x02\0\x10\0\0\0\0\xBB\x80",
            b"\0\xFF\0\x10\0\0\0\0\xBB\x80",
        );
        assert_eq!(sound(&many), Sound::Other);
    }
}
