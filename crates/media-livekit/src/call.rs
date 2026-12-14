//! One call: a LiveKit room with our microphone track published.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use livekit::prelude::*;
use livekit::webrtc::audio_source::AudioSourceOptions;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use yapp_client_core::call::{
    AudioDeviceLists, BoxFuture, Call, CallControls, CallEnd, CallError, CallEvent, CallEvents,
    DeviceSelection, HeardSpeaker, MediaPass,
};

use crate::Audio;
use crate::devices::{self, IfGone, devices_error};
use crate::headless::{self, Hear, SAMPLE_RATE};

/// How much of what is sent the headless source queues, in ms.
const SOURCE_QUEUE_MS: u32 = 100;

pub(crate) struct LiveKitCall {
    room: Room,
    microphone: LocalTrackPublication,
    deafened: Arc<AtomicBool>,
    /// Follows the room's events: what to tell client-core, and deafen for new tracks.
    follower: JoinHandle<()>,
    /// Headless only: sends what [`headless::Headless::say`] says, and hands what is
    /// heard to its `hear`.
    mouth: Option<JoinHandle<()>>,
    ears: Arc<Mutex<Vec<JoinHandle<()>>>>,
    /// Holds libwebrtc's device module open while the call lasts; dropping the last one
    /// releases the microphone and speakers.
    devices: Option<PlatformAudio>,
    /// Devices only: notices microphones and speakers plugged in or out.
    watcher: Option<JoinHandle<()>>,
}

impl LiveKitCall {
    pub(crate) async fn connect(
        audio: Audio,
        pass: MediaPass,
        controls: CallControls,
        selection: DeviceSelection,
        events: CallEvents,
    ) -> Result<Self, CallError> {
        let (source, devices, headless) = match audio {
            Audio::Devices => {
                // Opening the devices blocks (and may wait on a permission prompt): not on
                // an async worker.
                let devices = tokio::task::spawn_blocking(move || open_devices(&selection))
                    .await
                    .map_err(|e| CallError::Devices(format!("opening them stopped: {e}")))??;
                (devices.0.rtc_source(), Some(devices), None)
            }
            Audio::Headless(headless) => {
                let source = NativeAudioSource::new(
                    AudioSourceOptions::default(),
                    SAMPLE_RATE,
                    1,
                    SOURCE_QUEUE_MS,
                );
                (
                    RtcAudioSource::Native(source.clone()),
                    None,
                    Some((source, headless)),
                )
            }
        };
        let track = LocalAudioTrack::create_audio_track("microphone", source);
        // Muted before it is published, so a muted join never sends a sound.
        if !controls.send {
            track.mute();
        }
        let mut options = RoomOptions::default();
        options.publish_tracks = vec![(
            LocalTrack::Audio(track),
            TrackPublishOptions {
                source: TrackSource::Microphone,
                ..Default::default()
            },
        )];
        let (room, room_events) = Room::connect(&pass.url, &pass.token, options)
            .await
            .map_err(|e| CallError::Connect(without(&e.to_string(), &pass.token)))?;
        let microphone = room
            .local_participant()
            .track_publications()
            .into_values()
            .find(|p| p.source() == TrackSource::Microphone);
        let Some(microphone) = microphone else {
            let _ = room.close().await;
            return Err(CallError::Connect(
                "the room took the microphone track but has no publication for it".into(),
            ));
        };

        let deafened = Arc::new(AtomicBool::new(controls.deafened));
        let ears = Arc::new(Mutex::new(Vec::new()));
        let (mouth, hear) = match headless {
            Some((source, headless)) => {
                (Some(headless::speak(source, headless.say)), headless.hear)
            }
            None => (None, None),
        };
        let watcher = devices.as_ref().map(|(platform, listed)| {
            devices::watch(platform.clone(), listed.clone(), events.clone())
        });
        let follower = tokio::spawn(follow(
            room_events,
            events,
            deafened.clone(),
            hear,
            ears.clone(),
        ));
        Ok(LiveKitCall {
            room,
            microphone,
            deafened,
            follower,
            mouth,
            ears,
            devices: devices.map(|(platform, _)| platform),
            watcher,
        })
    }

    fn stop_tasks(&self) {
        self.follower.abort();
        for task in [&self.mouth, &self.watcher].into_iter().flatten() {
            task.abort();
        }
        for ear in self
            .ears
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .drain(..)
        {
            ear.abort();
        }
    }
}

impl Call for LiveKitCall {
    fn apply(&self, controls: CallControls) {
        if controls.send {
            self.microphone.unmute();
        } else {
            self.microphone.mute();
        }
        let was = self.deafened.swap(controls.deafened, Ordering::SeqCst);
        if was != controls.deafened {
            for person in self.room.remote_participants().values() {
                for publication in person.track_publications().values() {
                    hear_or_not(publication, controls.deafened);
                }
            }
        }
    }

