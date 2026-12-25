//! Both sides over pipes, in one process: what each makes of the other's lies. That the
//! decoder ends with its process is in tests/videos_apart.rs.

use std::io::{PipeReader, PipeWriter, pipe};
use std::time::Instant;

use yapp_client_core::call::{Picture, ShareFrame};
use yapp_video_file::{Cut, Cuts, Turn};

use super::*;

const MS: fn(u64) -> Duration = Duration::from_millis;

const VERSION: &str = "0.0.7";

const WANTED: Wanted = Wanted {
    from: Duration::ZERO,
    width: 4,
    height: 2,
    rate: Some(48_000),
};

/// Says when it's ended.
struct Ends(Sender<()>);

impl Runs for Ends {}

impl Drop for Ends {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

/// A decoder that does what `child` does with its two pipes, and what hears of its end.
fn process(
    child: impl FnOnce(PipeReader, PipeWriter) + Send + 'static,
) -> (Process, mpsc::Receiver<()>) {
    let (its_from, to) = pipe().expect("a pipe");
    let (from, its_to) = pipe().expect("a pipe");
    std::thread::spawn(move || child(its_from, its_to));
    let (ends, ended) = mpsc::channel();
    let process = Process::over(to, from, Box::new(Ends(ends))).expect("a thread");
    (process, ended)
}

/// Nothing more is to be started.
fn it_runs() -> Program {
    Program {
        start: Box::new(|| Err(io::Error::other("it's running"))),
        version: VERSION,
    }
}

/// Two parts with something left out between them. That will be so the next time too, so it's
/// not called a failure, which can be tried again.
#[test]
fn one_joined_from_parts_cant_play_here() {
    use yapp_video_file::samples::{Recipe, Trim};
    let video = Recipe {
        trim: Some(Trim {
            gaps: &[[12, 100]],
            delays: &[[12, 0]],
            plays: &[[300, 0], [300, 600]],
            starts: 1,
        }),
        ..Recipe::MP4
    };
    let file = tempfile::NamedTempFile::new().expect("a file");
    std::fs::write(file.path(), video.video()).expect("written");
    let refused = crate::videos::Prepared::apart(file.path(), it_runs()).err();
    assert!(matches!(refused, Some(Refused::Here(_))), "{refused:?}");
}

/// What it has open, once it's asked for it.
fn opened(process: Process) -> Remote {
    let kept = Kept::new(it_runs(), Changes::default());
    *kept.state() = State {
        process: Some(process),
        opened: 1,
    };
    Remote {
        kept: Arc::new(kept),
        opened: 1,
        wanted: WANTED,
        pictures_from: Duration::ZERO,
        sound_after: None,
    }
}

/// Asked for anything, it says `answer` and nothing after it.
fn answers(answer: Vec<u8>) -> (Remote, mpsc::Receiver<()>) {
    let (process, ended) = process(move |mut from, mut to| {
        let mut asked = [0];
        let _ = from.read_exact(&mut asked);
        let _ = to.write_all(&answer);
    });
    (opened(process), ended)
}

fn picture(at: u64, pixels: &[u8]) -> Vec<u8> {
    [&b"f"[..], &at.to_le_bytes(), pixels].concat()
}

fn stretch(at: u64, count: u32, samples: &[f32]) -> Vec<u8> {
    let bytes = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    [
        b"s".to_vec(),
        at.to_le_bytes().into(),
        count.to_le_bytes().into(),
        bytes,
    ]
    .concat()
}

#[test]
fn a_picture_and_sound_come_as_they_were_sent() {
    let (mut remote, _ended) = answers(picture(1_500, &[7; 32]));
    let frame = remote.frame().expect("a picture").expect("one");
    assert_eq!(frame.at, Duration::from_micros(1_500));
    assert_eq!((frame.picture.width, frame.picture.height), (4, 2));
    let Picture::Bgra(pixels) = frame.picture.picture else {
        panic!("no pixels");
    };
    assert_eq!(
        pixels[..],
        [7, 7, 7, 255].repeat(8),
        "nothing shows through it"
    );

    let (mut remote, _ended) = answers(stretch(20_000, 4, &[0.5, f32::NAN, 9.0, -9.0]));
    let sound = remote.sound().expect("sound").expect("some");
    assert_eq!(sound.at, MS(20));
    assert_eq!(
        sound.samples,
        [0.5, 0.0, 1.0, -1.0],
        "never louder than loud"
    );
}

/// Whatever it says makes no sense, it's ended, and its video with it.
#[test]
fn a_decoder_that_lies_is_ended() {
    let too_late = 11 * 60 * 1_000_000;
    let pictures = [
        ("nothing", Vec::new()),
        ("no answer there is", b"?".to_vec()),
        ("too few pixels", picture(0, &[7; 31])),
        ("a time that never comes", picture(u64::MAX, &[7; 32])),
        ("a time after any video", picture(too_late, &[7; 32])),
        ("sound", stretch(0, 2, &[0.0; 2])),
        ("a reason that breaks off", b"d\xFFno".to_vec()),
    ];
    for (what, answer) in pictures {
        let (mut remote, ended) = answers(answer);
        let refused = remote.frame().map(|frame| frame.is_some());
        assert!(matches!(refused, Err(Refused::Damaged(_))), "{what}");
        assert_eq!(ended.try_recv(), Ok(()), "{what}: ended");
        // Nobody asks it again.
        assert!(remote.frame().is_err() && remote.sound().is_err());
    }
    for (what, answer) in [
        // As much as 16 GB: nothing is made ready for it.
        ("more than there's room for", stretch(0, u32::MAX, &[])),
        ("more than a second", stretch(0, 96_002, &[0.0; 96_002])),
        ("half of a pair", stretch(0, 3, &[0.0; 3])),
        ("less than it says", stretch(0, 4, &[0.0; 2])),
    ] {
        let (mut remote, ended) = answers(answer);
        assert!(matches!(remote.sound(), Err(Refused::Damaged(_))), "{what}");
        assert_eq!(ended.try_recv(), Ok(()), "{what}: ended");
    }
}

/// It would have YAPP decode the same moment for good.
#[test]
fn time_only_goes_on() {
    let sound = [stretch(20, 2, &[0.0; 2]), stretch(20, 2, &[0.0; 2])].concat();
    let (mut remote, _ended) = answers(sound);
    assert!(remote.sound().is_ok());
    assert!(matches!(remote.sound(), Err(Refused::Damaged(_))));
    let (mut remote, _ended) = answers([picture(9, &[0; 32]), picture(8, &[0; 32])].concat());
    assert!(remote.frame().is_ok());
    assert!(matches!(remote.frame(), Err(Refused::Damaged(_))));
}

/// It says more than it was asked for: that's read only as answers, and never kept.
#[test]
fn a_flood_isnt_waited_for_nor_kept() {
    let (process, ended) = process(|_, mut to| while to.write_all(&[b'?'; 4096]).is_ok() {});
    let mut remote = opened(process);
    assert!(remote.frame().is_err());
    assert_eq!(ended.try_recv(), Ok(()));
}

#[test]
fn one_that_hangs_is_ended_in_time() {
    let (process, ended) = process(|from, to| {
        std::thread::sleep(MS(8_000));
        drop((from, to));
    });
    let mut remote = opened(process);
    let since = Instant::now();
    assert!(matches!(remote.frame(), Err(Refused::Failed(_))));
    assert!(since.elapsed() < ANSWERS_WITHIN + MS(1_000));
    assert_eq!(ended.try_recv(), Ok(()));
}

/// After an update YAPP's file is another one than the YAPP that runs.
#[test]
fn another_version_isnt_talked_to() {
    let file = tempfile::NamedTempFile::new().expect("a file");
    let greeted = |hello: Vec<u8>| {
        let (process, _ended) = process(move |mut from, mut to| {
            let _ = to.write_all(&hello);
            let _ = io::copy(&mut from, &mut io::sink());
        });
        process.greet(VERSION, file.path())
    };
    let hello = |version: &str| {
        let mut said = Vec::new();
        link::put_hello(&mut said, version).expect("said");
        said
    };
    assert_eq!(greeted(hello(VERSION)), Ok(()));
    for another in [
        hello("0.0.70"),
        hello("0.0.6"),
        hello(""),
        b"Usage: YAPP".to_vec(),
    ] {
        let refused = greeted(another).expect_err("another version");
        assert!(refused.to_string().contains("updated"), "{refused}");
    }
    // One that ends at once is none.
    let refused = greeted(Vec::new()).expect_err("no decoder");
    assert!(refused.to_string().contains("start"), "{refused}");
}

/// A made-up video of two pictures, whose first bytes say what they look like.
struct Two {
    left: Vec<u8>,
    size: (u32, u32),
}

impl Decoder for Two {
    fn frame(&mut self) -> Result<Option<Frame>, Refused> {
        let count = (self.size.0 * self.size.1) as usize;
        Ok(self.left.pop().map(|n| Frame {
            at: MS(40) * (2 - self.left.len() as u32),
            picture: ShareFrame {
                width: self.size.0,
                height: self.size.1,
                picture: Picture::Bgra(Arc::new(
                    (0..count).flat_map(|at| [n, at as u8, 0, 0]).collect(),
                )),
            },
        }))
    }

