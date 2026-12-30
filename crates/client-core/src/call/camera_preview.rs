//! Seeing your own camera before anyone else does (camera plan, "Desktop"): opened from
//! your press, with your effect and your camera, for you alone. No call is needed, and
//! nothing can be sent: the engine's side of it has no track ([`super::CallEngine::preview_camera`]).
//!
//! The system asks you first, if it hasn't. The preview then follows your effect and
//! your camera settings as they change, and is over when you let go of it, when the
//! camera goes away, or when your camera is turned on in a call: one camera at a time.

use std::sync::{Arc, Mutex, OnceLock};

use tokio::sync::{Notify, broadcast, mpsc};
use tokio_util::sync::CancellationToken;

use super::camera_settings::{CameraSetup, ChosenCamera, settings};
use super::{
    CallError, CallEvent, CallEvents, CameraClosed, CameraEffectFallback, CameraHold, CameraLook,
    CaptureEnd, PreviewSize, SelfView, ShareFrame, ShareFrames, YourCamera, effects,
};
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// A camera an engine opened for the person alone. Dropping it closes the camera.
pub trait OpenCamera: Send {
    /// Do `look` to its frames from the next one on, as [`super::Call::set_camera_look`],
    /// and hand them to `frames`, which gets none with another look done to them.
    fn set_look(&self, look: CameraLook, frames: ShareFrames);

    /// Draw it so from now on.
    fn show(&self, view: SelfView);

    /// The camera it is. Asked for the system's default, the one that was it then.
    fn camera(&self) -> ChosenCamera;
}

/// What an engine opens for a preview, and where it reports.
pub struct PreviewRequest {
    pub setup: CameraSetup,
    pub look: CameraLook,
    pub view: SelfView,
    pub frames: ShareFrames,
    /// Hears [`CallEvent::CameraEnded`] and [`CallEvent::CameraEffect`] only.
    pub events: CallEvents,
    /// Kept by the engine for as long as the camera is open, or may still come to be:
    /// also after the request is given up on, or [`OpenCamera`] is dropped.
    pub hold: CameraHold,
}

/// What a picture of a preview shows: which camera, sent how, with which effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewOf {
    choices: Choices,
    /// The very camera it's from, also when you chose the system's default: that may be
    /// another one by the time you turn yours on.
    camera: ChosenCamera,
}

impl PreviewOf {
    /// What opens the same camera, sent the same way.
    pub(super) fn setup(&self) -> CameraSetup {
        CameraSetup {
            camera: Some(self.camera.clone()),
            quality: self.choices.setup.quality,
        }
    }
}

/// Your choices about your camera, as they were at some moment.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Choices {
    setup: CameraSetup,
    /// [`effects::revision`] of the look done to it.
    look_rev: u64,
}

/// News of your preview.
#[derive(Debug, Clone)]
pub enum PreviewNews {
    /// The newest picture, with your effect done to it: what others would get, as long as
    /// your choices are still what it shows ([`ClientHandle::shows_your_camera`]).
    Picture(ShareFrame, PreviewOf),
    /// Why your effect isn't running as chosen; `None`: it is again.
    Effect(Option<CameraEffectFallback>),
    /// It's over, and its camera closed. The last news.
    Ended(PreviewEnd),
}

/// Why a preview is over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewEnd {
    /// The system doesn't let this app use the camera.
    Denied,
    /// The camera went away.
    SourceClosed,
    /// Your camera is on, or coming on, in your call.
    InCall,
    /// Opening it or capturing failed.
    Failed(String),
}

/// Your own camera, shown to you alone for as long as you hold this. Dropping it closes
/// the camera, or calls off one still opening.
pub struct CameraPreview {
    news: Arc<News>,
    closing: CancellationToken,
    closed: CameraClosed,
}

impl CameraPreview {
    /// The next news, however long it takes; `None` once it's over. Of pictures only
    /// the newest waits.
    pub async fn next(&self) -> Option<PreviewNews> {
        self.news.next().await
    }

    /// Close the camera, or call off one still opening. No more news comes. The future
    /// returned is done once it's closed, and can't open any more.
    pub fn close(&self) -> impl Future<Output = ()> + Send + use<> {
        self.closing.cancel();
        self.closed.clone().wait()
    }
}

impl Drop for CameraPreview {
    fn drop(&mut self) {
        self.closing.cancel();
    }
}

impl std::fmt::Debug for CameraPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CameraPreview")
    }
}

impl ClientHandle {
    /// Whether this app can open a camera at all, a server or not.
    pub fn has_camera(&self) -> bool {
        self.shared.calls.engine().is_some_and(|e| e.has_camera())
    }

