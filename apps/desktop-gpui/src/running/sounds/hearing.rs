//! Hearing a sound for yourself, as loud as others would: one at a time, on your speakers and
//! never in a call. What a call you're in hears of you is off meanwhile, or it would come back
//! through your microphone (`soundboard::hear`).

use std::future::Future;
use std::sync::Arc;

use gpui::{Context, Task};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{SoundToPlay, StopSound};
use yapp_domain::SoundId;

/// A view where you can hear one.
pub(super) trait Hears: Sized + 'static {
    fn hearing(&mut self) -> &mut Hearing;
    /// It couldn't be heard, and why.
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

    /// Play the file `get` gives, in the view that keeps this.
    pub(super) fn start<V: Hears>(
        &mut self,
        sound: Option<SoundId>,
        (rt, client): (&tokio::runtime::Handle, &ClientHandle),
        get: impl Future<Output = Result<Arc<[u8]>, String>> + Send + 'static,
        cx: &mut Context<V>,
    ) {
        let (stop, client) = (StopSound::default(), client.clone());
        let playing = rt.spawn({
            let stop = stop.clone();
            async move {
                let file = get.await?;
                if stop.is_stopped() {
                    return Ok(());
                }
                let volume = 1.0;
                let heard = crate::soundboard::hear(&client, SoundToPlay { file, volume, stop });
                (heard.await).map_err(|e| format!("The sound couldn't be played: {e}."))
            }
        });
        let task = cx.spawn(async move |view, cx| {
            let end = playing.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = view.update(cx, |view, cx| {
                view.hearing().stop();
                if let Err(why) = end {
                    view.not_heard(why);
                }
                cx.notify();
            });
        });
        self.0 = Some(Now {
            sound,
            stop,
            _task: task,
        });
        cx.notify();
    }
}
