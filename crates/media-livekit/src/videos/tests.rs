//! The player, on a pretend decoder and pretend speakers.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use yapp_client_core::call::Picture;

use super::*;

const MS: fn(u64) -> Duration = Duration::from_millis;
const RATE: u32 = 48_000;

/// Pictures at 25 a second, and sound that is where it's due: its left side the time in
/// seconds, its right side minus that.
#[derive(Clone)]
struct Pretend {
    next: Duration,
    pictures_end: Duration,
    sound: Duration,
    sound_ends: Duration,
    /// How many pictures and stretches of sound were asked for.
    asked: Rc<RefCell<(u32, u32)>>,
}

impl Pretend {
    fn new(pictures: Duration, sound: Duration) -> Pretend {
        Pretend {
            next: Duration::ZERO,
            pictures_end: pictures,
            sound: Duration::ZERO,
            sound_ends: sound,
            asked: Rc::default(),
        }
    }

    fn from(&self, from: Duration) -> Box<dyn Decoder> {
        let mut at = Duration::ZERO;
        while at < from {
            at += MS(40);
        }
        Box::new(Pretend {
            next: at,
            sound: self.sound.max(from),
            ..self.clone()
        })
    }

    fn opened(self) -> Open {
        Box::new(move |from| Ok(self.from(from)))
    }
}

impl Decoder for Pretend {
    fn frame(&mut self) -> Result<Option<Frame>, Refused> {
        self.asked.borrow_mut().0 += 1;
        let at = self.next;
        self.next += MS(40);
        Ok((at < self.pictures_end).then(|| Frame {
            at,
            picture: ShareFrame {
                width: 2,
                height: 2,
                picture: Picture::Bgra(Arc::new(vec![0; 16])),
            },
        }))
    }

    fn sound(&mut self) -> Result<Option<Sound>, Refused> {
        self.asked.borrow_mut().1 += 1;
        let at = self.sound;
        if at >= self.sound_ends {
            return Ok(None);
        }
        self.sound = (at + MS(20)).min(self.sound_ends);
        let count = (self.sound - at).as_micros() as u64 * u64::from(RATE) / 1_000_000;
        let time = |n: u64| (at.as_secs_f64() + n as f64 / f64::from(RATE)) as f32;
        Ok(Some(Sound {
            at,
            samples: (0..count).flat_map(|n| [time(n), -time(n)]).collect(),
        }))
    }

    fn goes_on(&self) -> bool {
        false
    }
}

/// 10 ms from `speakers`.
fn hear(speakers: &mut Speakers) -> Vec<f32> {
    let mut out = vec![9.0; RATE as usize / 100 * 2];
    speakers.play(&mut out, 2);
    out
}

/// Plays `rounds` times 10 ms and says when each picture was due and shown.
fn watch(player: &mut Player, speakers: &mut Speakers, rounds: u32) -> Vec<(u64, u64)> {
    let mut shown = Vec::new();
    let now = Instant::now();
    for _ in 0..rounds {
        player.decode_ahead().expect("decoded");
        if let Some(frame) = player.due(now) {
            let at = player.position(now).as_millis() as u64;
            shown.push((frame.at.as_millis() as u64, at));
        }
        hear(speakers);
    }
    shown
}

#[test]
fn pictures_come_when_the_sound_is_there() {
    let video = Pretend::new(MS(1000), MS(1000));
    let (mut player, mut speakers) = Player::new(video.opened(), MS(0), RATE).expect("open");
    // The last picture is due at 960 ms and there's sound up to 1000.
    let shown = watch(&mut player, &mut speakers, 98);
    assert_eq!(shown.len(), 25, "every picture once: {shown:?}");
    for (due, at) in shown {
        assert!(at >= due && at - due <= 10, "due {due} shown {at}");
    }
    assert!(!player.is_finished(Instant::now()));
    watch(&mut player, &mut speakers, 4);
    assert!(player.is_finished(Instant::now()));
}

/// Left and right are in place, and nothing is lost or doubled on the way.
#[test]
fn the_sound_is_what_was_decoded() {
    let video = Pretend::new(MS(200), MS(200));
    let (mut player, mut speakers) = Player::new(video.opened(), MS(0), RATE).expect("open");
    player.decode_ahead().expect("decoded");
    hear(&mut speakers);
    let later = hear(&mut speakers);
    assert!((later[0] - 0.010).abs() < 1e-4, "{}", later[0]);
    assert!((later[1] + 0.010).abs() < 1e-4, "{}", later[1]);
    let mut one = vec![9.0; 480];
    speakers.play(&mut one, 1);
    assert!(one.iter().all(|s| s.abs() < 1e-4), "both together: {one:?}");
    let mut six = vec![9.0; 12];
    speakers.play(&mut six, 6);
    assert_eq!(six[2..6], [0.0; 4], "nothing on the others");
}

