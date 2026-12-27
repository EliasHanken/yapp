use std::sync::Mutex;

use tokio::sync::mpsc::Receiver;

use super::super::About;
use super::super::pretend::{ByBundle, PretendMac, SPEAKERS};
use super::*;
use crate::noise::tests::counting;

const MUSIC: i32 = 10;
const LOUD: [f32; 4] = [0.5, -0.5, 0.5, -0.5];
const SILENT: [f32; 4] = [0.0; 4];

/// Said by a capture, in order.
#[derive(Debug, Clone, PartialEq)]
enum Said {
    Unheard(Option<Unheard>),
    Ended(CaptureEnd),
}

/// Music plays on a made-up Mac, and is captured at a pace of the test's own.
struct Scene {
    mac: Arc<PretendMac>,
    following: Option<Following<PretendMac>>,
    sound: Receiver<Vec<i16>>,
    said: Arc<Mutex<Vec<Said>>>,
    now: Instant,
}

type AllSaid = Arc<Mutex<Vec<Said>>>;

fn out() -> (SoundOut, Receiver<Vec<i16>>, AllSaid) {
    let said = AllSaid::default();
    let (ended, unheard) = (said.clone(), said.clone());
    let (out, sound) = SoundOut::channel(move |why| ended.lock().unwrap().push(Said::Ended(why)));
    let out = out.with_unheard(move |why| unheard.lock().unwrap().push(Said::Unheard(why)));
    (out, sound, said)
}

fn music() -> Arc<PretendMac> {
    let mac = PretendMac::default();
    mac.app(MUSIC, "/Applications/Music.app", "Music");
    mac.plays_now(MUSIC, true);
    Arc::new(mac)
}

fn id_of(bundle: &str) -> u64 {
    App::Bundle(bundle.into()).id()
}

impl Scene {
    fn new() -> Scene {
        Scene::of(music(), "/Applications/Music.app")
    }

    fn of(mac: Arc<PretendMac>, bundle: &str) -> Scene {
        let (out, sound, said) = out();
        let now = Instant::now();
        let following = Following::begin(mac.clone(), id_of(bundle), out, now);
        Scene {
            mac,
            following: Some(following.expect("it begins")),
            sound,
            said,
            now,
        }
    }

    /// Time passes, look by look, and the device gives `samples` before each, or nothing.
    fn passes(&mut self, seconds: f64, samples: Option<&[f32]>) {
        let until = self.now + Duration::from_secs_f64(seconds);
        while self.now < until {
            self.now += LOOK_EVERY;
            if let Some(samples) = samples {
                self.gives(samples);
                while self.sound.try_recv().is_ok() {}
            }
            let Some(following) = &mut self.following else {
                return;
            };
            if following.look(self.now).is_break() {
                self.following = None;
            }
        }
    }

    /// The device gives `samples`, and they're handed on.
    fn gives(&self, samples: &[f32]) {
        self.mac.gives(samples);
        if let Some(following) = &self.following {
            following.hand_on();
        }
    }

    fn said(&self) -> Vec<Said> {
        std::mem::take(&mut self.said.lock().unwrap())
    }
}

const MADE: [&str; 4] = ["a tap", "a device", "a reader", "beginning"];
const LET_GO: [&str; 3] = ["ending", "no device", "no tap"];

fn anew() -> Vec<&'static str> {
    LET_GO.into_iter().chain(MADE).collect()
}

#[test]
fn what_it_plays_goes_out_until_its_stopped() {
    let mut scene = Scene::new();
    assert_eq!(scene.mac.tapped(), Some(vec![110]));
    assert_eq!(scene.mac.done(), MADE);
    scene.gives(&LOUD);
    let piece = scene.sound.try_recv().expect("sent on");
    assert_eq!(piece, [16_384, -16_384, 16_384, -16_384]);
    scene.passes(60.0, Some(&LOUD));
    assert_eq!(scene.mac.done(), [""; 0], "left alone");
    scene.following = None;
    assert_eq!(scene.mac.done(), LET_GO);
    assert!(scene.mac.is_clean());
    assert_eq!(scene.said(), []);
}

