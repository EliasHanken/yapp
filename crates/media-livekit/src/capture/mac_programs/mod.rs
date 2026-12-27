//! The sound of one program on macOS, from a tap of Core Audio's
//! (`AudioHardwareCreateProcessTap`, promised from macOS 14.4): the program goes on playing for
//! the person, and we get a copy. The founder chose it over the system's picker after two trials
//! (docs/plans/2026-12-26-listen-together.md, section 4).
//!
//! - [`whose`]: which programs play, and whose a process is: a browser plays from a helper.
//! - [`tap`]: the capturing: what is made and let go of, and what is looked after meanwhile
//!   (the program quits, the output changes, the computer slept, nothing comes).
//! - [`came`]: what comes, from Core Audio's own thread, which mustn't be held up, to ours.
//! - [`form`]: that, as the call takes it.
//! - `core`: Core Audio itself, behind [`Mac`]. All that is unsafe is there and in [`places`],
//!   where that thread finds who hears.
//!
//! All but `core` runs in tests against a pretend Mac, on every platform: no test makes a tap,
//! lists the programs of the computer it runs on, or has the Mac ask anything.
//!
//! The first time in its life that this app starts such a tap, macOS asks the person whether it
//! may record the computer's sound (`NSAudioCaptureUsageDescription`, packaging/macos/Info.plist).
//! There is no way to ask macOS how that stands, and a refusal is no error, only silence: that is
//! [`Unheard::NothingComes`](yapp_client_core::call::Unheard).

mod came;
#[cfg(target_os = "macos")]
mod core;
mod form;
mod places;
#[cfg(test)]
mod pretend;
mod tap;
mod whose;

use std::fmt;
#[cfg(target_os = "macos")]
use std::sync::Arc;

#[cfg(target_os = "macos")]
use yapp_client_core::call::ProgramSound;

#[cfg(target_os = "macos")]
use super::sound::SoundSource;
use whose::App;

/// The programs that have a sound on now, by name, but never us.
#[cfg(target_os = "macos")]
pub(super) fn playing() -> Vec<ProgramSound> {
    whose::playing(&core::CoreAudio)
}

/// The sound of the one that [`playing`] gave that `id`.
#[cfg(target_os = "macos")]
pub(super) fn sound_of(id: u64) -> Arc<dyn SoundSource> {
    Arc::new(tap::ProgramTap::new(Arc::new(core::CoreAudio), id))
}

/// For the trial on a real Mac (`examples/program_sound.rs`): a tap as a capture makes it, which
/// nobody looks after. So it can be seen that nothing gets into it once its program has quit.
#[cfg(all(target_os = "macos", feature = "testing"))]
pub struct HeldTap(tap::Following<core::CoreAudio>);

#[cfg(all(target_os = "macos", feature = "testing"))]
impl HeldTap {
    /// Of the program that goes by `id`, as for [`sound_of`].
    pub fn of(id: u64) -> Result<Self, super::CaptureError> {
        let (nowhere, _) = super::SoundOut::channel(|_| {});
        let now = std::time::Instant::now();
        tap::Following::begin(Arc::new(core::CoreAudio), id, nowhere, now).map(HeldTap)
    }

    /// How many pieces came with something to hear.
    pub fn heard(&self) -> u64 {
        self.0.heard()
    }
}

/// Core Audio's number for a thing of its own: a process, a tap, a device.
type Object = u32;

/// A process that Core Audio knows, as it has to do with sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Process {
    object: Object,
    pid: i32,
}

/// What the system says of a process.
#[derive(Debug, Clone, Default)]
struct About {
    /// The path of what it runs.
    file: Option<String>,
    /// It's an app of its own, with a place in the Dock, and nobody's helper.
    is_app: bool,
    /// The bundle ID it goes by, such as `com.apple.Music`, if it's an app to the system at all.
    bundle: Option<String>,
}

/// What the system says of an app that is open.
#[derive(Debug, Clone, Default)]
struct Open {
    name: Option<String>,
}

/// Where this computer plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Output {
    device: Object,
    rate: u32,
    /// Muted, or turned all the way down.
    off: bool,
}

#[derive(Debug, Clone)]
struct Tapped {
    tap: Object,
    /// Its lasting name, by which a device takes it in.
    uid: String,
}

/// A piece of sound: samples from -1 to 1 of `channels` channels in turn.
#[derive(Debug, Clone, Copy)]
struct Part<'a> {
    channels: usize,
    samples: &'a [f32],
}

impl Part<'_> {
    #[cfg(target_os = "macos")]
    const NONE: Self = Part {
        channels: 0,
        samples: &[],
    };
}

/// Hears each piece as it comes, on a thread of the system's that must never be held up: no
/// waiting, and nothing allocated or freed. The channels of one piece may come in several parts.
type Hear = Box<dyn FnMut(&[Part<'_>]) + Send>;

/// The system wouldn't do something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Refused {
    what: &'static str,
    /// What it answered.
    status: i32,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "macOS refused {} ({})", self.what, self.status)
    }
}

/// What is asked of macOS, each a call or two there: Core Audio, or a pretend one in tests.
trait Mac: Send + Sync + 'static {
    /// What a tap is to be like, before there is one.
    type Plan;

    /// Reads a device; let go of with [`Self::end`].
    type Reader: Send;

    /// The process we are.
    fn us(&self) -> i32;

    /// The processes that have to do with sound now.
    fn processes(&self) -> Vec<Process>;

    /// Whether a process has a sound on.
    fn plays(&self, process: Object) -> bool;

    fn about(&self, pid: i32) -> About;

    /// The bundle ID of the app that lies at `path`, as it says itself there now.
    fn bundle_at(&self, path: &str) -> Option<String>;

    /// `None` if that app isn't open.
    fn open(&self, app: &App) -> Option<Open>;

    /// Where the computer plays now, if anywhere.
    fn output(&self) -> Option<Output>;

    /// A copy of what `processes` play, mixed down to left and right, which only this app sees
    /// and which leaves them playing.
    fn plan_tap(&self, processes: &[Object]) -> Result<Self::Plan, Refused>;

    /// Whether such a tap would go on by bundle ID: once a process of it has ended, it takes in
    /// the next that starts with the same one, whatever that is. `None` on a macOS that has no
    /// such thing (it came with 26).
    fn goes_by_bundle(&self, plan: &Self::Plan) -> Option<bool>;

    /// Have it not do that.
    fn only_these(&self, plan: &mut Self::Plan);

    fn make_tap(&self, plan: Self::Plan) -> Result<Tapped, Refused>;

    fn drop_tap(&self, tap: Object);

    /// A device to read a tap from, which only this app sees.
    fn make_device(&self, tap: &Tapped) -> Result<Object, Refused>;

    fn drop_device(&self, device: Object);

    /// In samples a second, as the device gives what it reads from the tap now.
    fn rate(&self, device: Object, tap: Object) -> Option<u32>;

    fn read(&self, device: Object, hear: Hear) -> Result<Self::Reader, Refused>;

    /// Have the device run. The first time ever, macOS asks the person.
    fn begin(&self, device: Object, reader: &Self::Reader) -> Result<(), Refused>;

    /// Stop it, whether or not it began, and forget its reader.
    fn end(&self, device: Object, reader: Self::Reader);
}