#[test]
fn only_a_little_is_decoded_ahead() {
    let video = Pretend::new(MS(60_000), MS(60_000));
    let asked = video.asked.clone();
    let (mut player, _speakers) = Player::new(video.opened(), MS(0), RATE).expect("open");
    for _ in 0..50 {
        player.decode_ahead().expect("decoded");
    }
    let (pictures, sounds) = *asked.borrow();
    assert!(pictures <= 5, "{pictures} pictures");
    assert!(sounds <= 25, "{sounds} stretches of sound");
}

/// After a jump the old sound is gone, the new begins softly, and the first picture from
/// there shows at once.
#[test]
fn a_jump_takes_sound_and_picture_along() {
    let video = Pretend::new(MS(10_000), MS(10_000));
    let (mut player, mut speakers) = Player::new(video.opened(), MS(0), RATE).expect("open");
    watch(&mut player, &mut speakers, 10);
    player.seek(MS(5_010)).expect("a jump");
    assert_eq!(player.position(Instant::now()), MS(5_010));
    player.decode_ahead().expect("decoded");
    let first = player.due(Instant::now()).expect("a picture at once");
    assert_eq!(first.at, MS(5_040));
    let fades = hear(&mut speakers);
    assert!(fades.iter().all(|s| s.abs() < 5.1));
    assert!(fades[958] > 4.9, "the new sound: {}", fades[958]);
    let jump = fades
        .windows(3)
        .map(|w| (w[2] - w[0]).abs())
        .fold(0.0, f32::max);
    assert!(jump < 0.1, "no click: {jump}");
    let shown = watch(&mut player, &mut speakers, 50);
    assert!(
        shown.iter().all(|(due, at)| at >= due && at - due <= 10),
        "{shown:?}"
    );
    // And back.
    player.seek(MS(0)).expect("a jump");
    player.decode_ahead().expect("decoded");
    assert_eq!(player.due(Instant::now()).expect("one").at, MS(0));
}

#[test]
fn without_sound_the_clock_counts() {
    let video = Pretend::new(MS(400), MS(0));
    let mut player = Player::silent(video.opened(), MS(0)).expect("open");
    let start = Instant::now();
    player.decode_ahead().expect("decoded");
    assert_eq!(player.due(start).expect("the first").at, MS(0));
    assert!(player.due(start + MS(39)).is_none());
    assert_eq!(player.rests_for(start + MS(30)), MS(10));
    // Three were due by then: the last of them shows.
    assert_eq!(player.due(start + MS(125)).expect("one").at, MS(120));
    player.decode_ahead().expect("decoded");
    let mut now = start + MS(125);
    while !player.is_finished(now) {
        player.decode_ahead().expect("decoded");
        player.due(now);
        now += MS(5);
        assert!(now < start + MS(500), "it ends");
    }
    assert!(now >= start + MS(390), "not early");
}

/// The sound can end before the pictures, or begin after them.
#[test]
fn a_shorter_or_later_sound_stays_in_step() {
    let video = Pretend::new(MS(600), MS(200));
    let (mut player, mut speakers) = Player::new(video.opened(), MS(0), RATE).expect("open");
    let shown = watch(&mut player, &mut speakers, 62);
    assert_eq!(shown.len(), 15);
    assert!(shown.iter().all(|(due, at)| at - due <= 10), "{shown:?}");

    let late = Pretend {
        sound: MS(300),
        ..Pretend::new(MS(600), MS(600))
    };
    let (mut player, mut speakers) = Player::new(late.opened(), MS(0), RATE).expect("open");
    player.decode_ahead().expect("decoded");
    let heard: Vec<f32> = (0..32)
        .flat_map(|_| {
            player.decode_ahead().expect("decoded");
            hear(&mut speakers)
        })
        .collect();
    let begins = heard.iter().position(|s| *s != 0.0).expect("some sound") / 2;
    let begins = begins as f64 / f64::from(RATE);
    assert!((begins - 0.3).abs() < 0.001, "it begins at {begins}");
}

/// Known early enough to have a call not hear it, and no longer than it's heard.
#[test]
fn its_said_when_there_is_sound_to_come() {
    let video = Pretend {
        sound: MS(1_000),
        ..Pretend::new(MS(3_000), MS(1_500))
    };
    let (mut player, mut speakers) = Player::new(video.opened(), MS(0), RATE).expect("open");
    let mut said = Vec::new();
    for round in 0..250 {
        player.decode_ahead().expect("decoded");
        let before = said.last().is_some_and(|(_, sounds)| *sounds);
        let sounds = player.sounds_soon();
        if sounds != before {
            said.push((round * 10, sounds));
        }
        hear(&mut speakers);
    }
    let [(begins, true), (ends, false)] = said[..] else {
        panic!("{said:?}");
    };
    assert!((590..=620).contains(&begins), "{begins}");
    assert!((1_500..=1_510).contains(&ends), "{ends}");
    // A jump into it, and out of it.
    player.seek(MS(1_200)).expect("a jump");
    player.decode_ahead().expect("decoded");
    assert!(player.sounds_soon());
    player.seek(MS(2_000)).expect("a jump");
    player.decode_ahead().expect("decoded");
    assert!(!player.sounds_soon());
}

