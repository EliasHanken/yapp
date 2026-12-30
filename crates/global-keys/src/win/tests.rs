//! No test here takes a real key, but the ones marked `#[ignore]`, for a person to run:
//! `cargo test -p yapp-global-keys -- --ignored`. Those take Ctrl+Alt+Shift with F23
//! and F24, which hardly any keyboard has, for a moment, and press nothing.

use std::collections::HashSet;
use std::io::{BufRead as _, BufReader};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::Error;

use super::*;

/// How long something that comes at once may take on a busy machine.
const SOON: Duration = Duration::from_secs(10);

/// The suggested key, "2", with Ctrl and Shift.
const SUGGESTED: (HOT_KEY_MODIFIERS, Place) = (HOT_KEY_MODIFIERS(0x0006), 0x32);

/// A computer whose keys are only a list, by id. Clones are the same.
#[derive(Clone, Default)]
struct Pretend(Arc<Mutex<Vec<(i32, HOT_KEY_MODIFIERS, Place)>>>);

impl Pretend {
    fn taken(&self) -> Vec<Place> {
        self.0.lock().unwrap().iter().map(|t| t.2).collect()
    }
}

impl Takes for Pretend {
    fn take(&mut self, id: i32, held: HOT_KEY_MODIFIERS, key: Place) -> Result<(), RegisterError> {
        let mut taken = self.0.lock().unwrap();
        if taken.iter().any(|t| (t.1, t.2) == (held, key)) {
            return Err(RegisterError::Taken);
        }
        taken.push((id, held, key));
        Ok(())
    }

    fn give_back(&mut self, id: i32) {
        self.0.lock().unwrap().retain(|t| t.0 != id);
    }
}

/// Someone who counts the presses they're told of.
fn heard() -> (Pressed, mpsc::Receiver<()>) {
    let (say, heard) = mpsc::channel();
    let pressed = Arc::new(move || {
        let _ = say.send(());
    });
    (pressed, heard)
}

fn eventually(done: impl Fn() -> bool) {
    let by = Instant::now() + SOON;
    while !done() {
        assert!(Instant::now() < by, "it never came");
        std::thread::yield_now();
    }
}

/// Wait until the listener has done all that was asked before.
fn settled(listener: &Rc<Listener>) {
    let (pressed, _) = heard();
    drop(take(listener, MOD_WIN, 0, pressed));
}

/// What Windows posts when the keys of `kept` are pressed.
fn press(kept: &Kept) {
    let id = usize::try_from(kept.id).unwrap();
    kept.listener.post(WM_HOTKEY, id).unwrap();
}

#[test]
fn a_press_is_heard_by_the_one_who_took_those_keys() {
    let listener = Rc::new(Listener::start(Pretend::default()).unwrap());
    let ((two, heard_two), (three, heard_three)) = (heard(), heard());
    let (held, key) = SUGGESTED;
    let two = take(&listener, held, key, two).unwrap();
    let _three = take(&listener, held, key + 1, three).unwrap();
    press(&two);
    press(&two);
    assert_eq!(heard_two.recv_timeout(SOON), Ok(()));
    assert_eq!(heard_two.recv_timeout(SOON), Ok(()));
    settled(&listener);
    assert!(heard_two.try_recv().is_err());
    assert!(heard_three.try_recv().is_err());
}

#[test]
fn a_press_that_comes_after_the_keys_were_given_back_is_nobodys() {
    let listener = Rc::new(Listener::start(Pretend::default()).unwrap());
    let (pressed, heard) = heard();
    let kept = take(&listener, SUGGESTED.0, SUGGESTED.1, pressed).unwrap();
    let id = usize::try_from(kept.id).unwrap();
    drop(kept);
    listener.post(WM_HOTKEY, id).unwrap();
    settled(&listener);
    assert!(heard.try_recv().is_err());
}

#[test]
fn keys_another_has_are_refused_until_theyre_given_back() {
    let listener = Rc::new(Listener::start(Pretend::default()).unwrap());
    let again = || take(&listener, SUGGESTED.0, SUGGESTED.1, heard().0);
    let first = again().unwrap();
    assert_eq!(again().err(), Some(RegisterError::Taken));
    let (pressed, heard) = heard();
    assert!(take(&listener, SUGGESTED.0, SUGGESTED.1, pressed).is_err());
    assert_eq!(
        heard.recv_timeout(SOON),
        Err(mpsc::RecvTimeoutError::Disconnected),
        "whoever was refused isn't kept"
    );
    // As changing the shortcut does: given back, and at once taken again.
    drop(first);
    assert!(again().is_ok());
}

