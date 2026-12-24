//! Your camera shown to you alone, before it's in any call (camera plan, "The preview").
//! The same stage and effects as a camera that is sent, so what you see is what others
//! would get, but the stage has no track ([`Stage::unsent`]): there is nothing here that
//! could send a picture.

use std::sync::{Arc, Mutex, MutexGuard};

use yapp_client_core::call::{
    CallError, CallEvent, CameraLook, ChosenCamera, OpenCamera, PreviewRequest, SelfView,
    ShareFrames,
};

use super::effects::{Effects, Looks, masks::MakeSegmenter};
use super::stage::Stage;
use super::turn::{Cameras, Turn, Wanted};
use super::{FPS, Sending};
use crate::capture::{Capture, Preview};

/// A camera open for the person alone; dropping it closes the camera.
struct OwnView {
    camera: ChosenCamera,
    stage: Arc<Stage>,
    looks: Looks,
    preview: Preview,
    /// How it's drawn, and where to.
    shown: Mutex<(SelfView, ShareFrames)>,
    /// Goes first, so no frame is shown while the camera closes.
    _until_dropped: CallOff,
    _capture: Capture,
}

impl OpenCamera for OwnView {
    fn set_look(&self, look: CameraLook, frames: ShareFrames) {
        let mut shown = self.shown();
        shown.1 = frames;
        self.stage.between_frames(|| {
            self.looks.set(look);
            self.preview.set(Some(shown.clone()));
        });
    }

    fn show(&self, view: SelfView) {
        let mut shown = self.shown();
        shown.0 = view;
        self.preview.set(Some(shown.clone()));
    }

    fn camera(&self) -> ChosenCamera {
        self.camera.clone()
    }
}

impl OwnView {
    fn shown(&self) -> MutexGuard<'_, (SelfView, ShareFrames)> {
        self.shown.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Open a camera as `request` says. Given up on (dropped) before it's open, it never
/// opens, or closes as soon as it has.
pub(crate) async fn own_view(
    cameras: Cameras,
    segmenter: MakeSegmenter,
    request: PreviewRequest,
) -> Result<Box<dyn OpenCamera>, CallError> {
    let PreviewRequest {
        setup,
        look,
        view,
        frames,
        events,
        hold,
    } = request;
    let preview = Preview::default();
    preview.set(Some((view, frames.clone())));
    let looks = Looks::default();
    looks.set(look);
    let tells = events.clone();
    let tell = Arc::new(move |fallback| tells.send(CallEvent::CameraEffect(fallback)));
    let effects = Effects::new(looks.clone(), segmenter, tell);
    let size = Sending::of(setup.quality).size();
    let stage = Stage::unsent(size, preview.clone(), effects);
    let turn = Turn::holding(hold);
    let until_dropped = CallOff(turn.wanted.clone());
    let into = stage
        .input(FPS, move |why| events.send(CallEvent::CameraEnded(why)))
        .while_wanted(turn.wanted.clone());
    let (camera, capture) = cameras.open(setup.camera, into, &turn).await?;
    Ok(Box::new(OwnView {
        camera,
        stage,
        looks,
        preview,
        shown: Mutex::new((view, frames)),
        _until_dropped: until_dropped,
        _capture: capture,
    }))
}

/// Calls the camera off once whoever wanted it is gone.
struct CallOff(Wanted);

impl Drop for CallOff {
    fn drop(&mut self) {
        self.0.call_off();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use yapp_client_core::call::{
        CallEvents, CameraHold, CameraSetup, CaptureEnd, Picture, PreviewSize, ShareFrame,
    };

    use super::*;
    use crate::camera::effects::selfie;
    use crate::capture::TestCamera;

    const VIEW: SelfView = SelfView {
        size: PreviewSize {
            width: 320,
            height: 180,
            fps: 30,
        },
        mirrored: false,
    };

    type Seen = Arc<Mutex<Vec<ShareFrame>>>;

    fn cameras(camera: TestCamera) -> Cameras {
        Cameras::new(Arc::new(camera))
    }

    fn request(
        look: CameraLook,
        camera: Option<ChosenCamera>,
    ) -> (
        PreviewRequest,
        Seen,
        tokio::sync::mpsc::UnboundedReceiver<CallEvent>,
    ) {
        let seen = Seen::default();
        let keep = seen.clone();
        let (events, heard) = CallEvents::channel();
        let request = PreviewRequest {
            setup: CameraSetup {
                camera,
                ..CameraSetup::default()
            },
            look,
            view: VIEW,
            frames: ShareFrames::new(move |f| keep.lock().unwrap().push(f)),
            events,
            hold: CameraHold::new(),
        };
        (request, seen, heard)
    }

    /// The most two neighbouring pixels of a frame's middle row differ.
    fn sharpest(frame: &ShareFrame) -> u8 {
        let Picture::Bgra(pixels) = &frame.picture else {
            panic!("pixels");
        };
        let width = frame.width as usize;
        let row = &pixels.as_chunks::<4>().0[width * (frame.height as usize / 2)..][..width];
        let steps = row.windows(2).map(|p| p[0][1].abs_diff(p[1][1]));
        steps.max().unwrap_or(0)
    }

    async fn some_frames(seen: &Seen) -> Vec<ShareFrame> {
        // Up to 20 s: an unoptimised build may take most of a second over a blurred one.
        for _ in 0..1000 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            if seen.lock().unwrap().len() >= 3 {
                break;
            }
        }
        std::mem::take(&mut *seen.lock().unwrap())
    }

