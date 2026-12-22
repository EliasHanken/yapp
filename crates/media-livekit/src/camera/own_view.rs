//! Your camera shown to you alone, before it's in any call (camera plan, "The preview").
//! The same stage and effects as a camera that is sent, so what you see is what others
//! would get, but the stage has no track ([`Stage::unsent`]): there is nothing here that
//! could send a picture.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use yapp_client_core::call::{
    CallError, CallEvent, CameraLook, OpenCamera, PreviewRequest, SelfView, ShareFrames,
};

use super::effects::{Effects, Looks, masks::MakeSegmenter};
use super::stage::Stage;
use super::{FPS, Sending, open};
use crate::capture::{CameraSource, Capture, Preview};

/// A camera open for the person alone; dropping it closes the camera.
struct OwnView {
    _capture: Capture,
    looks: Looks,
    preview: Preview,
    frames: ShareFrames,
}

impl OpenCamera for OwnView {
    fn set_look(&self, look: CameraLook) {
        self.looks.set(look);
    }

    fn show(&self, view: SelfView) {
        self.preview.set(Some((view, self.frames.clone())));
    }
}

/// Open a camera as `request` says. Given up on (dropped) before it's open, it never
/// opens, or closes as soon as it has.
pub(crate) async fn own_view(
    cameras: Arc<dyn CameraSource>,
    segmenter: MakeSegmenter,
    request: PreviewRequest,
) -> Result<Box<dyn OpenCamera>, CallError> {
    let PreviewRequest {
        setup,
        look,
        view,
        frames,
        events,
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
    let into = stage.input(FPS, move |why| events.send(CallEvent::CameraEnded(why)));
    let given_up = GivenUp::default();
    let up = given_up.0.clone();
    let wanted = move || !up.load(Ordering::SeqCst);
    let capture = open(cameras, setup.camera, into, wanted).await?;
    Ok(Box::new(OwnView {
        _capture: capture,
        looks,
        preview,
        frames,
    }))
}

/// Set once whoever wanted the camera is gone.
#[derive(Default)]
struct GivenUp(Arc<AtomicBool>);

impl Drop for GivenUp {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use yapp_client_core::call::{
        CallEvents, CameraSetup, CaptureEnd, ChosenCamera, Picture, PreviewSize, ShareFrame,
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
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            if seen.lock().unwrap().len() >= 3 {
                break;
            }
        }
        std::mem::take(&mut *seen.lock().unwrap())
    }

    #[tokio::test]
    async fn a_preview_shows_you_with_the_effect_from_its_first_picture() {
        let camera = Arc::new(TestCamera::default());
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
        let opened = own_view(Arc::new(TestCamera::default()), selfie(), request).await;
        assert!(opened.is_err());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_camera_unplugged_in_a_preview_says_so() {
        let camera = TestCamera::default();
        let (request, _seen, mut heard) = request(CameraLook::None, None);
        let _open = own_view(Arc::new(camera.clone()), selfie(), request)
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
}
