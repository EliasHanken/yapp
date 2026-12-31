//! For tests and for pictures of the app: a [`SpeechToText`] that hears made-up sound. Each
//! [`SOUND_OF_A_WORD`] samples that aren't silence are the next of the words it was given.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::{Heard, Language, Listening, NoSpeech, Readiness, SpeechToText, Words};
use crate::call::BoxFuture;

/// So much sound is a word: 100 ms at 16 kHz.
pub const SOUND_OF_A_WORD: usize = 1_600;

/// Cheap to clone: all clones are the same.
#[derive(Debug, Clone, Default)]
pub struct MadeUpSpeech(Arc<Mutex<State>>);

#[derive(Debug, Default)]
struct State {
    /// What it understands, a word at a time.
    says: Vec<String>,
    readiness: Option<Readiness>,
    /// What the person answers when they're asked.
    answer: Option<NoSpeech>,
    asked: usize,
    languages: Vec<Language>,
    chosen: Option<String>,
    /// How often it was to fetch a model.
    fetched: usize,
    /// Why it stops at the end, if it does.
    fails: Option<NoSpeech>,
    /// Why it stops as soon as it hears anything, if it does.
    breaks_off: Option<NoSpeech>,
    /// It has a mistake in it, which shows at the end.
    panics: bool,
    /// It hangs while it begins.
    hangs: bool,
    /// How many hang now.
    hanging: usize,
    /// The next look at whether it can is held back.
    holds_next_look: bool,
    /// One is held back now.
    look_is_held: bool,
    /// How many samples it heard in all, and how many of them weren't silence.
    heard: (usize, usize),
    /// How many are listening now.
    listening: usize,
}

impl MadeUpSpeech {
    /// It understands `words`, one after the other.
    pub fn saying(words: &str) -> Self {
        let made_up = MadeUpSpeech::default();
        made_up.says(words);
        made_up
    }

    pub fn says(&self, words: &str) {
        self.lock().says = words.split_whitespace().map(str::to_owned).collect();
    }

    /// Whether it can begin is `readiness` from now on.
    pub fn is(&self, readiness: Readiness) {
        self.lock().readiness = Some(readiness);
    }

    /// Asked, the person says no, because `why`.
    pub fn refuses(&self, why: NoSpeech) {
        self.lock().answer = Some(why);
    }

    /// It says at the end that it couldn't, because `why`.
    pub fn fails(&self, why: NoSpeech) {
        self.lock().fails = Some(why);
    }

    /// It breaks off while you speak, because `why`.
    pub fn breaks_off(&self, why: Option<NoSpeech>) {
        self.lock().breaks_off = why;
    }

    /// It hangs while it begins, for as long as this says so. Not for ever: a test that breaks
    /// off waits for it.
    pub fn hangs(&self, does: bool) {
        self.lock().hangs = does;
    }

    /// How many are hanging now.
    pub fn hanging(&self) -> usize {
        self.lock().hanging
    }

    /// The next look at whether it can sees how it stands, and comes back with that only after
    /// [`Self::lets_the_look_go`]. Not never: as with [`Self::hangs`].
    pub fn holds_the_next_look(&self) {
        self.lock().holds_next_look = true;
    }

    /// Whether a look is held back now.
    pub fn look_is_held(&self) -> bool {
        self.lock().look_is_held
    }

    pub fn lets_the_look_go(&self) {
        self.lock().look_is_held = false;
    }

    fn stands(&self) -> Readiness {
        self.lock().readiness.clone().unwrap_or_else(ready)
    }

    /// It has a mistake in it, which shows at the end.
    pub fn panics(&self, does: bool) {
        self.lock().panics = does;
    }

    /// It understands these languages.
    pub fn knows(&self, languages: Vec<Language>) {
        self.lock().languages = languages;
    }

    /// The language that was chosen last.
    pub fn chosen(&self) -> Option<String> {
        self.lock().chosen.clone()
    }

    /// How often it was to fetch a model.
    pub fn fetched(&self) -> usize {
        self.lock().fetched
    }

