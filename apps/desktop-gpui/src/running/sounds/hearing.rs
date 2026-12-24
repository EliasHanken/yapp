//! Hearing a sound for yourself, as loud as others would: one at a time, on your speakers and
//! never in a call. What a call you're in hears of you is off meanwhile, or it would come back
//! through your microphone.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, EventEmitter, Task};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{CallQuiet, SoundToPlay, StopSound};
use yapp_domain::SoundId;

/// How long the speakers may still play the last of it.
const LAST_OF_IT: Duration = Duration::from_millis(300);

/// Have the shell play this: whether anything may play is up to it.
pub(in crate::running) struct Hear(pub(in crate::running) SoundToPlay);

/// A view where you can hear one.
pub(super) trait Hears: EventEmitter<Hear> + Sized {
    fn hearing(&mut self) -> &mut Hearing;
    /// There was no file to play.
    fn not_heard(&mut self, why: String);
}

/// What you listen to now, if anything. Dropping it stops the sound.
#[derive(Default)]
pub(super) struct Hearing(Option<Now>);

struct Now {
    /// The sound of the list, or none for one that's being made.
    sound: Option<SoundId>,
    stop: StopSound,
    _task: Task<()>,
}

impl Drop for Now {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

impl Hearing {
    pub(super) fn is_on(&self) -> bool {
        self.0.is_some()
    }

    pub(super) fn is_of(&self, sound: SoundId) -> bool {
        self.0.as_ref().is_some_and(|now| now.sound == Some(sound))
    }

    pub(super) fn stop(&mut self) {
        self.0 = None;
    }

    /// Play the file `get` gives, which lasts for `length`, in the view that keeps this.
    pub(super) fn start<V: Hears>(
        &mut self,
        sound: Option<SoundId>,
        length: Duration,
        (rt, client): (&tokio::runtime::Handle, &ClientHandle),
        get: impl Future<Output = Result<Arc<[u8]>, String>> + Send + 'static,
        cx: &mut Context<V>,
    ) {
        let (stop, client, job) = (StopSound::default(), client.clone(), rt.spawn(get));
        let task = cx.spawn({
            let stop = stop.clone();
            async move |view, cx| {
                let file = job.await.unwrap_or_else(|e| Err(e.to_string()));
                let quiet = file
                    .is_ok()
                    .then(|| client.quiet_call(CallQuiet::Microphone));
                let playing = view.update(cx, |view, cx| match file {
                    Ok(file) => {
                        let volume = 1.0;
                        cx.emit(Hear(SoundToPlay { file, volume, stop }));
                        true
                    }
                    Err(why) => {
                        view.not_heard(why);
                        false
                    }
                });
                if playing.unwrap_or(false) {
                    cx.background_executor().timer(length + LAST_OF_IT).await;
                }
                drop(quiet);
                let _ = view.update(cx, |view, cx| {
                    view.hearing().stop();
                    cx.notify();
                });
            }
        });
        self.0 = Some(Now {
            sound,
            stop,
            _task: task,
        });
        cx.notify();
    }
}
