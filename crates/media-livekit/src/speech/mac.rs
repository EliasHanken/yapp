//! macOS's own speech recognition (the Speech framework), on this Mac alone.
//!
//! By itself it may send the sound to Apple. It doesn't here: the request says it must not
//! (`requiresOnDeviceRecognition`), and it's only made with a recognizer that says it can do
//! without (`supportsOnDeviceRecognition`), because the first counts for nothing with one that
//! can't. Both are looked at on the very objects that then do the work ([`MacSpeech::listen`]).
//!
//! macOS asks the person once whether the app may ([`MacSpeech::allow`]), with the sentence in
//! `packaging/macos/Info.plist`. An app that asks without one is ended by macOS on the spot, so
//! that's looked for first.
//!
//! The classes are bound by hand: the few methods used here aren't worth another dependency.
//!
//! What it can't understand on the Mac itself, macOS 26 may ([`apple`]).
#![allow(unsafe_code)] // Objective-C APIs; each block says why it is sound.

mod apple;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use block2::RcBlock;
use objc2::rc::{Allocated, Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2::{AnyThread, extern_class, extern_methods, sel};
use objc2_avf_audio::{AVAudioCommonFormat, AVAudioFormat, AVAudioPCMBuffer};
use objc2_foundation::{
    NSBundle, NSError, NSLocale, NSObject, NSObjectProtocol, NSOperationQueue, NSString,
};
use tokio::sync::oneshot;
use yapp_client_core::call::BoxFuture;
use yapp_client_core::speech::{
    Heard, Language, Listening, NoSpeech, Readiness, SpeechToText, Standing, Words,
};

use super::so_far::SoFar;

/// Why the app wants it, in its Info.plist.
const USAGE: &str = "NSSpeechRecognitionUsageDescription";

#[link(name = "Speech", kind = "framework")]
unsafe extern "C" {}

/// What the person answered (`SFSpeechRecognizerAuthorizationStatus`).
mod status {
    pub(super) const NOT_ASKED: isize = 0;
    pub(super) const DENIED: isize = 1;
    pub(super) const RESTRICTED: isize = 2;
    pub(super) const ALLOWED: isize = 3;
}

type Answered = block2::DynBlock<dyn Fn(isize)>;
type Understood = block2::DynBlock<dyn Fn(*mut SFSpeechRecognitionResult, *mut NSError)>;

extern_class!(
    #[unsafe(super(NSObject))]
    struct SFSpeechRecognizer;
);

// SAFETY: the signatures are those in SFSpeechRecognizer.h (macOS 10.15).
impl SFSpeechRecognizer {
    extern_methods!(
        #[unsafe(method(authorizationStatus))]
        fn authorization_status() -> isize;

        #[unsafe(method(requestAuthorization:))]
        fn request_authorization(answered: &Answered);

        /// Nothing for a language macOS doesn't know at all.
        #[unsafe(method(initWithLocale:))]
        #[unsafe(method_family = init)]
        fn init_with_locale(this: Allocated<Self>, locale: &NSLocale) -> Option<Retained<Self>>;

        #[unsafe(method(supportsOnDeviceRecognition))]
        fn supports_on_device_recognition(&self) -> bool;

        #[unsafe(method(setQueue:))]
        fn set_queue(&self, queue: &NSOperationQueue);

        #[unsafe(method(recognitionTaskWithRequest:resultHandler:))]
        fn recognition_task(
            &self,
            request: &SFSpeechAudioBufferRecognitionRequest,
            understood: &Understood,
        ) -> Option<Retained<SFSpeechRecognitionTask>>;
    );
}

extern_class!(
    #[unsafe(super(NSObject))]
    struct SFSpeechAudioBufferRecognitionRequest;
);

// SAFETY: the signatures are those in SFSpeechRecognitionRequest.h.
impl SFSpeechAudioBufferRecognitionRequest {
    extern_methods!(
        #[unsafe(method(new))]
        #[unsafe(method_family = new)]
        fn new() -> Retained<Self>;

        #[unsafe(method(setRequiresOnDeviceRecognition:))]
        fn set_requires_on_device_recognition(&self, requires: bool);

        #[unsafe(method(requiresOnDeviceRecognition))]
        fn requires_on_device_recognition(&self) -> bool;

        #[unsafe(method(setShouldReportPartialResults:))]
        fn set_should_report_partial_results(&self, should: bool);

        /// macOS 13.
        #[unsafe(method(setAddsPunctuation:))]
        fn set_adds_punctuation(&self, adds: bool);

        #[unsafe(method(appendAudioPCMBuffer:))]
        fn append(&self, buffer: &AVAudioPCMBuffer);

        #[unsafe(method(endAudio))]
        fn end_audio(&self);
    );
}

extern_class!(
    #[unsafe(super(NSObject))]
    struct SFSpeechRecognitionTask;
);

// SAFETY: the signature is the one in SFSpeechRecognitionTask.h.
impl SFSpeechRecognitionTask {
    extern_methods!(
        #[unsafe(method(cancel))]
        fn cancel(&self);
    );
}

extern_class!(
    #[unsafe(super(NSObject))]
    struct SFSpeechRecognitionResult;
);

// SAFETY: the signatures are those in SFSpeechRecognitionResult.h.
impl SFSpeechRecognitionResult {
    extern_methods!(
        #[unsafe(method(bestTranscription))]
        fn best_transcription(&self) -> Retained<SFTranscription>;

        #[unsafe(method(isFinal))]
        fn is_final(&self) -> bool;

        /// There once a stretch of speech is done with. macOS 11.3.
        #[unsafe(method(speechRecognitionMetadata))]
        fn metadata(&self) -> Option<Retained<AnyObject>>;
    );
}

extern_class!(
    #[unsafe(super(NSObject))]
    struct SFTranscription;
);

// SAFETY: the signature is the one in SFTranscription.h.
impl SFTranscription {
    extern_methods!(
        #[unsafe(method(formattedString))]
        fn formatted_string(&self) -> Retained<NSString>;
    );
}

/// macOS's.
#[derive(Debug, Default)]
pub(super) struct MacSpeech {
    /// The language to understand, if one was chosen.
    chosen: Mutex<Option<String>>,
    /// The one that the app was told last ([`SpeechToText::readiness`]).
    said: Mutex<Option<String>>,
}

impl MacSpeech {
    /// The language it would understand now, and what does.
    fn language(&self) -> Result<(String, Does), NoSpeech> {
        let chosen = self.chosen.lock().unwrap_or_else(PoisonError::into_inner);
        let languages = does_what();
        let at = first(&languages, chosen.as_deref())?;
        languages
            .into_iter()
            .nth(at)
            .ok_or(NoSpeech::NotThisLanguage)
    }

    fn said(&self) -> MutexGuard<'_, Option<String>> {
        self.said.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What understands a language on this Mac.
enum Does {
    /// The older one, right away.
    Recognizer(Retained<SFSpeechRecognizer>),
    /// macOS 26's.
    Apple(&'static apple::Apple, Standing),
}

/// Another than `said`, which the app was told, isn't used before the person knows.
fn is_as_said(said: Option<&str>, language: &str) -> Result<(), NoSpeech> {
    match said.is_some_and(|said| said != language) {
        true => Err(NoSpeech::AnotherOne {
            language: named(language),
        }),
        false => Ok(()),
    }
}

trait Stands {
    fn standing(&self) -> Standing;
}

impl Stands for Does {
    fn standing(&self) -> Standing {
        match self {
            Does::Recognizer(_) => Standing::Ready,
            Does::Apple(_, standing) => *standing,
        }
    }
}

/// The person's languages this Mac can understand by itself, in their order.
fn does_what() -> Vec<(String, Does)> {
    let preferred = NSLocale::preferredLanguages();
    let preferred: Vec<String> = preferred.iter().map(|one| one.to_string()).collect();
    let does = |language: &String| {
        let does = match recognizer(language) {
            Some(recognizer) => Does::Recognizer(recognizer),
            None => {
                let apple = apple::apple()?;
                Does::Apple(apple, apple.standing(language)?)
            }
        };
        Some((language.clone(), does))
    };
    languages(&preferred).iter().filter_map(does).collect()
}

/// Which of `languages` it is: the chosen one, and no other if that isn't there; with none chosen
/// the first that needs nothing fetched, else the first.
fn first<D: Stands>(languages: &[(String, D)], chosen: Option<&str>) -> Result<usize, NoSpeech> {
    if languages.is_empty() {
        return Err(NoSpeech::NotThisLanguage);
    }
    let mut each = languages.iter();
    match chosen {
        Some(chosen) => {
            let at = each.position(|(one, _)| one == chosen);
            at.ok_or(NoSpeech::NotTheChosenOne)
        }
        None => {
            let ready = each.position(|(_, does)| does.standing() == Standing::Ready);
            Ok(ready.unwrap_or_default())
        }
    }
}

impl SpeechToText for MacSpeech {
    fn readiness(&self) -> Readiness {
        autoreleasepool(|_| {
            if !says_why() {
                return Readiness::Not(NoSpeech::NotHere);
            }
            let status = SFSpeechRecognizer::authorization_status();
            if let Err(why) = allowed(status)
                && status != status::NOT_ASKED
            {
                return Readiness::Not(why);
            }
            // Before the question: nobody is asked for what can't be done anyway.
            let (language, does) = match self.language() {
                Ok(it) => it,
                Err(why) => return Readiness::Not(why),
            };
            *self.said() = Some(language.clone());
            if status == status::NOT_ASKED {
                return Readiness::ToAsk;
            }
            let language = named(&language);
            match does.standing() {
                Standing::Ready => Readiness::Ready { language },
                Standing::ToFetch => Readiness::ToFetch { language },
                Standing::Fetching => Readiness::Fetching { language },
            }
        })
    }

    fn languages(&self) -> Vec<Language> {
        if !says_why() {
            return Vec::new();
        }
        autoreleasepool(|_| {
            let all = does_what().into_iter();
            all.map(|(id, does)| Language {
                name: named(&id),
                id,
                standing: does.standing(),
            })
            .collect()
        })
    }

    fn choose(&self, language: Option<&str>) {
        let mut chosen = self.chosen.lock().unwrap_or_else(PoisonError::into_inner);
        *chosen = language.map(str::to_owned);
    }

    fn fetch(&self) -> BoxFuture<'static, Result<(), NoSpeech>> {
        if !says_why() {
            return Box::pin(async { Err(NoSpeech::NotHere) });
        }
        match self.language() {
            Ok((language, Does::Apple(apple, _))) => apple.fetch(&language),
            Ok((_, Does::Recognizer(_))) => Box::pin(async { Ok(()) }),
            Err(why) => Box::pin(async { Err(why) }),
        }
    }

    fn allow(&self) -> BoxFuture<'static, Result<(), NoSpeech>> {
        if !says_why() {
            return Box::pin(async { Err(NoSpeech::NotHere) });
        }
        let (sender, answer) = oneshot::channel();
        let sender = Mutex::new(Some(sender));
        let answered = RcBlock::new(move |status: isize| {
            let sender = sender.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(sender) = sender {
                let _ = sender.send(allowed(status));
            }
        });
        SFSpeechRecognizer::request_authorization(&answered);
        Box::pin(async move { answer.await.unwrap_or(Err(NoSpeech::Failed)) })
    }

    fn listen(&self, heard: Heard) -> Result<Box<dyn Listening>, NoSpeech> {
        autoreleasepool(|_| {
            if !says_why() {
                return Err(NoSpeech::NotHere);
            }
            allowed(SFSpeechRecognizer::authorization_status())?;
            let (language, does) = self.language()?;
            is_as_said(self.said().as_deref(), &language)?;
            let recognizer = match does {
                Does::Recognizer(recognizer) => recognizer,
                // It never leaves the Mac this way: there's nothing to say or to check.
                Does::Apple(apple, Standing::Ready) => {
                    let (hears, end) = Hears::new(heard);
                    return apple.listen(&language, hears, end);
                }
                Does::Apple(..) => return Err(NoSpeech::NotThisLanguage),
            };
            // Its own, as the main one waits for whatever the app draws.
            let queue = NSOperationQueue::new();
            queue.setMaxConcurrentOperationCount(1);
            recognizer.set_queue(&queue);
            let (hears, end) = Hears::new(heard);
            Ok(Box::new(MacListening {
                going: Going::begins(recognizer, queue, &hears)?,
                hears,
                end,
                format: None,
            }) as Box<dyn Listening>)
        })
    }
}

/// Whether the app may, by what the person answered.
fn allowed(status: isize) -> Result<(), NoSpeech> {
    match status {
        status::ALLOWED => Ok(()),
        status::DENIED | status::NOT_ASKED => Err(NoSpeech::NotAllowed),
        status::RESTRICTED => Err(NoSpeech::Restricted),
        _ => Err(NoSpeech::Failed),
    }
}

/// Whether the app says what it wants it for. A test or a program without a bundle doesn't.
fn says_why() -> bool {
    let key = NSString::from_str(USAGE);
    NSBundle::mainBundle()
        .objectForInfoDictionaryKey(&key)
        .is_some()
}

/// The older recognizer for `language`, if it can do that on this Mac.
fn recognizer(language: &str) -> Option<Retained<SFSpeechRecognizer>> {
    let locale = NSLocale::localeWithLocaleIdentifier(&NSString::from_str(language));
    let it = SFSpeechRecognizer::init_with_locale(SFSpeechRecognizer::alloc(), &locale)?;
    it.supports_on_device_recognition().then_some(it)
}

/// What to try for someone whose languages are `preferred`, best first. Any English does for
/// another: most Macs have the American one alone.
fn languages(preferred: &[String]) -> Vec<String> {
    let mut languages = Vec::new();
    for one in preferred {
        let english = one.split(['-', '_']).next() == Some("en");
        let american = english.then(|| "en-US".to_owned());
        for one in [Some(one.clone()), american].into_iter().flatten() {
            if !languages.contains(&one) {
                languages.push(one);
            }
        }
    }
    languages
}

/// `language` as the person calls it.
fn named(language: &str) -> String {
    let id = NSString::from_str(language);
    let name = NSLocale::currentLocale().localizedStringForLocaleIdentifier(&id);
    name.to_string()
}

/// What macOS works with while it listens.
struct Going {
    request: Retained<SFSpeechAudioBufferRecognitionRequest>,
    task: Retained<SFSpeechRecognitionTask>,
    recognizer: Retained<SFSpeechRecognizer>,
    queue: Retained<NSOperationQueue>,
}

impl Going {
    /// Begins, or begins anew after what `hears` has already.
    fn begins(
        recognizer: Retained<SFSpeechRecognizer>,
        queue: Retained<NSOperationQueue>,
        hears: &Arc<Mutex<Hears>>,
    ) -> Result<Going, NoSpeech> {
        let request = SFSpeechAudioBufferRecognitionRequest::new();
        request.set_should_report_partial_results(true);
        if request.respondsToSelector(sel!(setAddsPunctuation:)) {
            request.set_adds_punctuation(true);
        }
        request.set_requires_on_device_recognition(true);
        // On these two and right before it begins: whatever changed since, the sound stays.
        let stays =
            request.requires_on_device_recognition() && recognizer.supports_on_device_recognition();
        if !stays {
            return Err(NoSpeech::NotThisLanguage);
        }
        let turn = lock(hears).next_turn();
        let into = hears.clone();
        let understood = RcBlock::new(
            move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
                // SAFETY: macOS gives each of them valid for as long as the block runs, or null.
                let (result, error) = unsafe { (result.as_ref(), error.as_ref()) };
                let mut hears = lock(&into);
                if hears.turn == turn {
                    hears.understood(result, error);
                }
            },
        );
        let task = recognizer.recognition_task(&request, &understood);
        Ok(Going {
            request,
            task: task.ok_or(NoSpeech::Failed)?,
            recognizer,
            queue,
        })
    }
}