    /// Open your camera for you alone, at `size`. Only ever from the person's own
    /// action: the system may ask them for the camera here. Called within the client's
    /// runtime.
    pub fn preview_camera(&self, size: PreviewSize) -> CameraPreview {
        let news = Arc::<News>::default();
        let closing = self.shared.calls_end.child_token();
        // Held until the last camera it opened is closed.
        let hold = CameraHold::new();
        let closed = hold.closed();
        let camera = Arc::new(Mutex::new(None));
        let run = run(
            self.shared.clone(),
            size,
            news.clone(),
            closing.clone(),
            camera.clone(),
        );
        let (told, over) = (Told(news.clone()), closing.clone());
        // Detached: it ends with the preview, or as you sign out.
        drop(crate::spawning::spawn(async move {
            // Dropping `run` closes the camera, or calls off one still opening.
            let ended = over.run_until_cancelled_owned(run).await;
            told.end(ended);
            let camera: Option<CameraClosed> = lock(&camera).take();
            if let Some(camera) = camera {
                camera.wait().await;
            }
            drop(hold);
        }));
        CameraPreview {
            news,
            closing,
            closed,
        }
    }

    /// Whether a picture of a preview that shows `of` is what others would get if you
    /// turned your camera on with it now ([`Self::start_camera_as_shown`]): the camera, the
    /// quality and the effect you chose are still the ones it was made with.
    pub fn shows_your_camera(&self, of: &PreviewOf) -> bool {
        choices(&self.shared) == of.choices
    }
}

fn choices(sh: &Shared) -> Choices {
    Choices {
        setup: settings(sh).setup(),
        look_rev: effects::revision(sh),
    }
}