#[test]
fn muted_it_goes_on_and_stopped_it_doesnt() {
    let video = Pretend::new(MS(2_000), MS(2_000));
    let (mut player, mut speakers) = Player::new(video.opened(), MS(0), RATE).expect("open");
    speakers.mute(true);
    player.decode_ahead().expect("decoded");
    assert!(hear(&mut speakers).iter().all(|s| *s == 0.0));
    assert_eq!(player.position(Instant::now()), MS(10));
    speakers.mute(false);
    hear(&mut speakers);
    assert!(hear(&mut speakers).iter().any(|s| *s > 0.01));
    speakers.stop();
    hear(&mut speakers);
    let at = player.position(Instant::now());
    assert!(hear(&mut speakers).iter().all(|s| *s == 0.0));
    assert_eq!(player.position(Instant::now()), at);
}

#[test]
fn a_picture_is_decoded_at_1080p_at_most_and_even() {
    assert_eq!(drawn_at(640, 360, LONG_SIDE), (640, 360));
    assert_eq!(drawn_at(3840, 2160, LONG_SIDE), (1920, 1080));
    assert_eq!(drawn_at(2160, 3840, LONG_SIDE), (1080, 1920));
    assert_eq!(drawn_at(641, 359, LONG_SIDE), (642, 360));
    assert_eq!(drawn_at(4096, 1, LONG_SIDE), (1920, 2));
    assert_eq!(drawn_at(1920, 1080, LONG_SIDE_APART), (960, 540));
}

/// What doesn't pass our own reader never gets to the system's.
#[test]
fn a_file_that_isnt_a_video_is_refused_before_the_system_sees_it() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("video");
    std::fs::write(&path, b"\0\0\0\x18ftypisom and nothing more").expect("written");
    let refused = Prepared::new(&path).expect_err("refused");
    assert!(matches!(refused, Refused::Damaged(_)), "{refused:?}");
    let gone = Prepared::new(&dir.path().join("none")).expect_err("no file");
    assert!(matches!(gone, Refused::Failed(_)), "{gone:?}");
}

/// Also one that was kept for something else, where there's no such limit.
#[test]
fn a_file_larger_than_one_that_plays_is_refused() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("video");
    let mut video = yapp_video_file::samples::Recipe::PHONE.video();
    // Nothing at its end that anyone reads.
    let free = MAX_BYTES as usize - video.len();
    video.extend((free as u32).to_be_bytes());
    video.extend(b"free");
    std::fs::write(&path, video).expect("written");
    let file = std::fs::File::options().write(true).open(&path);
    let file = file.expect("open");
    file.set_len(MAX_BYTES).expect("made longer");
    assert!(Prepared::new(&path).is_ok());
    file.set_len(MAX_BYTES + 1).expect("made longer");
    let refused = Prepared::new(&path).expect_err("refused");
    assert_eq!(
        refused,
        Refused::Damaged("it's larger than one that plays".into())
    );
}

#[test]
fn what_was_prepared_is_deleted_again() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("video");
    let video = yapp_video_file::samples::Recipe::PHONE.video();
    std::fs::write(&path, video).expect("written");
    let prepared = Prepared::new(&path).expect("prepared");
    let copy = prepared.file.to_path_buf();
    assert!(copy.extension().is_some_and(|e| e == "mov"));
    assert!(copy.exists());
    drop(prepared);
    assert!(!copy.exists() && path.exists());
}

#[test]
fn only_copies_nobody_uses_are_swept_up() {
    let dir = tempfile::tempdir().expect("a folder");
    let at = |name: &str| dir.path().join(name);
    for name in [
        "yapp-video-a1B2c3.mp4",
        "yapp-video-a1B2c3.mov",
        "yapp-video-a1B2c3.mp4.part",
        "yapp-video-holiday.mp4",
        "yapp-video-.mp4",
        "my yapp-video-a1B2c3.mp4",
    ] {
        std::fs::write(at(name), b"left").expect("written");
    }
    std::fs::create_dir(at("yapp-video-folder.mp4")).expect("made");
    let used = copy_in::<std::io::Error>(dir.path(), ".mov", |_| Ok(())).expect("made");
    sweep_in(dir.path()).expect("swept");
    assert!(used.path().exists(), "it's in use");
    assert!(!at("yapp-video-a1B2c3.mp4").exists());
    assert!(!at("yapp-video-a1B2c3.mov").exists());
    let left = std::fs::read_dir(dir.path()).expect("a folder").count();
    assert_eq!(left, 6, "everything else stays");

    // The YAPP that used it crashed: nothing deleted it, and nothing holds it any more.
    let (held, path) = used.keep().expect("kept");
    drop(held);
    sweep_in(dir.path()).expect("swept");
    assert!(!path.exists());
}