// SAFETY: sound is appended to a request from whatever thread records it, by the framework's
// design, and a task is ended from any. Only one thread at a time has a `Going`.
unsafe impl Send for Going {}

impl Drop for Going {
    /// Thrown away, or done already: then it does nothing.
    fn drop(&mut self) {
        self.task.cancel();
    }
}

struct MacListening {
    going: Going,
    hears: Arc<Mutex<Hears>>,
    end: oneshot::Receiver<Result<Words, NoSpeech>>,
    /// What the sound came as last, for macOS.
    format: Option<(u32, Format)>,
}

struct Format(Retained<AVAudioFormat>);

// SAFETY: a format never changes once it's made.
unsafe impl Send for Format {}

impl MacListening {
    /// After a pause that macOS took for the end, or when the sound comes from another device: it
    /// doesn't take a second format.
    fn begins_anew(&mut self) {
        let (recognizer, queue) = (self.going.recognizer.clone(), self.going.queue.clone());
        match Going::begins(recognizer, queue, &self.hears) {
            Ok(going) => self.going = going,
            Err(why) => {
                let mut hears = lock(&self.hears);
                hears.heard.failed(why.clone());
                hears.ends(Err(why));
            }
        }
    }
}

impl Listening for MacListening {
    fn hear(&mut self, samples: &[f32], rate: u32) {
        let is_other = self.format.as_ref().is_some_and(|(was, _)| *was != rate);
        if is_other || lock(&self.hears).paused {
            self.begins_anew();
        }
        if self.format.is_none() || is_other {
            self.format = mono(rate).map(|format| (rate, Format(format)));
        }
        if let Some((_, Format(format))) = &self.format
            && let Some(buffer) = buffer(samples, format)
        {
            self.going.request.append(&buffer);
        }
    }