/// What a preview of `camera` would show now.
#[cfg(feature = "testing")]
pub(super) fn showing(sh: &Shared, camera: ChosenCamera) -> PreviewOf {
    PreviewOf {
        choices: choices(sh),
        camera,
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Keep a camera open for a preview, as the settings say, until it's over. `camera` says
/// when the last one it had opened is closed.
async fn run(
    sh: Arc<Shared>,
    size: PreviewSize,
    news: Arc<News>,
    closing: CancellationToken,
    camera: Arc<Mutex<Option<CameraClosed>>>,
) -> PreviewEnd {
    let Some(engine) = sh.calls.engine().cloned() else {
        return PreviewEnd::Failed("this app has no camera".into());
    };
    let mut wake = sh.events.subscribe();
    if in_call(&sh) {
        return PreviewEnd::InCall;
    }
    if let Err(e) = engine.allow_camera().await {
        return failed(e);
    }
    loop {
        if in_call(&sh) {
            return PreviewEnd::InCall;
        }
        let mut chosen = choices(&sh);
        let mut view = view(&sh, size);
        let (events, mut heard) = CallEvents::channel();
        let opened = Arc::new(OnceLock::new());
        let frames = |chosen: &Choices| {
            let (into, over) = (news.clone(), closing.clone());
            let (choices, opened) = (chosen.clone(), opened.clone());
            ShareFrames::new(move |frame| {
                // None is shown before it's known which camera it's from.
                let camera: Option<&ChosenCamera> = opened.get();
                if let Some(camera) = camera.filter(|_| !over.is_cancelled()) {
                    let (choices, camera) = (choices.clone(), camera.clone());
                    into.picture(frame, PreviewOf { choices, camera });
                }
            })
        };
        let hold = CameraHold::new();
        let closed = hold.closed();
        *lock(&camera) = Some(closed.clone());
        let opening = engine.preview_camera(PreviewRequest {
            setup: chosen.setup.clone(),
            look: effects::look(&sh),
            view,
            frames: frames(&chosen),
            events,
            hold,
        });
        let open = match opening.await {
            Ok(open) => open,
            Err(e) => return failed(e),
        };
        let _ = opened.set(open.camera());
        loop {
            // First what changed, while it opened included; then wait for more.
            if in_call(&sh) {
                return PreviewEnd::InCall;
            }
            let now = choices(&sh);
            if now.setup != chosen.setup {
                // Another camera or quality: this one closes before that one opens.
                drop(open);
                news.waiting();
                closed.wait().await;
                break;
            }
            if now != chosen {
                chosen = now;
                open.set_look(effects::look(&sh), frames(&chosen));
            }
            let wanted = self::view(&sh, size);
            if wanted != view {
                view = wanted;
                open.show(view);
            }
            if let Some(end) = change(&news, &mut wake, &mut heard).await {
                return end;
            }
        }
    }
}

/// Wait for something that may matter to a preview; `Some`: it's over.
async fn change(
    news: &News,
    wake: &mut broadcast::Receiver<ClientEvent>,
    heard: &mut mpsc::UnboundedReceiver<CallEvent>,
) -> Option<PreviewEnd> {
    loop {
        tokio::select! {
            woke = wake.recv() => match woke {
                Ok(
                    ClientEvent::CameraChanged
                    | ClientEvent::CameraEffectChanged
                    | ClientEvent::CameraSettingsChanged,
                )
                | Err(broadcast::error::RecvError::Lagged(_)) => return None,
                Ok(_) => {}
                Err(broadcast::error::RecvError::Closed) => {
                    return Some(PreviewEnd::SourceClosed);
                }
            },
            event = heard.recv() => match event {
                Some(CallEvent::CameraEffect(fallback)) => news.effect(fallback),
                Some(CallEvent::CameraEnded(CaptureEnd::Failed(why))) => {
                    return Some(PreviewEnd::Failed(why));
                }
                // The engine let go of it without a word: the camera is gone too.
                Some(CallEvent::CameraEnded(_)) | None => return Some(PreviewEnd::SourceClosed),
                Some(_) => {}
            },
        }
    }
}

/// How you see yourself, `size` big.
pub(crate) fn view(sh: &Shared, size: PreviewSize) -> SelfView {
    SelfView {
        size,
        mirrored: settings(sh).mirror,
    }
}

/// Whether your camera is on, or coming on, in your call.
fn in_call(sh: &Shared) -> bool {
    matches!(
        sh.calls.lock().camera,
        YourCamera::On | YourCamera::Starting
    )
}

fn failed(e: CallError) -> PreviewEnd {
    match e {
        CallError::CameraDenied => PreviewEnd::Denied,
        e => PreviewEnd::Failed(e.to_string()),
    }
}

/// Tells the end of a preview, also if what runs it is gone without a word: the app would
/// show it as on.
struct Told(Arc<News>);

impl Told {
    fn end(&self, why: Option<PreviewEnd>) {
        self.0.end(why);
    }
}

impl Drop for Told {
    fn drop(&mut self) {
        // Nothing, once it has been told.
        let why = "the preview stopped unexpectedly".to_owned();
        self.end(Some(PreviewEnd::Failed(why)));
    }
}

/// News on its way to the app: the newest of each kind.
#[derive(Default)]
struct News {
    waiting: Mutex<Waiting>,
    told: Notify,
}

#[derive(Default)]
struct Waiting {
    picture: Option<(ShareFrame, PreviewOf)>,
    effect: Option<Option<CameraEffectFallback>>,
    /// Over: with news of why, unless the app closed it.
    over: Option<Option<PreviewEnd>>,
}

impl News {
    fn picture(&self, picture: ShareFrame, of: PreviewOf) {
        self.tell(|w| w.picture = Some((picture, of)));
    }

    fn effect(&self, fallback: Option<CameraEffectFallback>) {
        self.tell(|w| w.effect = Some(fallback));
    }

    /// Something else is to be shown: what was until now is no news.
    fn waiting(&self) {
        self.tell(|w| {
            w.picture = None;
            w.effect = Some(None);
        });
    }

    fn end(&self, why: Option<PreviewEnd>) {
        self.tell(|w| {
            w.picture = None;
            w.effect = None;
            w.over = Some(why);
        });
    }

    /// Once it's over nothing more is told: a late frame goes nowhere.
    fn tell(&self, change: impl FnOnce(&mut Waiting)) {
        let mut waiting = self.lock();
        if waiting.over.is_none() {
            change(&mut waiting);
            drop(waiting);
            self.told.notify_one();
        }
    }

    async fn next(&self) -> Option<PreviewNews> {
        loop {
            {
                let mut waiting = self.lock();
                if let Some(fallback) = waiting.effect.take() {
                    return Some(PreviewNews::Effect(fallback));
                }
                if let Some((picture, of)) = waiting.picture.take() {
                    return Some(PreviewNews::Picture(picture, of));
                }
                if let Some(over) = waiting.over.as_mut() {
                    return over.take().map(PreviewNews::Ended);
                }
            }
            self.told.notified().await;
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Waiting> {
        lock(&self.waiting)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_preview_whose_task_is_gone_is_said_to_be_over() {
        let news = Arc::<News>::default();
        let told = Told(news.clone());
        let task = tokio::spawn(async move {
            let _told = told;
            panic!("on purpose");
        });
        assert!(task.await.is_err());
        let end = news.next().await;
        assert!(matches!(
            end,
            Some(PreviewNews::Ended(PreviewEnd::Failed(_)))
        ));
        assert!(news.next().await.is_none());
    }

    #[tokio::test]
    async fn a_preview_the_app_closed_has_no_more_news() {
        let news = Arc::<News>::default();
        let told = Told(news.clone());
        told.end(None);
        drop(told);
        assert!(news.next().await.is_none());
    }
}