#[test]
fn a_listener_that_ends_gives_back_what_it_still_has() {
    let pretend = Pretend::default();
    let listener = Rc::new(Listener::start(pretend.clone()).unwrap());
    let _kept = take(&listener, SUGGESTED.0, SUGGESTED.1, heard().0).unwrap();
    assert_eq!(pretend.taken(), [SUGGESTED.1]);
    listener.post(WM_QUIT, 0).unwrap();
    eventually(|| pretend.taken().is_empty());
    let late = take(&listener, SUGGESTED.0, SUGGESTED.1, heard().0);
    assert!(matches!(late, Err(RegisterError::Failed(_))));
}

#[test]
fn keys_another_app_has_are_said_to_be_and_other_trouble_by_its_number() {
    let said = |code: u32| {
        refused(&Error::from_hresult(windows::core::HRESULT::from_win32(
            code,
        )))
    };
    assert_eq!(
        said(ERROR_HOTKEY_ALREADY_REGISTERED.0),
        RegisterError::Taken
    );
    assert_eq!(said(5), RegisterError::Failed("Windows error 5".into()));
}

#[test]
fn modifiers_become_windows_flags_and_a_key_held_down_is_one_press() {
    let suggested: Combination = "ctrl-shift-2".parse().unwrap();
    let flags_of = |m| flags(m).0;
    assert_eq!(flags_of(suggested.modifiers), 0x4006);
    let all = Modifiers {
        command: true,
        control: true,
        alt: true,
        shift: true,
    };
    assert_eq!(flags_of(all), 0x400F);
}

#[test]
fn this_keyboard_has_the_letters_and_digits_where_windows_puts_them() {
    let layout = HotKeys::default().layout();
    let suggested: Combination = "ctrl-shift-2".parse().unwrap();
    assert_eq!(layout.place_of(&suggested), Some(0x32));
    // However this keyboard writes it with Shift: @, " or something else.
    let shifted = types(0x32, true).unwrap();
    let ctrl = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    let pressed = layout.pressed(ctrl, &shifted).unwrap();
    assert!(pressed.modifiers.shift);
    assert_eq!(layout.place_of(&pressed), Some(0x32));
    let mut places = HashSet::new();
    for letter in 'a'..='z' {
        let place = layout.place(&letter.to_string()).unwrap();
        assert!(places.insert(place), "{letter} shares its key");
    }
}

/// With Ctrl+Alt+Shift; one for each test, as they run at the same time.
const F23: Place = 0x86;
const F24: Place = 0x87;

fn take_rare(listener: &Rc<Listener>, key: Place, pressed: Pressed) -> Result<Kept, RegisterError> {
    take(listener, HOT_KEY_MODIFIERS(0x4007), key, pressed)
}

#[test]
#[ignore = "takes Ctrl+Alt+Shift+F24 from the computer for a moment"]
fn windows_refuses_keys_somebody_has_until_theyre_given_back() {
    let start = || Rc::new(Listener::start(Windows).unwrap());
    let (ours, theirs) = (start(), start());
    let (pressed, heard) = heard();
    let kept = take_rare(&ours, F24, pressed).unwrap();
    let refused = |by| take_rare(by, F24, Arc::new(|| ())).err();
    assert_eq!(refused(&ours), Some(RegisterError::Taken));
    assert_eq!(refused(&theirs), Some(RegisterError::Taken));
    press(&kept);
    assert_eq!(heard.recv_timeout(SOON), Ok(()));
    drop(kept);
    settled(&ours);
    assert_eq!(refused(&theirs), None);
}

/// Set for the program that [`windows_has_the_keys_back_from_a_program_thats_stopped`]
/// starts: this one again.
const HOLD: &str = "YAPP_TEST_HOLDS_KEYS";

#[test]
#[ignore = "takes Ctrl+Alt+Shift+F23 from the computer for a moment"]
fn windows_has_the_keys_back_from_a_program_thats_stopped() {
    let listener = Rc::new(Listener::start(Windows).unwrap());
    if std::env::var_os(HOLD).is_some() {
        let _kept = take_rare(&listener, F23, heard().0).unwrap();
        println!("\nheld");
        // Until it's stopped, or whoever started it is gone.
        let _ = std::io::stdin().lines().next();
        return;
    }
    let name = "win::tests::windows_has_the_keys_back_from_a_program_thats_stopped";
    let mut program = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "--nocapture", name])
        .env(HOLD, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let said = BufReader::new(program.stdout.take().unwrap());
    assert!(said.lines().any(|line| line.unwrap() == "held"));
    assert_eq!(
        take_rare(&listener, F23, heard().0).err(),
        Some(RegisterError::Taken)
    );
    program.kill().unwrap();
    program.wait().unwrap();
    eventually(|| take_rare(&listener, F23, heard().0).is_ok());
}