    fn finish(self: Box<Self>) -> BoxFuture<'static, Result<Words, NoSpeech>> {
        let MacListening {
            going, hears, end, ..
        } = *self;
        lock(&hears).finishes();
        going.request.end_audio();
        Box::pin(async move {
            let words = end.await.unwrap_or(Err(NoSpeech::Failed));
            drop(going);
            words
        })
    }
}

fn mono(rate: u32) -> Option<Retained<AVAudioFormat>> {
    // SAFETY: a plain initializer. It gives nothing for what can't be.
    unsafe {
        AVAudioFormat::initWithCommonFormat_sampleRate_channels_interleaved(
            AVAudioFormat::alloc(),
            AVAudioCommonFormat::PCMFormatFloat32,
            f64::from(rate),
            1,
            false,
        )
    }
}

fn buffer(samples: &[f32], format: &AVAudioFormat) -> Option<Retained<AVAudioPCMBuffer>> {
    let length = u32::try_from(samples.len()).ok().filter(|n| *n > 0)?;
    // SAFETY: `format` is PCM of one channel of floats ([`mono`]), so the buffer has one pointer,
    // to room for `length` of them, and nothing else has the buffer yet.
    unsafe {
        let buffer = AVAudioPCMBuffer::initWithPCMFormat_frameCapacity(
            AVAudioPCMBuffer::alloc(),
            format,
            length,
        )?;
        buffer.setFrameLength(length);
        let channels = buffer.floatChannelData();
        if channels.is_null() {
            return None;
        }
        let into = (*channels).as_ptr();
        std::ptr::copy_nonoverlapping(samples.as_ptr(), into, samples.len());
        Some(buffer)
    }
}