    #[tokio::test]
    async fn a_preview_shows_you_with_the_effect_from_its_first_picture() {
        let camera = cameras(TestCamera::default());
        let raw = {
            let (request, seen, _heard) = request(CameraLook::None, None);
            let _open = own_view(camera.clone(), selfie(), request).await.unwrap();
            some_frames(&seen).await
        };
        let (request, seen, _heard) = request(CameraLook::default(), None);
        let open = own_view(camera, selfie(), request).await.unwrap();
        let blurred = some_frames(&seen).await;
        assert!(!raw.is_empty() && !blurred.is_empty());
        let as_captured = raw.iter().map(sharpest).min().unwrap();
        let first = sharpest(&blurred[0]);
        assert!(
            u32::from(first) * 4 < u32::from(as_captured),
            "{first} against {as_captured} as captured"
        );
        // Closed: nothing more comes.
        drop(open);
        tokio::time::sleep(Duration::from_millis(100)).await;
        seen.lock().unwrap().clear();
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_picked_camera_that_is_gone_opens_no_other() {
        let gone = ChosenCamera {
            id: "desk".into(),
            name: "Desk camera".into(),
        };
        let (request, seen, _heard) = request(CameraLook::None, Some(gone));
        let opened = own_view(cameras(TestCamera::default()), selfie(), request).await;
        assert!(opened.is_err());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_camera_unplugged_in_a_preview_says_so() {
        let camera = TestCamera::default();
        let (request, _seen, mut heard) = request(CameraLook::None, None);
        let _open = own_view(cameras(camera.clone()), selfie(), request)
            .await
            .unwrap();
        camera.unplug();
        let end = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some(CallEvent::CameraEnded(why)) = heard.recv().await {
                    return why;
                }
            }
        });
        assert_eq!(end.await.unwrap(), CaptureEnd::SourceClosed);
    }

    /// The effect a picture shows is known by where it was handed to: none made with the
    /// last one may go where the next one's do, or you'd be told you saw what you hadn't.
    #[tokio::test]
    async fn after_the_effect_changes_only_pictures_with_the_new_one_come() {
        let camera = cameras(TestCamera::default());
        let (request, _before, _heard) = request(CameraLook::default(), None);
        let open = own_view(camera, selfie(), request).await.unwrap();
        let mut blurred = true;
        for _ in 0..12 {
            let seen = Seen::default();
            let keep = seen.clone();
            let frames = ShareFrames::new(move |f| keep.lock().unwrap().push(f));
            blurred = !blurred;
            let look = match blurred {
                true => CameraLook::default(),
                false => CameraLook::None,
            };
            open.set_look(look, frames);
            let first = some_frames(&seen).await;
            assert_eq!(sharpest(&first[0]) < 40, blurred, "the last effect's");
        }
    }

    #[tokio::test]
    async fn a_preview_let_go_of_holds_the_camera_until_its_closed() {
        let camera = TestCamera::default();
        let (request, _seen, _heard) = request(CameraLook::None, None);
        let closed = request.hold.closed();
        let open = own_view(cameras(camera.clone()), selfie(), request)
            .await
            .unwrap();
        assert!(!closed.is_closed());
        drop(open);
        tokio::time::timeout(Duration::from_secs(2), closed.wait())
            .await
            .expect("let go of");
        assert_eq!(camera.painting(), 0);
    }
}