    fn sound(&mut self) -> Result<Option<Sound>, Refused> {
        Err(Refused::Damaged("ü".repeat(500)))
    }

    fn goes_on(&self) -> bool {
        false
    }
}

/// Both sides, as they are: a file goes over, is opened twice, and is seen the right way up.
#[test]
fn a_whole_video_goes_through() {
    let (process, _ended) = process(|from, to| {
        let mut open = |file: &[u8], wanted: Wanted| match file {
            b"empty" => Err(Refused::Here("no".into())),
            _ => Ok(Box::new(Two {
                left: file[..2].to_vec(),
                size: (wanted.width, wanted.height),
            }) as Box<dyn Decoder>),
        };
        serve(from, to, VERSION, &mut open).expect("served");
    });
    let file = tempfile::NamedTempFile::new().expect("a file");
    std::fs::write(file.path(), [2, 1]).expect("written");
    process.greet(VERSION, file.path()).expect("greeted");
    let kept = Arc::new(Kept::new(
        it_runs(),
        Changes {
            // Held upright.
            turn: Turn {
                on_its_side: true,
                right_to_left: true,
                upside_down: false,
            },
            // Its first picture is where it begins, a little into the video.
            cuts: Cuts {
                pictures: Cut {
                    begins: MS(40),
                    after: MS(5),
                    length: None,
                },
                ..Cuts::default()
            },
        },
    ));
    kept.state().process = Some(process);
    let wanted = Wanted {
        width: 2,
        height: 4,
        ..WANTED
    };
    let mut first = kept.open(file.path(), wanted).expect("open");
    let frame = first.frame().expect("a picture").expect("one");
    let Picture::Bgra(pixels) = frame.picture.picture else {
        panic!("no pixels");
    };
    let shown: Vec<u8> = pixels.iter().skip(1).step_by(4).copied().collect();
    // Encoded as 0 1 2 3 above 4 5 6 7.
    assert_eq!(shown, [4, 0, 5, 1, 6, 2, 7, 3]);
    assert_eq!((pixels[0], frame.at), (1, MS(5)));

    // A jump: opened again before the first is let go of, which has nothing to say now.
    let mut second = kept.open(file.path(), wanted).expect("open again");
    assert!(first.frame().is_err());
    drop(first);
    let next = second.frame().expect("a picture").expect("one");
    assert_eq!(next.at, MS(5));
    assert!(second.frame().expect("a picture").is_some());
    assert!(second.frame().expect("no more").is_none());
    let Err(Refused::Damaged(why)) = second.sound() else {
        panic!("it has no sound");
    };
    assert!(why.len() <= 200 && why.starts_with('ü'), "cut short: {why}");
    drop(second);
    assert!(kept.state().process.is_none(), "nobody watches any more");
}

/// What YAPP is made to ask, by whom ever it is: it's refused before there's room for it.
#[test]
fn the_decoder_believes_no_size_either() {
    let ends = |asked: &[u8]| {
        let mut open = |_: &[u8], _: Wanted| -> Result<Box<dyn Decoder>, Refused> {
            panic!("nothing to open")
        };
        serve(asked, Vec::new(), VERSION, &mut open).expect_err("refused")
    };
    let open = |width: u32, height: u32, rate: u32| {
        let numbers = [width, height, rate].map(u32::to_le_bytes);
        [&b"O"[..], &[0; 8], numbers.as_flattened(), &[0; 51]].concat()
    };
    for asked in [
        [&b"V"[..], &u64::MAX.to_le_bytes()].concat(),
        [&b"V"[..], &9_u64.to_le_bytes(), b"short"].concat(),
        open(u32::MAX, 2, 0),
        open(0, 2, 0),
        open(3, 2, 0),
        open(2, 2, u32::MAX),
        b"F".to_vec(),
        b"?".to_vec(),
    ] {
        ends(&asked);
    }
}

/// The video at `file` as Windows is given it, decoded by the Mac and cut as it is there.
#[cfg(target_os = "macos")]
pub(in crate::videos) fn cut_here(
    file: &Path,
    from: Duration,
    rate: Option<u32>,
) -> (Box<dyn Decoder>, Cuts, crate::videos::Prepared) {
    use crate::videos::{Prepared, mac};
    let video = Prepared::apart(file, it_runs()).expect("prepared");
    let changes = video.apart.as_ref().expect("apart").changes;
    let wanted = Wanted {
        from: cutting::opens_at(&changes.cuts, from),
        width: video.about.width,
        height: video.about.height,
        rate,
    };
    let decoder = mac::Reader::open(&video.file, wanted, changes.turn).expect("open");
    let cut = cutting::Cutting::new(Box::new(decoder), changes.cuts, from, rate);
    (Box::new(cut), changes.cuts, video)
}
