//! macOS 26's speech recognition, for the languages the older one can't do on the Mac itself, such
//! as Norwegian. Only Swift can call it, so it's in a small library beside the app
//! (`crates/media-livekit/swift/Speech.swift`, built by `scripts/speech-macos.sh`).
//!
//! The app doesn't link that library or Swift: it opens it here, on macOS 26 and later, from its
//! own bundle alone. On an older macOS, or without the library, as in a plain cargo build, there
//! are fewer languages and nothing else changes.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::mem::transmute;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;

use objc2_foundation::{NSBundle, NSOperatingSystemVersion, NSProcessInfo};
use tokio::sync::oneshot;
use yapp_client_core::call::BoxFuture;
use yapp_client_core::speech::{Listening, NoSpeech, Standing, Words};

use super::{Hears, lock};

/// Beside the app's own programs, in `Contents/Frameworks`.
const LIBRARY: &str = "libyapp_speech.dylib";
/// macOS answers at once whether it has a model; it asks another program of its own.
const ANSWERS_WITHIN: Duration = Duration::from_secs(5);
/// All functions of a library are found as it's opened, or it isn't.
const RTLD_NOW: c_int = 2;

type Said = extern "C" fn(*mut c_void, c_int);
type Understood = extern "C" fn(*mut c_void, *const c_char, c_int, c_int);

type Look = unsafe extern "C" fn(*const c_char, *mut c_void, Said);
type Begin = unsafe extern "C" fn(*const c_char, f64, *mut c_void, Understood) -> *mut c_void;
type Hear = unsafe extern "C" fn(*mut c_void, *const f32, isize);
type Of = unsafe extern "C" fn(*mut c_void);
/// What a function is before it has its signature.
type Found = NonNull<c_void>;

// SAFETY: as in dlfcn.h; both are in libSystem, which every program has.
unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// The library's functions, with the signatures in Speech.swift.
pub(super) struct Apple {
    look: Look,
    fetch: Look,
    begin: Begin,
    hear: Hear,
    finish: Of,
    let_go: Of,
}

/// It, if this Mac has what it takes.
pub(super) fn apple() -> Option<&'static Apple> {
    static APPLE: OnceLock<Option<Apple>> = OnceLock::new();
    APPLE.get_or_init(open).as_ref()
}

fn open() -> Option<Apple> {
    let oldest = NSOperatingSystemVersion {
        majorVersion: 26,
        minorVersion: 0,
        patchVersion: 0,
    };
    if !NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(oldest) {
        return None;
    }
    let beside = NSBundle::mainBundle().privateFrameworksPath()?.to_string();
    open_at(&format!("{beside}/{LIBRARY}"))
}

/// `path` is a whole one, to the library as `scripts/speech-macos.sh` built it.
fn open_at(path: &str) -> Option<Apple> {
    let path = CString::new(path).ok()?;
    // SAFETY: our own library, inside our own bundle, whose signature covers what's there. It runs
    // nothing as it's opened, and is never closed.
    let library = NonNull::new(unsafe { dlopen(path.as_ptr(), RTLD_NOW) })?;
    let find = |name: &CStr| {
        // SAFETY: the library is open.
        NonNull::new(unsafe { dlsym(library.as_ptr(), name.as_ptr()) })
    };
    // SAFETY: each function has the signature it's given here: Speech.swift says so, and both are
    // built from the same commit.
    unsafe {
        Some(Apple {
            look: transmute::<Found, Look>(find(c"yapp_speech_look")?),
            fetch: transmute::<Found, Look>(find(c"yapp_speech_fetch")?),
            begin: transmute::<Found, Begin>(find(c"yapp_speech_begin")?),
            hear: transmute::<Found, Hear>(find(c"yapp_speech_hear")?),
            finish: transmute::<Found, Of>(find(c"yapp_speech_finish")?),
            let_go: transmute::<Found, Of>(find(c"yapp_speech_drop")?),
        })
    }
}