/// What macOS says goes in here, one after the other.
struct Hears {
    so_far: SoFar,
    heard: Heard,
    /// Until it's over.
    done: Option<oneshot::Sender<Result<Words, NoSpeech>>>,
    /// All was said: what comes now is the end of it.
    finishing: bool,
    /// How often macOS began. What it says of a time before counts for nothing.
    turn: u32,
    /// macOS stopped by itself, as it does when nobody speaks for a while. With the next sound it
    /// begins again.
    paused: bool,
}

fn lock(hears: &Mutex<Hears>) -> MutexGuard<'_, Hears> {
    hears.lock().unwrap_or_else(PoisonError::into_inner)
}

type End = oneshot::Receiver<Result<Words, NoSpeech>>;

impl Hears {
    /// macOS begins, or begins anew: what it understood until now stays.
    fn next_turn(&mut self) -> u32 {
        self.so_far.says("", true);
        self.paused = false;
        self.turn += 1;
        self.turn
    }

    fn finishes(&mut self) {
        self.finishing = true;
        if self.paused {
            let words = Words::new(self.so_far.all());
            self.ends(Ok(words));
        }
    }

    /// One that says what it hears to `heard`, and how it ends to what's given back.
    fn new(heard: Heard) -> (Arc<Mutex<Hears>>, End) {
        let (done, end) = oneshot::channel();
        let hears = Hears {
            so_far: SoFar::default(),
            heard,
            done: Some(done),
            finishing: false,
            turn: 0,
            paused: false,
        };
        (Arc::new(Mutex::new(hears)), end)
    }

