//! The decoder in a process of its own: that it does its work there, and that it's gone
//! however it or YAPP ends. This program is all of them: started with a word, it's the
//! decoder, or a YAPP that is killed.
//!
//! On Windows the system's own decoder plays the two made-up videos as well.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{self, BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use yapp_client_core::call::{Picture, ShareFrame};
use yapp_media_livekit::videos::apart::{self, Program};
use yapp_media_livekit::videos::{Decoder, Frame, Player, Prepared, Refused, Sound, Wanted};

const VERSION: &str = "0.0.7";
const MS: fn(u64) -> Duration = Duration::from_millis;

/// Cargo tells it to this program, which isn't to pass it on.
const SURROUNDS: &str = "CARGO_PKG_NAME";

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("decoder") => {
            apart::serve(io::stdin(), io::stdout(), VERSION, &mut made_up).expect("served")
        }
        Some("crashes") => apart::serve(io::stdin(), io::stdout(), VERSION, &mut crashes).unwrap(),
        Some("hangs") => std::thread::sleep(Duration::from_secs(60)),
        #[cfg(windows)]
        Some("windows") => apart::decode(VERSION).expect("decoded"),
        Some("yapp") => be_a_yapp(),
        _ => tests(),
    }
}

fn tests() {
    let all: &[(&str, fn())] = &[
        (
            "it_decodes_in_another_process",
            it_decodes_in_another_process,
        ),
        ("a_jump_keeps_the_decoder", a_jump_keeps_the_decoder),
        ("a_crash_ends_the_video_only", a_crash_ends_the_video_only),
        ("one_that_hangs_is_killed", one_that_hangs_is_killed),
        ("it_ends_when_yapp_is_killed", it_ends_when_yapp_is_killed),
        #[cfg(windows)]
        ("windows_decodes_a_video", windows::it_decodes_a_video),
        #[cfg(windows)]
        ("windows_jumps_to_a_place", windows::it_jumps_to_a_place),
        #[cfg(windows)]
        (
            "windows_leaves_out_the_lead_in",
            windows::it_leaves_out_the_lead_in,
        ),
        #[cfg(windows)]
        ("windows_turns_it_upright", windows::it_turns_it_upright),
        #[cfg(windows)]
        ("windows_survives_damage", windows::it_survives_damage),
    ];
    // All of them, whatever becomes of one: on Windows nobody can try again at once.
    let failed: Vec<&str> = (all.iter())
        .filter_map(|(name, test)| {
            let passed = std::panic::catch_unwind(test).is_ok();
            println!("test {name} ... {}", if passed { "ok" } else { "FAILED" });
            (!passed).then_some(*name)
        })
        .collect();
    assert!(failed.is_empty(), "failed: {failed:?}");
}

/// This program, as `what`.
fn this(what: &'static str) -> Program {
    Program {
        start: Box::new(move || {
            let mut command = Command::new(std::env::current_exe()?);
            command.arg(what);
            Ok(command)
        }),
        version: VERSION,
    }
}