    /// How often the person was asked.
    pub fn asked(&self) -> usize {
        self.lock().asked
    }

    /// How many samples it was given that weren't silence.
    pub fn heard(&self) -> usize {
        self.lock().heard.1
    }

    /// Whether anyone is being listened to.
    pub fn is_listening(&self) -> bool {
        self.lock().listening > 0
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn ready() -> Readiness {
    Readiness::Ready {
        language: "English (United States)".into(),
    }
}

impl SpeechToText for MadeUpSpeech {
    fn readiness(&self) -> Readiness {
        let stands = self.stands();
        {
            let mut state = self.lock();
            if !std::mem::take(&mut state.holds_next_look) {
                return stands;
            }
            state.look_is_held = true;
        }
        for _ in 0..2_000 {
            if !self.look_is_held() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        stands
    }

    fn allow(&self) -> BoxFuture<'static, Result<(), NoSpeech>> {
        let mut state = self.lock();
        state.asked += 1;
        let answer = match state.answer.clone() {
            None => Ok(()),
            Some(why) => Err(why),
        };
        state.readiness = Some(match &answer {
            Ok(()) => ready(),
            Err(why) => Readiness::Not(why.clone()),
        });
        Box::pin(std::future::ready(answer))
    }

    fn languages(&self) -> Vec<Language> {
        self.lock().languages.clone()
    }

    fn choose(&self, language: Option<&str>) {
        self.lock().chosen = language.map(str::to_owned);
    }

    /// It's there at once.
    fn fetch(&self) -> BoxFuture<'static, Result<(), NoSpeech>> {
        let made_up = self.clone();
        Box::pin(async move {
            let mut state = made_up.lock();
            state.fetched += 1;
            state.readiness = None;
            Ok(())
        })
    }

    fn listen(&self, heard: Heard) -> Result<Box<dyn Listening>, NoSpeech> {
        self.lock().hanging += 1;
        for _ in 0..2_000 {
            if !self.lock().hangs {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.lock().hanging -= 1;
        match self.stands() {
            Readiness::Ready { .. } => {}
            Readiness::ToAsk => return Err(NoSpeech::NotAllowed),
            Readiness::ToFetch { .. } | Readiness::Fetching { .. } => {
                return Err(NoSpeech::NotThisLanguage);
            }
            Readiness::Not(why) => return Err(why),
        }
        self.lock().listening += 1;
        Ok(Box::new(Hearing {
            of: self.clone(),
            heard,
            sound: 0,
            said: 0,
        }))
    }
}

struct Hearing {
    of: MadeUpSpeech,
    heard: Heard,
    /// Samples that weren't silence.
    sound: usize,
    /// Words of it said so far.
    said: usize,
}

impl Hearing {
    fn words(&self) -> Words {
        let says = &self.of.lock().says;
        let count = self.sound.div_ceil(SOUND_OF_A_WORD).min(says.len());
        Words::new(says[..count].join(" "))
    }
}

impl Listening for Hearing {
    fn hear(&mut self, samples: &[f32], _: u32) {
        let sound = samples.iter().filter(|s| **s != 0.0).count();
        self.sound += sound;
        {
            let heard = &mut self.of.lock().heard;
            *heard = (heard.0 + samples.len(), heard.1 + sound);
        }
        if let Some(why) = self.of.lock().breaks_off.clone() {
            return self.heard.failed(why);
        }
        let words = self.words();
        let said = words.as_str().split_whitespace().count();
        if std::mem::replace(&mut self.said, said) != said {
            self.heard.words(words);
        }
    }

    fn finish(self: Box<Self>) -> BoxFuture<'static, Result<Words, NoSpeech>> {
        let (fails, panics) = {
            let state = self.of.lock();
            (state.fails.clone(), state.panics)
        };
        assert!(!panics, "a made-up mistake");
        let all = fails.map_or_else(|| Ok(self.words()), Err);
        Box::pin(std::future::ready(all))
    }
}

impl Drop for Hearing {
    fn drop(&mut self) {
        self.of.lock().listening -= 1;
    }
}