impl Apple {
    /// How it stands with `language`; `None` if it isn't one of them. Fetches nothing.
    pub(super) fn standing(&self, language: &str) -> Option<Standing> {
        extern "C" fn looked(answer: *mut c_void, standing: c_int) {
            // SAFETY: the box made below, given back once.
            let answer = unsafe { Box::from_raw(answer.cast::<mpsc::Sender<c_int>>()) };
            let _ = answer.send(standing);
        }
        let language = CString::new(language).ok()?;
        let (sender, answer) = mpsc::channel::<c_int>();
        let sender = Box::into_raw(Box::new(sender)).cast();
        // SAFETY: the language is copied before this returns, and `looked` is called once.
        unsafe { (self.look)(language.as_ptr(), sender, looked) };
        match answer.recv_timeout(ANSWERS_WITHIN).ok()? {
            1 => Some(Standing::ToFetch),
            2 => Some(Standing::Fetching),
            3 => Some(Standing::Ready),
            _ => None,
        }
    }

    /// Has macOS fetch Apple's model for `language`.
    pub(super) fn fetch(&self, language: &str) -> BoxFuture<'static, Result<(), NoSpeech>> {
        extern "C" fn fetched(answer: *mut c_void, end: c_int) {
            // SAFETY: the box made below, given back once.
            let answer = unsafe { Box::from_raw(answer.cast::<oneshot::Sender<c_int>>()) };
            let _ = answer.send(end);
        }
        let Ok(language) = CString::new(language) else {
            return Box::pin(async { Err(NoSpeech::Failed) });
        };
        let (sender, answer) = oneshot::channel::<c_int>();
        let sender = Box::into_raw(Box::new(sender)).cast();
        // SAFETY: as in `standing`.
        unsafe { (self.fetch)(language.as_ptr(), sender, fetched) };
        Box::pin(async move {
            match answer.await {
                Ok(0) => Ok(()),
                _ => Err(NoSpeech::NotFetched),
            }
        })
    }

    /// Begins to listen for `language`. `hears` gets what's understood, and `end` how it ended.
    pub(super) fn listen(
        &'static self,
        language: &str,
        hears: Arc<Mutex<Hears>>,
        end: oneshot::Receiver<Result<Words, NoSpeech>>,
    ) -> Result<Box<dyn Listening>, NoSpeech> {
        let language = CString::new(language).map_err(|_| NoSpeech::Failed)?;
        Ok(Box::new(AppleListening {
            apple: self,
            language,
            hears,
            end,
            going: None,
        }))
    }
}

/// Called by the library from threads of its own, one call after the other.
extern "C" fn understood(turn: *mut c_void, text: *const c_char, done: c_int, end: c_int) {
    let turn = turn.cast::<Turn>();
    if text.is_null() {
        // SAFETY: the box made in `begins`, given back once: this is the last call, and no other
        // is under way (Speech.swift, `listen`).
        let turn = unsafe { Box::from_raw(turn) };
        return turn.now(|hears| hears.stretches_end(end == 0));
    }
    // SAFETY: the library has the box until its last call, and the text is valid until this
    // returns.
    let (turn, text) = unsafe { (&*turn, CStr::from_ptr(text)) };
    turn.now(|hears| hears.stretch(&text.to_string_lossy(), done == 1));
}

/// One time that the library listens, and where what it understands goes.
struct Turn {
    hears: Arc<Mutex<Hears>>,
    number: u32,
}

impl Turn {
    /// `says` it, unless the library has begun anew since.
    fn now(&self, says: impl FnOnce(&mut Hears)) {
        let mut hears = lock(&self.hears);
        if hears.turn == self.number {
            says(&mut hears);
        }
    }
}

struct AppleListening {
    apple: &'static Apple,
    language: CString,
    hears: Arc<Mutex<Hears>>,
    end: oneshot::Receiver<Result<Words, NoSpeech>>,
    /// Since the first sound, and how many samples of it are a second.
    going: Option<(Going, u32)>,
}

/// What the library listens with.
struct Going {
    apple: &'static Apple,
    it: *mut c_void,
}

// SAFETY: the library takes sound from any thread, one at a time, which `&mut` sees to.
unsafe impl Send for Going {}

impl Drop for Going {
    fn drop(&mut self) {
        // SAFETY: it came from `begin` and is let go of once.
        unsafe { (self.apple.let_go)(self.it) }
    }
}