fn fixture(name: &str) -> PathBuf {
    (Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/videos")).join(name)
}

fn halves(what: &'static str) -> Prepared {
    let video = Prepared::new(&fixture("halves.mp4")).expect("prepared");
    video.apart(this(what))
}

/// Three grey pictures, each as bright as the process's id says, to tell them apart by.
struct MadeUp {
    next: u32,
    wanted: Wanted,
}

fn made_up(file: &[u8], wanted: Wanted) -> Result<Box<dyn Decoder>, Refused> {
    assert_eq!(&file[4..8], b"ftyp", "the whole file came over");
    assert!(std::env::var_os(SURROUNDS).is_none(), "it's told too much");
    Ok(Box::new(MadeUp { next: 0, wanted }))
}

fn crashes(_: &[u8], _: Wanted) -> Result<Box<dyn Decoder>, Refused> {
    std::process::abort()
}

impl Decoder for MadeUp {
    fn frame(&mut self) -> Result<Option<Frame>, Refused> {
        let at = MS(40) * self.next;
        self.next += 1;
        let pixels = self.wanted.width as usize * self.wanted.height as usize;
        let id = std::process::id().to_le_bytes();
        let grey = [id[0], id[1], id[2], 0];
        Ok((self.next <= 3).then(|| Frame {
            at,
            picture: ShareFrame {
                width: self.wanted.width,
                height: self.wanted.height,
                picture: Picture::Bgra(Arc::new(grey.repeat(pixels))),
            },
        }))
    }

    fn sound(&mut self) -> Result<Option<Sound>, Refused> {
        Ok(None)
    }

    fn goes_on(&self) -> bool {
        false
    }
}

fn pixels(frame: Frame) -> (Duration, Vec<u8>) {
    let Picture::Bgra(pixels) = frame.picture.picture else {
        panic!("not pixels");
    };
    (frame.at, pixels.to_vec())
}

fn all(decoder: &mut dyn Decoder) -> Vec<(Duration, Vec<u8>)> {
    std::iter::from_fn(|| decoder.frame().expect("a picture"))
        .map(pixels)
        .collect()
}

fn it_decodes_in_another_process() {
    assert!(std::env::var_os(SURROUNDS).is_some(), "run by cargo");
    let video = halves("decoder");
    let mut decoder = video.open(Duration::ZERO, Some(48_000)).expect("open");
    let frames = all(&mut *decoder);
    assert_eq!(frames.len(), 3);
    let id = |frame: &(Duration, Vec<u8>)| frame.1[..3].to_vec();
    assert_ne!(id(&frames[0]), std::process::id().to_le_bytes()[..3]);
    // Opened again for a jump it's the same one, and after that another.
    let mut again = video.open(MS(100), None).expect("open again");
    drop(decoder);
    let next = pixels(again.frame().expect("a picture").expect("one"));
    assert_eq!(id(&next), id(&frames[0]));
    drop(again);
    let mut other = video.open(Duration::ZERO, None).expect("open");
    let next = pixels(other.frame().expect("a picture").expect("one"));
    assert_ne!(id(&next), id(&frames[0]));
}

/// As a video is played: the same process goes on, and a next one is ready at once.
fn a_jump_keeps_the_decoder() {
    let video = halves("decoder");
    let open = Box::new(move |from| video.open(from, None));
    let mut player = Player::silent(open, Duration::ZERO).expect("open");
    let mut shown = || {
        player.decode_ahead().expect("decoded");
        let id = pixels(player.due(Instant::now()).expect("a picture")).1[..3].to_vec();
        player.seek(MS(100)).expect("a jump");
        id
    };
    let first = shown();
    assert_eq!(shown(), first);
    assert_eq!(shown(), first);
}

fn a_crash_ends_the_video_only() {
    let refused = halves("crashes").open(Duration::ZERO, None).err();
    assert!(matches!(refused, Some(Refused::Damaged(_))), "{refused:?}");
}

fn one_that_hangs_is_killed() {
    let since = Instant::now();
    let refused = halves("hangs").open(Duration::ZERO, None).err();
    assert!(matches!(refused, Some(Refused::Failed(_))), "{refused:?}");
    assert!(since.elapsed() < Duration::from_secs(8));
}

/// A YAPP that says which process decodes for it, and then does nothing more.
fn be_a_yapp() {
    let video = halves("decoder");
    let mut decoder = video.open(Duration::ZERO, None).expect("open");
    let (_, picture) = pixels(decoder.frame().expect("a picture").expect("one"));
    println!(
        "{}",
        u32::from_le_bytes([picture[0], picture[1], picture[2], 0])
    );
    io::stdout().flush().unwrap();
    std::thread::sleep(Duration::from_secs(60));
}

/// Not asked to end, as it is when it's closed: a crash or the task manager.
fn it_ends_when_yapp_is_killed() {
    let mut yapp = Command::new(std::env::current_exe().unwrap())
        .arg("yapp")
        .stdout(Stdio::piped())
        .spawn()
        .expect("started");
    let mut said = String::new();
    BufReader::new(yapp.stdout.take().unwrap())
        .read_line(&mut said)
        .unwrap();
    let decoder: u32 = said.trim().parse().expect("a process");
    assert!(is_there(decoder), "it decodes");
    yapp.kill().unwrap();
    yapp.wait().unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while is_there(decoder) {
        assert!(Instant::now() < until, "{decoder} is still there");
        std::thread::sleep(MS(20));
    }
}

/// Whether process `id` runs. Ids up to 2^24: macOS and Linux count no further, and
/// Windows seldom comes near.
fn is_there(id: u32) -> bool {
    let id = id.to_string();
    #[cfg(windows)]
    let (program, args) = ("tasklist", ["/NH", "/FI", &format!("PID eq {id}")]);
    #[cfg(not(windows))]
    let (program, args) = ("ps", ["-o", "pid=", "-p", &id]);
    let out = Command::new(program).args(args).output().expect("asked");
    (String::from_utf8_lossy(&out.stdout).split_whitespace()).any(|word| word == id)
}

/// Media Foundation, as GitHub's machines and everyone's Windows have it. HEVC isn't tried:
/// it needs an add-on.
#[cfg(windows)]
mod windows {
    use super::*;

    const HALF: Duration = Duration::from_millis(500);
    const RATE: u32 = 44_100;

    fn prepared(name: &str) -> Prepared {
        let video = Prepared::new(&fixture(name)).expect("prepared");
        video.apart(this("windows"))
    }

    /// Its colour at a place given in quarters: red, green and blue, each on or off.
    fn colour(
        picture: &[u8],
        (width, height): (usize, usize),
        (x, y): (usize, usize),
    ) -> [bool; 3] {
        let at = (height * y / 4 * width + width * x / 4) * 4;
        let [blue, green, red] = [picture[at], picture[at + 1], picture[at + 2]];
        [red, green, blue].map(|side| side > 128)
    }

    const RED: [bool; 3] = [true, false, false];
    const BLUE: [bool; 3] = [false, false, true];

    /// When the tone begins, counted from the beginning of the video.
    fn tone(decoder: &mut dyn Decoder) -> f64 {
        let mut all: Vec<Sound> = Vec::new();
        let end = loop {
            match decoder.sound() {
                Ok(Some(sound)) => all.push(sound),
                Ok(None) => break Ok(()),
                Err(refused) => break Err(refused),
            }
        };
        let first: Vec<_> = (all.iter().take(10))
            .map(|s| (s.at, s.samples.len() / 2))
            .collect();
        assert_eq!(end, Ok(()), "after {}, the first {first:?}", all.len());
        println!("{} stretches of sound, the first {first:?}", all.len());
        let from = all.first().expect("some sound").at;
        let left = all.iter().flat_map(|s| s.samples.iter().step_by(2));
        let begins = left.into_iter().position(|s| s.abs() > 0.02);
        from.as_secs_f64() + begins.expect("a tone") as f64 / f64::from(RATE)
    }

    pub(super) fn it_decodes_a_video() {
        let video = prepared("halves.mp4");
        let mut decoder = video.open(Duration::ZERO, Some(RATE)).expect("open");
        let frames = all(&mut *decoder);
        assert_eq!(frames.len(), 30);
        for (at, picture) in &frames {
            let is = colour(picture, (192, 128), (2, 2));
            assert_eq!(is, if *at < HALF { RED } else { BLUE }, "{at:?}");
        }
        let tone = tone(&mut *decoder);
        assert!((tone - 0.5).abs() < 0.03, "the tone begins at {tone}");
    }

    pub(super) fn it_jumps_to_a_place() {
        let video = prepared("halves.mp4");
        let from = MS(300);
        let mut decoder = video.open(from, Some(RATE)).expect("open");
        let frames = all(&mut *decoder);
        let first = frames.first().expect("a picture").0;
        assert!(first >= from && first < from + MS(40), "{first:?}");
        let tone = tone(&mut *decoder);
        assert!((tone - 0.5).abs() < 0.03, "the tone begins at {tone}");
    }

    /// Apple's encoder puts 48 ms of silence before the sound, and the file says so: twice what
    /// others do. Counted in, the sound would come late by as much.
    pub(super) fn it_leaves_out_the_lead_in() {
        let video = prepared("lead-in.mov");
        let tones = [Duration::ZERO, MS(300)].map(|from| {
            let mut decoder = video.open(from, Some(RATE)).expect("open");
            let frames = all(&mut *decoder);
            let blue = |(_, picture): &&(_, Vec<u8>)| colour(picture, (192, 128), (2, 2)) == BLUE;
            let blue = frames.iter().find(blue).expect("blue").0;
            let tone = tone(&mut *decoder);
            println!("from {from:?}: blue at {blue:?}, tone at {tone}");
            (blue, tone)
        });
        for (blue, tone) in tones {
            assert!(blue.abs_diff(HALF) < MS(20), "it turns blue at {blue:?}");
            assert!((tone - 0.5).abs() < 0.02, "the tone begins at {tone}");
        }
    }

    /// Four corners in four colours, encoded lying on its side.
    pub(super) fn it_turns_it_upright() {
        let video = prepared("corners.mov");
        assert_eq!((video.about().width, video.about().height), (128, 192));
        let mut decoder = video.open(Duration::ZERO, None).expect("open");
        let (_, picture) = pixels(decoder.frame().expect("a picture").expect("one"));
        let corners = [(1, 1), (3, 1), (1, 3), (3, 3)];
        let seen = corners.map(|at| colour(&picture, (128, 192), at));
        let green = [false, true, false];
        assert_eq!(
            seen,
            [RED, green, BLUE, [true; 3]],
            "red, green, blue, white"
        );
    }

    /// Its pictures are damaged and its index isn't.
    pub(super) fn it_survives_damage() {
        let good = std::fs::read(fixture("halves.mp4")).unwrap();
        let data = good.windows(4).position(|w| w == b"mdat").unwrap() + 4;
        let end = good.windows(4).rposition(|w| w == b"moov").unwrap() - 4;
        let end = if end > data { end } else { good.len() };
        let mut bytes = good;
        bytes[data..end].iter_mut().for_each(|b| *b ^= 0x5A);
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(&bytes).unwrap();
        let video = Prepared::new(file.path()).expect("prepared");
        let video = video.apart(this("windows"));
        let Ok(mut decoder) = video.open(Duration::ZERO, None) else {
            return;
        };
        while let Ok(Some(_)) = decoder.frame() {}
    }
}