    /// macOS 26's: the next stretch of it is `text` so far.
    fn stretch(&mut self, text: &str, done: bool) {
        if self.done.is_some() {
            self.so_far.goes_on(text, done);
            self.heard.words(Words::new(self.so_far.all()));
        }
    }

    /// And that was the last, or it broke off.
    fn stretches_end(&mut self, well: bool) {
        if self.done.is_none() {
            return;
        }
        if well {
            return self.ends(Ok(Words::new(self.so_far.all())));
        }
        tracing::warn!("macOS stopped turning speech into text");
        self.heard.failed(NoSpeech::Failed);
        self.ends(Err(NoSpeech::Failed));
    }

    fn understood(&mut self, result: Option<&SFSpeechRecognitionResult>, error: Option<&NSError>) {
        if let Some(result) = result {
            let knows = result.respondsToSelector(sel!(speechRecognitionMetadata));
            let last = result.is_final();
            let done = last || (knows && result.metadata().is_some());
            let text = result.best_transcription().formatted_string().to_string();
            self.says(&text, done, last);
        }
        if let Some(error) = error {
            self.breaks_off(&error.domain().to_string(), error.code());
        }
    }

    fn says(&mut self, text: &str, done: bool, last: bool) {
        if self.done.is_none() {
            return;
        }
        self.so_far.says(text, done);
        let words = Words::new(self.so_far.all());
        self.heard.words(words.clone());
        match (last, self.finishing) {
            (true, true) => self.ends(Ok(words)),
            (true, false) => self.paused = true,
            (false, _) => {}
        }
    }