impl AppleListening {
    fn begins(&self, rate: u32) -> Going {
        let number = lock(&self.hears).next_turn();
        let turn = Turn {
            hears: self.hears.clone(),
            number,
        };
        let turn = Box::into_raw(Box::new(turn)).cast();
        let (apple, language) = (self.apple, self.language.as_ptr());
        // SAFETY: the language is copied before this returns, and `understood` gives the box back
        // with the last call, which always comes.
        let it = unsafe { (apple.begin)(language, f64::from(rate), turn, understood) };
        Going { apple, it }
    }
}

impl Listening for AppleListening {
    fn hear(&mut self, samples: &[f32], rate: u32) {
        // From another device it may come at another rate: that's understood anew, after what was
        // understood until then.
        if self.going.as_ref().is_none_or(|(_, was)| *was != rate) {
            self.going = Some((self.begins(rate), rate));
        }
        if let Some((going, _)) = &self.going {
            let count = samples.len().cast_signed();
            // SAFETY: so many samples, copied before this returns.
            unsafe { (self.apple.hear)(going.it, samples.as_ptr(), count) }
        }
    }

    fn finish(self: Box<Self>) -> BoxFuture<'static, Result<Words, NoSpeech>> {
        let AppleListening { going, end, .. } = *self;
        let Some((going, _)) = going else {
            return Box::pin(async { Ok(Words::default()) });
        };
        // SAFETY: it's still held.
        unsafe { (going.apple.finish)(going.it) };
        Box::pin(async move {
            let words = end.await.unwrap_or(Err(NoSpeech::Failed));
            drop(going);
            words
        })
    }
}

#[cfg(test)]
mod tests {
    use yapp_client_core::speech::Heard;

    use super::*;

    /// The real library, with a language nobody has: so nothing is fetched, nothing is heard and
    /// macOS asks nobody. `scripts/speech-macos.sh` builds it; without it there's
    /// nothing to test.
    #[tokio::test]
    async fn the_library_answers_every_call_once() {
        let Ok(path) = std::env::var("YAPP_TEST_SPEECH_LIBRARY") else {
            return eprintln!("skipped: YAPP_TEST_SPEECH_LIBRARY isn't set");
        };
        let apple: &'static Apple = Box::leak(Box::new(open_at(&path).expect("it opens")));
        assert_eq!(apple.standing("xx"), None);
        assert_eq!(apple.fetch("xx").await, Err(NoSpeech::NotFetched));

        let listen = || {
            let (hears, end) = Hears::new(Heard::channel().0);
            let weak = Arc::downgrade(&hears);
            (apple.listen("xx", hears, end).expect("begins"), weak)
        };
        let (mut finished, hears) = listen();
        finished.hear(&[0.0; 480], 48_000);
        assert_eq!(finished.finish().await, Err(NoSpeech::Failed));
        // One that began anew ends once, as the second of them does.
        let (mut anew, both) = listen();
        anew.hear(&[0.0; 480], 48_000);
        anew.hear(&[0.0; 160], 16_000);
        assert_eq!(anew.finish().await, Err(NoSpeech::Failed));
        let (mut thrown_away, others) = listen();
        thrown_away.hear(&[0.0; 480], 48_000);
        drop(thrown_away);
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            if hears.strong_count() + both.strong_count() + others.strong_count() == 0 {
                return;
            }
        }
        panic!("the library kept what it was given");
    }

    #[test]
    fn words_of_a_turn_before_count_for_nothing() {
        let (hears, _end) = Hears::new(Heard::channel().0);
        let turn = |number| Turn {
            hears: hears.clone(),
            number,
        };
        let before = turn(lock(&hears).next_turn());
        before.now(|hears| hears.stretch("legg til", false));
        let now = turn(lock(&hears).next_turn());
        before.now(|hears| hears.stretch("legg til båten", true));
        before.now(|hears| hears.stretches_end(false));
        now.now(|hears| hears.stretch("en båt", false));
        assert_eq!(lock(&hears).so_far.all(), "legg til en båt");
        assert!(lock(&hears).done.is_some(), "it goes on");
    }
}