    fn use_devices(&self, selection: DeviceSelection) -> BoxFuture<'static, Result<(), CallError>> {
        let platform = self.devices.clone();
        Box::pin(async move {
            // Headless: there are none to switch.
            let Some(platform) = platform else {
                return Ok(());
            };
            // Restarting the sound card blocks.
            tokio::task::spawn_blocking(move || {
                devices::select(&platform, &selection, IfGone::Fail)
            })
            .await
            .map_err(|e| CallError::Devices(format!("switching stopped: {e}")))?
        })
    }

    fn hang_up(mut self: Box<Self>) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            self.stop_tasks();
            if let Err(e) = self.room.close().await {
                tracing::debug!(error = %e, "closing the call's room");
            }
            // The room is gone; now the device module may close the microphone, which
            // blocks too.
            if let Some(devices) = self.devices.take() {
                let _ = tokio::task::spawn_blocking(move || drop(devices)).await;
            }
        })
    }
}

impl Drop for LiveKitCall {
    fn drop(&mut self) {
        self.stop_tasks();
    }
}

/// Deafened: the media server stops sending us that track, and it isn't played.
fn hear_or_not(publication: &RemoteTrackPublication, deafened: bool) {
    if publication.kind() == TrackKind::Audio {
        publication.set_enabled(!deafened);
    }
}

/// Turns the room's events into the call's, until the room ends.
async fn follow(
    mut room_events: mpsc::UnboundedReceiver<RoomEvent>,
    events: CallEvents,
    deafened: Arc<AtomicBool>,
    hear: Option<Hear>,
    ears: Arc<Mutex<Vec<JoinHandle<()>>>>,
) {
    while let Some(event) = room_events.recv().await {
        match event {
            RoomEvent::TrackSubscribed {
                track,
                publication,
                participant,
            } => {
                hear_or_not(&publication, deafened.load(Ordering::SeqCst));
                if let (RemoteTrack::Audio(track), Some(hear)) = (track, &hear) {
                    let ear =
                        headless::listen(&track, participant.identity().to_string(), hear.clone());
                    ears.lock().unwrap_or_else(|p| p.into_inner()).push(ear);
                }
            }
            RoomEvent::ActiveSpeakersChanged { speakers } => {
                let heard = speakers
                    .iter()
                    .map(|p| HeardSpeaker {
                        identity: p.identity().to_string(),
                        level: p.audio_level(),
                    })
                    .collect();
                events.send(CallEvent::Speakers(heard));
            }
            RoomEvent::Reconnecting => events.send(CallEvent::Reconnecting),
            RoomEvent::Reconnected => events.send(CallEvent::Reconnected),
            RoomEvent::Disconnected { reason } => {
                events.send(CallEvent::Ended(end_of(reason.into())));
                return;
            }
            _ => {}
        }
    }
    events.send(CallEvent::Ended(CallEnd::Lost));
}

fn end_of(reason: DisconnectReason) -> CallEnd {
    match reason {
        DisconnectReason::ParticipantRemoved
        | DisconnectReason::RoomDeleted
        | DisconnectReason::RoomClosed => CallEnd::Removed,
        DisconnectReason::DuplicateIdentity => CallEnd::Replaced,
        _ => CallEnd::Lost,
    }
}

/// The platform's microphone and speakers, with echo cancellation, noise suppression and
/// automatic gain on, set to `selection` before anything is captured or played; and the
/// devices there were then.
fn open_devices(
    selection: &DeviceSelection,
) -> Result<(PlatformAudio, AudioDeviceLists), CallError> {
    let devices = PlatformAudio::new().map_err(devices_error)?;
    // On by default already; said here because the product depends on it.
    devices
        .configure_audio_processing(AudioProcessingOptions {
            echo_cancellation: true,
            noise_suppression: true,
            auto_gain_control: true,
            prefer_hardware_processing: false,
        })
        .map_err(devices_error)?;
    // The device module outlives calls and remembers the last call's devices: always
    // set them. A pick gone since client-core listed gives way to the default; the
    // watcher's next listing tells client-core, which then agrees.
    devices::select(&devices, selection, IfGone::UseDefault)?;
    let listed = devices::list_with(&devices);
    Ok((devices, listed))
}

/// `message` without `secret`: the SDK's errors can quote the address it dialled, which
/// carries the pass.
fn without(message: &str, secret: &str) -> String {
    if secret.is_empty() {
        return message.to_owned();
    }
    message.replace(secret, "<redacted>")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_never_quote_the_pass() {
        let said = without(
            "failed to parse the url: ws://x/rtc?access_token=eyJ.secret.sig&auto_subscribe=1",
            "eyJ.secret.sig",
        );
        assert!(!said.contains("secret"), "{said}");
        assert!(said.contains("<redacted>"));
    }

    #[test]
    fn being_taken_out_and_being_replaced_are_told_apart() {
        assert_eq!(
            end_of(DisconnectReason::ParticipantRemoved),
            CallEnd::Removed
        );
        assert_eq!(
            end_of(DisconnectReason::DuplicateIdentity),
            CallEnd::Replaced
        );
        assert_eq!(end_of(DisconnectReason::SignalClose), CallEnd::Lost);
    }
}