    fn breaks_off(&mut self, domain: &str, code: isize) {
        // Also what comes of throwing it away, or after the last word.
        if self.done.is_none() || self.paused {
            return;
        }
        let Some(why) = why(domain, code) else {
            // Silence is no mistake: what came before counts, and you may go on.
            if self.finishing {
                let words = Words::new(self.so_far.all());
                self.ends(Ok(words));
            }
            self.paused = true;
            return;
        };
        // Never its description: nobody promises that it has no word in it.
        tracing::warn!(domain, code, "macOS stopped turning speech into text");
        self.heard.failed(why.clone());
        self.ends(Err(why));
    }

    fn ends(&mut self, how: Result<Words, NoSpeech>) {
        if let Some(done) = self.done.take() {
            let _ = done.send(how);
        }
    }
}

/// What macOS means by an error; `None`: it heard nobody speak. The numbers aren't in Apple's
/// documentation, so one that's unknown is only [`NoSpeech::Failed`].
fn why(domain: &str, code: isize) -> Option<NoSpeech> {
    match (domain, code) {
        ("kAFAssistantErrorDomain", 1110) => None,
        ("kLSRErrorDomain", 201) | ("kAFAssistantErrorDomain", 1101) => {
            Some(NoSpeech::DictationOff)
        }
        ("kAFAssistantErrorDomain", 1700) => Some(NoSpeech::NotAllowed),
        _ => Some(NoSpeech::Failed),
    }
}