/// As the app does it, with the thread that looks after it.
#[test]
fn it_comes_until_the_capture_is_dropped_which_lets_go_of_everything() {
    let mac = music();
    let (out, mut sound, said) = out();
    let source = ProgramTap::new(mac.clone(), id_of("/Applications/Music.app"));
    let capture = source.start(out).expect("it begins");
    assert_eq!(mac.tapped(), Some(vec![110]));
    let until = Instant::now() + Duration::from_secs(10);
    let wait = |what| {
        assert!(Instant::now() < until, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    };
    for _ in 0..3 {
        mac.gives(&LOUD);
        while sound.try_recv().is_err() {
            wait("it comes, each piece on its own");
        }
    }
    drop(capture);
    while !mac.is_clean() {
        wait("still there");
    }
    assert!(said.lock().unwrap().is_empty(), "nobody asked why");
}

#[test]
fn when_a_step_fails_what_was_made_before_it_is_let_go_of() {
    for step in MADE {
        let mac = music();
        mac.refuses(Some(step));
        let (out, _sound, said) = out();
        let source = ProgramTap::new(mac.clone(), id_of("/Applications/Music.app"));
        let failed = source.start(out).expect_err(step);
        assert!(
            matches!(&failed, CaptureError::Failed(why) if why.contains(step)),
            "{failed}"
        );
        assert!(mac.is_clean(), "after {step} failed");
        assert!(said.lock().unwrap().is_empty());
    }
}

#[test]
fn a_program_that_is_gone_isnt_begun() {
    let mac = music();
    mac.quit(MUSIC);
    let (out, _sound, _) = out();
    let source = ProgramTap::new(mac.clone(), id_of("/Applications/Music.app"));
    assert!(source.start(out).is_err());
    assert_eq!(mac.done(), [""; 0]);
}

#[test]
fn it_ends_when_the_program_quits_and_not_while_its_paused() {
    let mut scene = Scene::new();
    scene.passes(5.0, Some(&LOUD));
    scene.mac.done();
    scene.mac.plays_now(MUSIC, false);
    scene.passes(600.0, Some(&SILENT));
    scene.passes(600.0, None);
    assert_eq!(scene.said(), [], "only paused");
    assert_eq!(scene.mac.done(), [""; 0], "and left alone");
    assert_eq!(scene.mac.tapped(), Some(vec![110]));
    scene.mac.quit(MUSIC);
    scene.passes(1.0, None);
    assert_eq!(scene.said(), [Said::Ended(CaptureEnd::SourceClosed)]);
    assert!(scene.mac.is_clean());
}

#[test]
fn a_browsers_helpers_come_and_go_and_all_of_them_are_heard() {
    let mac = PretendMac::default();
    let browser = "/Applications/Browser.app";
    let helper = format!("{browser}/Contents/Helpers/Helper.app/Contents/MacOS/Helper");
    mac.app(20, browser, "Browser");
    mac.runs(21, &helper, false);
    mac.app(30, "/Applications/Other.app", "Other");
    for pid in [21, 30] {
        mac.plays_now(pid, true);
    }
    let mut scene = Scene::of(Arc::new(mac), browser);
    assert_eq!(
        scene.mac.tapped(),
        Some(vec![120, 121]),
        "and no one else's"
    );
    scene.passes(5.0, Some(&LOUD));
    scene.mac.runs(22, &helper, false);
    scene.mac.plays_now(22, true);
    scene.passes(0.5, Some(&LOUD));
    assert_eq!(scene.mac.tapped(), Some(vec![120, 121, 122]));
    scene.mac.quit(21);
    scene.passes(0.5, Some(&LOUD));
    assert_eq!(scene.mac.tapped(), Some(vec![120, 122]));
    assert_eq!(scene.said(), []);
}

/// A browser that itself has nothing to do with sound, and plays from one helper.
fn browser_with_a_helper() -> PretendMac {
    let mac = PretendMac::default();
    mac.opened(App::Bundle(BROWSER.into()), "Browser");
    mac.runs(21, &format!("{BROWSER}/Contents/{HELPER}"), false);
    mac.plays_now(21, true);
    mac
}

const BROWSER: &str = "/Applications/Browser.app";
const HELPER: &str = "Helpers/Helper.app/Contents/MacOS/Helper";

/// From macOS 26 a tap goes on by bundle ID by itself. The app's one helper ends, and somebody
/// else's program starts that goes by the same ID.
#[test]
fn a_program_with_the_same_bundle_id_from_elsewhere_isnt_taken_in() {
    let mut scene = Scene::of(Arc::new(browser_with_a_helper()), BROWSER);
    scene.passes(5.0, Some(&LOUD));
    scene.mac.done();
    scene.mac.quit(21);
    scene.passes(1.0, None);
    scene.mac.runs(40, &format!("/Users/ada/{HELPER}"), false);
    scene.mac.plays_now(40, true);
    assert_eq!(scene.mac.tapped(), Some(vec![]), "at once");
    scene.passes(5.0, None);
    assert_eq!(scene.mac.tapped(), Some(vec![]), "nor later");
    assert_eq!(scene.mac.done(), [""; 0], "it's the same tap");
    // The browser's own next one is.
    scene
        .mac
        .runs(22, &format!("{BROWSER}/Contents/{HELPER}"), false);
    scene.passes(0.5, None);
    assert_eq!(scene.mac.tapped(), Some(vec![122]));
}

#[test]
fn a_tap_that_cant_be_kept_to_its_processes_isnt_made() {
    let mac = music();
    mac.taps_go_on(Some(ByBundle::Always));
    let (out, _sound, _) = out();
    let source = ProgramTap::new(mac.clone(), id_of("/Applications/Music.app"));
    assert!(source.start(out).is_err());
    assert_eq!(mac.done(), [""; 0]);

    // Before macOS 26 none goes on, and there is nothing to turn off.
    let mac = music();
    mac.taps_go_on(None);
    let scene = Scene::of(mac, "/Applications/Music.app");
    assert_eq!(scene.mac.tapped(), Some(vec![110]));
}

/// An app inside the picked one, which the system calls a mere process as it starts.
#[test]
fn an_app_inside_it_is_left_out_as_soon_as_its_known_to_be_one() {
    let tools = "/Applications/Tools.app";
    let mac = PretendMac::default();
    mac.app(20, tools, "Tools");
    mac.plays_now(20, true);
    let mut scene = Scene::of(Arc::new(mac), tools);
    let phone = format!("{tools}/Contents/Phone.app/Contents/MacOS/Phone");
    scene.mac.runs(12, &phone, false);
    scene.passes(5.0, Some(&LOUD));
    assert_eq!(scene.mac.tapped(), Some(vec![112, 120]), "as a helper is");
    scene.mac.now_said(12, |phone| phone.is_app = true);
    scene.passes(0.5, Some(&LOUD));
    assert_eq!(scene.mac.tapped(), Some(vec![120]));
}

/// Some apps leave the Dock while they play. It's the same app.
#[test]
fn an_app_that_leaves_the_dock_goes_on() {
    let player = About {
        file: Some("/opt/homebrew/bin/player".into()),
        is_app: true,
        bundle: Some("org.example.player".into()),
    };
    let mac = PretendMac::default();
    mac.runs_as(11, player);
    mac.opened(App::Alone(11), "player");
    mac.plays_now(11, true);
    let (out, _sound, _) = out();
    let now = Instant::now();
    let mac = Arc::new(mac);
    let mut following =
        Following::begin(mac.clone(), App::Alone(11).id(), out, now).expect("it begins");
    mac.now_said(11, |player| player.is_app = false);
    assert!(following.look(now + LOOK_EVERY).is_continue());
    assert_eq!(mac.tapped(), Some(vec![111]));
}

/// It's the system's own thread, for the sound of the whole Mac waits for it.
#[test]
fn the_readers_thread_allocates_nothing() {
    for rate in [48_000, 44_100] {
        let mut scene = Scene::new();
        scene.mac.runs_at(Some(rate));
        scene.passes(1.0, Some(&LOUD));
        let (allocations, first) = counting::during(|| {
            for _ in 0..200 {
                scene.mac.gives(&[0.5; 512 * 2]);
            }
        });
        assert_eq!(allocations, 0, "{rate}: {}", first.unwrap_or_default());
    }
}

/// The thread that hands on may be held up: what it missed is bounded, and it goes on after.
#[test]
fn it_goes_on_after_nothing_was_handed_on_for_a_while() {
    let mut scene = Scene::new();
    for _ in 0..1_000 {
        scene.mac.gives(&[0.5; 480 * 2]);
    }
    scene.gives(&[0.5; 480 * 2]);
    let mut came = 0;
    while let Ok(piece) = scene.sound.try_recv() {
        came += piece.len();
    }
    assert!((960..=48_000 * 2).contains(&came), "{came}");
    scene.gives(&LOUD);
    assert_eq!(scene.sound.try_recv().map(|piece| piece.len()), Ok(4));
}

/// What plays counts more than whether the system finds its app.
#[test]
fn it_goes_on_while_the_program_plays_though_its_app_isnt_found() {
    let mac = PretendMac::default();
    let browser = "/Applications/Browser.app";
    let helper = format!("{browser}/Contents/Helpers/Helper.app/Contents/MacOS/Helper");
    mac.runs(21, &helper, false);
    mac.plays_now(21, true);
    let mut scene = Scene::of(Arc::new(mac), browser);
    scene.passes(60.0, Some(&LOUD));
    assert_eq!(scene.said(), []);
    scene.mac.quit(21);
    scene.passes(0.5, None);
    assert_eq!(scene.said(), [Said::Ended(CaptureEnd::SourceClosed)]);
}

#[test]
fn a_browser_with_no_helper_for_it_just_now_is_still_open() {
    let mac = PretendMac::default();
    let browser = "/Applications/Browser.app";
    let helper = format!("{browser}/Contents/Helpers/Helper.app/Contents/MacOS/Helper");
    // The browser itself has nothing to do with sound.
    mac.opened(App::Bundle(browser.into()), "Browser");
    mac.runs(21, &helper, false);
    mac.plays_now(21, true);
    let mut scene = Scene::of(Arc::new(mac), browser);
    scene.passes(5.0, Some(&LOUD));
    scene.mac.quit(21);
    scene.passes(60.0, None);
    assert_eq!(scene.said(), []);
    scene.mac.runs(22, &helper, false);
    scene.mac.plays_now(22, true);
    scene.passes(0.5, None);
    assert_eq!(scene.mac.tapped(), Some(vec![122]));
}

#[test]
fn it_follows_the_output_to_another_device_and_rate() {
    let mut scene = Scene::new();
    scene.passes(5.0, Some(&LOUD));
    scene.mac.done();
    let headphones = Output {
        device: 501,
        ..SPEAKERS
    };
    let slower = Output {
        rate: 44_100,
        ..headphones
    };
    for output in [Some(headphones), Some(slower), None, Some(SPEAKERS)] {
        scene.mac.plays_on(output);
        scene.passes(0.5, Some(&LOUD));
        assert_eq!(scene.mac.done(), anew(), "{output:?}");
        scene.passes(30.0, Some(&LOUD));
        assert_eq!(scene.mac.done(), [""; 0], "once");
    }
    // The volume isn't another device.
    scene.mac.plays_on(Some(Output {
        off: true,
        ..SPEAKERS
    }));
    scene.passes(5.0, Some(&LOUD));
    assert_eq!(scene.mac.done(), [""; 0]);
    let by_others = Said::Unheard(Some(Unheard::OnlyByYou));
    assert_eq!(scene.said(), [by_others], "it's heard all the same");
}

#[test]
fn a_rate_that_changes_as_it_runs_is_followed() {
    let mut scene = Scene::new();
    scene.mac.runs_at(Some(96_000));
    scene.passes(0.5, None);
    // 20 ms at that rate.
    scene.gives(&[0.5; 1_920 * 2]);
    let piece = scene.sound.try_recv().expect("sent on");
    assert_eq!(piece.len(), 960 * 2);
}

#[test]
fn a_form_that_cant_be_taken_ends_it() {
    let mut scene = Scene::new();
    scene.mac.runs_at(Some(12_345));
    scene.passes(1.0, Some(&LOUD));
    let said = scene.said();
    assert!(
        matches!(&said[..], [Said::Ended(CaptureEnd::Failed(_))]),
        "{said:?}"
    );
    assert!(scene.mac.is_clean());
}

/// After the computer slept a device may give nothing any more, not even silence.
#[test]
fn it_begins_anew_when_the_device_stands_still() {
    let mut scene = Scene::new();
    scene.passes(5.0, Some(&LOUD));
    scene.mac.done();
    scene.passes(1.0, None);
    assert_eq!(scene.mac.done(), [""; 0], "that can happen");
    scene.passes(1.5, None);
    assert_eq!(scene.mac.done(), anew());
    scene.passes(5.0, Some(&LOUD));
    assert_eq!(scene.mac.done(), [""; 0]);
    assert_eq!(scene.said(), []);
}

#[test]
fn it_tries_again_for_a_while_when_it_cant_begin_anew() {
    let mut scene = Scene::new();
    scene.passes(1.0, Some(&LOUD));
    let headphones = Output {
        device: 501,
        ..SPEAKERS
    };
    scene.mac.refuses(Some("a device"));
    scene.mac.plays_on(Some(headphones));
    scene.passes(5.0, None);
    assert!(scene.mac.is_clean(), "nothing half made stays");
    scene.mac.refuses(None);
    scene.passes(0.5, None);
    assert_eq!(scene.mac.tapped(), Some(vec![110]));
    assert_eq!(scene.said(), []);

    scene.mac.refuses(Some("a tap"));
    scene.mac.plays_on(Some(SPEAKERS));
    scene.passes(20.0, None);
    let said = scene.said();
    assert!(
        matches!(&said[..], [Said::Ended(CaptureEnd::Failed(why))] if why.contains("a tap")),
        "{said:?}"
    );
    assert!(scene.mac.is_clean());
}

#[test]
fn the_computers_sound_is_off_and_on_again() {
    let mut scene = Scene::new();
    let off = Output {
        off: true,
        ..SPEAKERS
    };
    scene.passes(5.0, Some(&LOUD));
    scene.mac.plays_on(Some(off));
    scene.passes(2.0, Some(&SILENT));
    assert_eq!(scene.said(), [Said::Unheard(Some(Unheard::OutputOff))]);
    // Paused or not, it's off.
    scene.mac.plays_now(MUSIC, false);
    scene.passes(30.0, Some(&SILENT));
    assert_eq!(scene.said(), [], "said once");
    scene.mac.plays_on(Some(SPEAKERS));
    scene.passes(0.5, Some(&SILENT));
    assert_eq!(scene.said(), [Said::Unheard(None)]);
}

/// A muted Mac can give the program's sound all the same: whoever muted it hears nothing, and
/// may think that nobody does.
#[test]
fn the_computers_sound_is_off_and_it_comes_all_the_same() {
    let mut scene = Scene::new();
    let off = Output {
        off: true,
        ..SPEAKERS
    };
    scene.passes(5.0, Some(&LOUD));
    scene.mac.plays_on(Some(off));
    scene.passes(0.5, Some(&LOUD));
    assert_eq!(scene.said(), [], "it may only be on its way out");
    scene.passes(2.0, Some(&LOUD));
    let by_others = Said::Unheard(Some(Unheard::OnlyByYou));
    assert_eq!(scene.said(), [by_others.clone()]);
    scene.passes(2.0, Some(&SILENT));
    assert_eq!(scene.said(), [Said::Unheard(Some(Unheard::OutputOff))]);
    scene.passes(0.5, Some(&LOUD));
    assert_eq!(scene.said(), [by_others]);
    scene.mac.plays_on(Some(SPEAKERS));
    scene.passes(0.5, Some(&LOUD));
    assert_eq!(scene.said(), [Said::Unheard(None)]);
}

/// macOS gives silence, and no error, to an app that may not record sound.
#[test]
fn nothing_comes_though_it_plays_so_macos_may_not_allow_it() {
    for given in [Some(&SILENT[..]), None] {
        let mut scene = Scene::new();
        scene.passes(4.5, given);
        assert_eq!(scene.said(), [], "it may only begin quietly");
        scene.passes(1.0, given);
        let nothing = Said::Unheard(Some(Unheard::NothingComes));
        assert_eq!(scene.said(), [nothing], "{given:?}");
        // Allowed meanwhile: it's made anew now and then, for that to count.
        scene.mac.done();
        scene.passes(8.0, given);
        assert_eq!(scene.mac.done(), [""; 0], "time to answer macOS");
        scene.passes(16.0, given);
        assert_eq!(scene.mac.done(), anew());
        scene.passes(0.5, Some(&LOUD));
        assert_eq!(scene.said(), [Said::Unheard(None)]);
    }
}

#[test]
fn silence_alone_isnt_taken_for_a_refusal() {
    // Heard before, so it's allowed: the program plays something silent.
    let mut scene = Scene::new();
    scene.passes(1.0, Some(&LOUD));
    scene.passes(60.0, Some(&SILENT));
    assert_eq!(scene.said(), []);

    // It doesn't play.
    let mut scene = Scene::new();
    scene.mac.plays_now(MUSIC, false);
    scene.passes(60.0, Some(&SILENT));
    assert_eq!(scene.said(), []);

    // The computer's sound is off, and it's counted only from when that's on.
    let mut scene = Scene::new();
    let off = Output {
        off: true,
        ..SPEAKERS
    };
    scene.mac.plays_on(Some(off));
    scene.passes(60.0, Some(&SILENT));
    assert_eq!(scene.said(), [Said::Unheard(Some(Unheard::OutputOff))]);
    scene.mac.plays_on(Some(SPEAKERS));
    scene.passes(4.0, Some(&SILENT));
    assert_eq!(scene.said(), [Said::Unheard(None)]);
}