/// Nothing here may ask for the permission or begin to listen.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_that_doesnt_say_why_never_asks_and_never_begins() {
        assert!(!says_why(), "a test has no Info.plist");
        let not_here = NoSpeech::NotHere;
        let speech = MacSpeech::default();
        assert_eq!(speech.readiness(), Readiness::Not(not_here));
        assert!(speech.languages().is_empty());
        assert!(apple::apple().is_none(), "and has no library beside it");
    }

    #[test]
    fn only_a_yes_lets_it_begin() {
        assert_eq!(allowed(status::ALLOWED), Ok(()));
        for status in [status::NOT_ASKED, status::DENIED, status::RESTRICTED, 4, -1] {
            assert!(allowed(status).is_err(), "{status}");
        }
    }

    #[test]
    fn your_languages_are_tried_in_your_order() {
        let of = |preferred: &[&str]| {
            let preferred: Vec<String> = preferred.iter().map(|&one| one.to_owned()).collect();
            languages(&preferred)
        };
        assert_eq!(of(&["en-US", "nb-NO"]), ["en-US", "nb-NO"]);
        assert_eq!(of(&["nb-NO", "en-GB"]), ["nb-NO", "en-GB", "en-US"]);
        assert_eq!(of(&["nb-NO"]), ["nb-NO"], "English isn't what they speak");
        assert!(of(&[]).is_empty());
    }

    #[test]
    fn sound_gets_into_macos_s_own_buffer_whole() {
        let format = mono(48_000).expect("a format");
        let samples: Vec<f32> = (0_u16..480).map(|n| f32::from(n) / 480.0).collect();
        let buffer = buffer(&samples, &format).expect("a buffer");
        // SAFETY: one channel of `frameLength` floats, as made.
        let got = unsafe {
            assert_eq!(buffer.frameLength(), 480);
            std::slice::from_raw_parts((*buffer.floatChannelData()).as_ptr(), 480)
        };
        assert_eq!(got, samples);
        assert!(super::buffer(&[], &format).is_none());
        assert!(mono(0).is_none_or(|format| super::buffer(&[], &format).is_none()));
    }

    fn hears() -> (Hears, End) {
        let (hears, end) = Hears::new(Heard::channel().0);
        let hears = Arc::into_inner(hears).expect("the only one");
        (hears.into_inner().expect("whole"), end)
    }

    impl Stands for Standing {
        fn standing(&self) -> Standing {
            *self
        }
    }

    #[test]
    fn a_language_you_chose_is_never_changed_for_another() {
        let of = |standing: Standing, language: &str| (language.to_owned(), standing);
        let both = [of(Standing::ToFetch, "nb-NO"), of(Standing::Ready, "en-US")];
        assert_eq!(first(&both, None), Ok(1), "it can begin at once");
        assert_eq!(first(&both, Some("nb-NO")), Ok(0));
        let gone = first(&both, Some("sv-SE"));
        assert_eq!(gone, Err(NoSpeech::NotTheChosenOne));
        assert_eq!(first(&both[..1], None), Ok(0));
        assert_eq!(first::<Standing>(&[], None), Err(NoSpeech::NotThisLanguage));
    }

    #[test]
    fn another_language_than_was_said_is_named_first() {
        assert_eq!(is_as_said(None, "en-US"), Ok(()));
        assert_eq!(is_as_said(Some("en-US"), "en-US"), Ok(()));
        let changed = is_as_said(Some("nb-NO"), "en-US").expect_err("it changed");
        let why = changed.to_string();
        assert!(
            why.contains(&format!("understands {} now", named("en-US"))),
            "{why}"
        );
    }

    #[test]
    fn stretches_come_one_after_the_other_and_a_break_keeps_nothing() {
        let (mut one, mut end) = hears();
        one.stretch("legg til", false);
        one.stretch("legg til båten", true);
        one.stretch("nå", false);
        one.stretches_end(true);
        assert_eq!(end.try_recv(), Ok(Ok(Words::new("legg til båten nå"))));
        let (mut one, mut end) = hears();
        one.stretch("legg", false);
        one.stretches_end(false);
        assert_eq!(end.try_recv(), Ok(Err(NoSpeech::Failed)));
    }

    #[test]
    fn silence_at_the_end_keeps_what_was_said_and_any_other_error_doesnt() {
        let silence = ("kAFAssistantErrorDomain", 1110);
        let (mut one, mut end) = hears();
        one.says("add the boat", false, false);
        one.finishes();
        one.breaks_off(silence.0, silence.1);
        assert_eq!(end.try_recv(), Ok(Ok(Words::new("add the boat"))));

        let (mut one, mut end) = hears();
        one.finishes();
        one.breaks_off(silence.0, silence.1);
        assert_eq!(end.try_recv(), Ok(Ok(Words::default())), "nothing at all");

        let (mut one, mut end) = hears();
        one.says("add the", false, false);
        one.breaks_off("kLSRErrorDomain", 201);
        assert_eq!(end.try_recv(), Ok(Err(NoSpeech::DictationOff)));
        // What comes of it afterwards changes nothing.
        one.says("add the boat", true, true);
        one.breaks_off("kAFAssistantErrorDomain", 216);
    }

    /// Nobody speaks for a while, or macOS takes a pause for the end, with the key still down.
    #[test]
    fn a_pause_before_you_let_go_is_neither_a_failure_nor_the_end() {
        let pauses: [fn(&mut Hears); 2] = [
            |one| one.breaks_off("kAFAssistantErrorDomain", 1110),
            |one| one.says("add the boat", true, true),
        ];
        for pause in pauses {
            let (mut one, mut end) = hears();
            one.says("add the boat", false, false);
            pause(&mut one);
            // What comes of its having stopped.
            one.breaks_off("kAFAssistantErrorDomain", 216);
            assert!(one.paused && end.try_recv().is_err(), "it goes on");
            one.next_turn();
            one.says("and a sea", false, false);
            one.finishes();
            one.says("and a sea", true, true);
            let all = Words::new("add the boat and a sea");
            assert_eq!(end.try_recv(), Ok(Ok(all)));
        }
        let (mut one, mut end) = hears();
        one.says("add the boat", true, true);
        one.finishes();
        assert_eq!(end.try_recv(), Ok(Ok(Words::new("add the boat"))));
    }
}
