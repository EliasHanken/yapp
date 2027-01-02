//! One call: a LiveKit room with our microphone track published, and a screen share
//! ([`crate::share`]) and a camera ([`crate::camera`]) when asked. The room subscribes
//! to nothing by itself: voices are subscribed to as they're published, others' shares
//! (their sound too) and cameras once watched (received only while watched, see
//! `crate::share::watch`).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use livekit::options::AudioEncoding;
use livekit::prelude::*;
use livekit::rtc_engine::EngineError;
use livekit::rtc_engine::lk_runtime::LkRuntime;
use livekit::webrtc::audio_source::AudioSourceOptions;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::native::capture_processing::CapturePostProcessor;
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;
use livekit::webrtc::stats::RtcStats;
use livekit_signaling::SignalError;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use yapp_client_core::call::{
    AudioDeviceLists, BoxFuture, Call, CallControls, CallEnd, CallError, CallEvent, CallEvents,
    CallQuality, CameraLook, CameraSetup, CaptureEnd, ChosenDevice, DeviceKind, DeviceSelection,
    DirectWay, HeardConnection, HeardSpeaker, MeasuredStats, MediaPass, NoiseFrames, PacketLine,
    PersonVolume, PersonVolumes, PreviewSize, SelfView, ShareFrames, ShareStarted, ShareTarget,
    ShareVolume, SoundRoute, SoundToPlay, TileSize,
};
use yapp_protocol::share::ShareSlot;

use crate::arriving::{keep_claimed, silenced, silent_once_gone, silent_until_ours, wanted};
use crate::asides::{self, ForYou};
use crate::camera::CameraSender;
use crate::devices::{self, IfGone, devices_error};
use crate::direct::{Beside, Direct, Patience, Present, SetTrackChain};
use crate::even::EvenVoices;
use crate::gate::{Gate, Gated};
use crate::headless::{self, Hear, SAMPLE_RATE};
use crate::meter;
use crate::noise::{CallNoise, CaptureNoise, Chain, SetChain};
use crate::own_volumes::OwnVolumes;
use crate::packets::{self, Packets};
use crate::playout::{self, DeviceSpeakers, Follower};
use crate::rights::{allowed, may_send};
use crate::sent::Sent;
use crate::share::open_shares::OpenShares;
use crate::share::sound::{ShareSounds, is_share_sound};
use crate::share::watch::{Watchers, always_heard, hear_everyone};
use crate::share::{OwnSound, Sends, Sharer, slot_of, source_of};
use crate::signalling;
use crate::soundboard::CallSounds;
use crate::stats::{self, Totals};
use crate::unheard;
use crate::{Audio, LiveKitEngine};

mod aside;
mod asking;
mod fresh_start;
mod handing;
mod held_rights;
mod leaving;
mod microphone;

use aside::Aside;
use asking::Asking;
use held_rights::{After, HeldRights, May};
use microphone::{InCall, InSilence, Microphone};

/// Opus's ceiling for the microphone, in bits per second. Without one, LiveKit's SDK
/// sets 48 kbit/s (its MUSIC preset); 64 leaves Opus more bits for the same voice, for
/// about 30 kbit/s more sent per speaker (RED sends each packet twice). The encoder runs
/// at the ceiling (measured, tests/voice_bitrate.rs); whether people hear a difference
/// is untested (docs/research/noise-suppression.md, "Crispness").
pub(crate) const VOICE_BITRATE: u64 = 64_000;

pub(crate) struct LiveKitCall {
    /// Shared with each stats read, whose future must stand alone (`'static`).
    room: Arc<Room>,
    /// Not in the room where the pass doesn't let us send it: a call to listen in. Getting
    /// it there takes a new connection, with a fresh pass (the server ends this one then).
    microphone: InCall,
    /// Follows the room's events: what to tell client-core, and how new tracks are heard.
    follower: JoinHandle<()>,
    /// Brings the microphone back if a reconnect lost it.
    keeper: JoinHandle<()>,
    /// Brings back a voice, or a share's sound, whose arrival we weren't told of.
    claimer: JoinHandle<()>,
    /// Tells client-core whether you are speaking, measured here.
    meter: JoinHandle<()>,
    /// Headless only: sends what [`headless::Headless::say`] says, and hands what is
    /// heard to its `hear`.
    mouth: Option<JoinHandle<()>>,
    ears: Listening,
    /// Holds libwebrtc's device module open while the call lasts; dropping the last one
    /// releases the microphone and speakers.
    devices: Option<PlatformAudio>,
    /// Devices only: notices microphones and speakers plugged in or out.
    watcher: Option<JoinHandle<()>>,
    /// Devices on macOS only: starts playout again when an output changes shape under
    /// the call ([`crate::playout`]).
    playout: Option<JoinHandle<()>>,
    /// Noise suppression ([`crate::noise`]): the preset, carried out, and a watch on it.
    noise: CallNoise,
    noise_watch: JoinHandle<()>,
    /// Devices only: our processor in libwebrtc's capture hook, taken out when dropped.
    hook: Option<Hook>,
    /// The totals the last stats were read at, for the next one's rates.
    totals: Arc<Mutex<Totals>>,
    /// Your screen shares, by [`ShareSlot::index`].
    sharers: [Sharer; 2],
    /// The sound of the first, or of a program without a picture.
    own_sound: OwnSound,
    /// Others' shares and cameras you watch.
    watchers: Arc<Watchers>,
    /// The sound of the shares you watch.
    share_sounds: Arc<ShareSounds>,
    /// Makes everyone equally loud.
    voices: Arc<EvenVoices>,
    /// The soundboard's sounds in it.
    sounds: CallSounds,
    /// Whom you hear, and how loud each is for you.
    own_volumes: Arc<OwnVolumes>,
    /// A direct connection beside the room, if client-core asks for one.
    direct: Direct,
    /// What you say to a few alone.
    aside: Aside,
    /// Your voice, for something on this computer.
    asking: Asking,
    /// Whose talking aside you hear.
    for_you: Arc<ForYou>,
    /// Notices whose voice doesn't come.
    unheard: unheard::Looking,
    /// Your camera, if this engine has one.
    camera: Option<CameraSender>,
    /// Starts a microphone or speakers again that went away.
    #[cfg(target_os = "windows")]
    lost: Option<crate::lost::Watching>,
}

/// Whether each device asked for at connect is the one in use.
pub(crate) type DevicesAtStart = (Result<(), CallError>, Result<(), CallError>);

/// The device module, opened for a call.
struct Opened {
    platform: PlatformAudio,
    /// The devices there were then.
    listed: AudioDeviceLists,
    at_start: DevicesAtStart,
    /// Knows the outputs' shapes as they were then, before the call plays anything
    /// (macOS only).
    playout: Option<Follower<DeviceSpeakers>>,
}

impl LiveKitCall {
    pub(crate) async fn connect(
        engine: LiveKitEngine,
        pass: MediaPass,
        controls: CallControls,
        people: PersonVolumes,
        selection: DeviceSelection,
        events: CallEvents,
    ) -> Result<(Self, DevicesAtStart), CallError> {
        let LiveKitEngine {
            audio,
            screens,
            share_size,
            cameras,
            voices,
            share_ear,
            #[cfg(test)]
            share_witness,
        } = engine;
        voices.set_on(controls.even_voices);
        voices.quieter().set_on(controls.quieter_shares);
        voices.use_places(controls.voice_places);
        // For the log line once connected: where a join's time goes on this device.
        let started = Instant::now();
        let gate = Gate::default();
        let (tap, ear) = crate::ear::ear();
        let (source, mut devices, headless, control, hook) = match audio {
            Audio::Devices => {
                // Opening the devices blocks (and may wait on a permission prompt): not on
                // an async worker.
                let devices = tokio::task::spawn_blocking(move || open_devices(&selection))
                    .await
                    .map_err(|e| CallError::Devices(format!("opening them stopped: {e}")))??;
                // Our processor goes after echo cancellation in what the device module
                // captures, with gain control after it (libwebrtc's is before), and the gate
                // last.
                let (processor, control) = CaptureNoise::new(true);
                let hook = Hook::install(Gated::new(processor, gate.clone()).tapped(tap));
                (
                    devices.platform.rtc_source(),
                    Some(devices),
                    None,
                    control,
                    Some(hook),
                )
            }
            Audio::Headless(headless) => {
                let source = NativeAudioSource::new(
                    AudioSourceOptions::default(),
                    SAMPLE_RATE,
                    1,
                    headless.pace.queue_ms(),
                );
                // No audio processing here: what is said goes through our processor
                // alone, before it is sent.
                let (processor, control) = CaptureNoise::with_clock(false, headless.pace.clock());
                let gated = Gated::new(processor, gate.clone()).tapped(tap);
                (
                    RtcAudioSource::Native(source.clone()),
                    None,
                    Some((source, headless, gated)),
                    control,
                    None,
                )
            }
        };
        let devices_opened = devices.is_some().then(|| started.elapsed());
        let track = LocalAudioTrack::create_audio_track("microphone", source);
        let own_volumes = Arc::new(OwnVolumes::new(controls.deafened, people));
        // Headless: libwebrtc processes nothing; there is nothing to set.
        let set_track_chain = devices.is_some().then_some(set_chain as SetTrackChain);
        let direct = Direct::new(Beside {
            source: track.rtc_source(),
            voices: voices.clone(),
            own_volumes: own_volumes.clone(),
            hear: headless.as_ref().and_then(|(_, h, _)| h.hear.clone()),
            set_chain: set_track_chain,
            events: events.clone(),
            patience: Patience::default(),
        });
        direct.send(controls.send);
        direct.deafen(controls.deafened);
        direct.may_speak(pass.microphone);
        direct.in_the_room(pass.microphone);
        // Muted before it is published, so a muted join never sends a sound.
        let microphone = {
            let direct = direct.clone();
            let in_the_room = Arc::new(move |there| direct.in_the_room(there));
            InCall(Microphone::new(
                track.clone(),
                gate,
                controls.send,
                pass.microphone,
                in_the_room,
                devices.is_some().then(device_in_silence),
            ))
        };
        let set_chain: SetChain = if devices.is_some() {
            let (microphone, direct) = (microphone.0.clone(), direct.clone());
            Box::new(move |chain| {
                microphone.set_chain(chain);
                direct.set_chain(chain);
            })
        } else {
            Box::new(|_| {})
        };
        let noise = CallNoise::new(
            control,
            set_chain,
            controls.noise_suppression,
            events.clone(),
        );
        let mut options = room_options();
        if pass.microphone {
            options.publish_tracks = vec![(LocalTrack::Audio(track), microphone_publish_options())];
        }
        silent_until_ours();
        signalling::ready().await;
        let prepared = started.elapsed();
        let (room, room_events) = Room::connect(&pass.url, &pass.token, options)
            .await
            .map_err(|e| no_room(&e, &pass.token))?;
        // Signalling, ICE and DTLS are all inside `Room::connect`; the SDK logs its own
        // part as "connection setup took".
        tracing::info!(
            devices_ms = devices_opened.map(|d| d.as_millis()),
            audio_ms = (prepared - devices_opened.unwrap_or_default()).as_millis(),
            room_ms = (started.elapsed() - prepared).as_millis(),
            "call connected"
        );
        let publications = room.local_participant().track_publications();
        let published = (publications.values()).any(|p| p.source() == TrackSource::Microphone);
        if pass.microphone && !published {
            let _ = room.close().await;
            return Err(CallError::Connect(
                "the room took the microphone track but has no publication for it".into(),
            ));
        }

        let room = Arc::new(room);
        voices.enter(&room.name());
        voices.quieter().start_afresh();
        hear_everyone(&room);
        let open = OpenShares::default();
        let watchers = Arc::new(Watchers::new(open.clone()));
        let quieter = voices.quieter().clone();
        let share_sounds = ShareSounds::new(controls.deafened, quieter, share_ear, open);
        #[cfg(test)]
        let share_sounds = share_sounds.witnessed_by(share_witness);
        let share_sounds = Arc::new(share_sounds);
        let ears = Listening::default();
        let (mouth, hear) = match headless {
            Some((source, headless, processor)) => (
                Some(headless::speak(
                    source,
                    headless.say,
                    headless.pace,
                    processor,
                )),
                headless.hear,
            ),
            None => (None, None),
        };
        let noise_watch = noise.watch();
        let watcher = devices.as_ref().map(|opened| {
            devices::watch(
                opened.platform.clone(),
                opened.listed.clone(),
                events.clone(),
            )
        });
        let playout = devices
            .as_mut()
            .and_then(|opened| opened.playout.take())
            .map(|follower| playout::watch(follower, events.clone()));
        #[cfg(target_os = "windows")]
        let lost = devices
            .as_ref()
            .and_then(|opened| crate::lost::watch(opened.platform.clone(), events.clone()));
        let measured = microphone.0.clone();
        let meter = meter::watch(move || measured.track(), events.clone());
        let keeper = yapp_client_core::spawning::spawn(
            microphone.0.clone().keep(room.clone(), events.clone()),
        );
        let for_you = Arc::new(ForYou::default());
        let events_for_share = events.clone();
        let own_sound = OwnSound::new(events_for_share.clone());
        let sharers = ShareSlot::BOTH.map(|slot| {
            let sound = (slot == ShareSlot::First).then(|| own_sound.clone());
            let sends = Sends {
                slot,
                size: share_size,
                most_bitrate: pass.share_max_kbps.map(|kbps| u64::from(kbps) * 1000),
            };
            Sharer::new(sends, screens.clone(), sound, events_for_share.clone())
        });
        let aside = Aside::new(
            room.clone(),
            microphone.0.clone(),
            own_sound.clone(),
            direct.clone(),
            events.clone(),
        );
        let asking = Asking::new(microphone.0.clone(), direct.clone(), ear);
        let unheard = unheard::Looking::new(room.clone(), events.clone());
        let claimer = yapp_client_core::spawning::spawn({
            let (room, share_sounds) = (room.clone(), share_sounds.clone());
            let (own_volumes, for_you) = (own_volumes.clone(), for_you.clone());
            let shares = share_sounds.clone();
            let asides = for_you.clone();
            let is_wanted = move |by: &RemoteParticipant, track: &RemoteTrackPublication| {
                always_heard(track) || for_you.wants(track, by) || share_sounds.wants(track, by)
            };
            let sounds = move || {
                // Their talking aside too, if it's for you.
                asides.as_it_stands(|| own_volumes.open_again(&room));
                shares.open_again(&room);
                wanted(&room, &is_wanted)
            };
            keep_claimed(sounds, silenced)
        });
        let camera = cameras.map(|cameras| CameraSender::new(cameras, events_for_share));
        // Who comes or goes from here on, `follow` hears.
        for person in present(&room) {
            direct.joined(&person.identity);
        }
        noise.alone(is_empty(&room));
        let sent = [
            Some(&sharers[0].sent.picture),
            Some(&sharers[1].sent.picture),
            Some(own_sound.sent()),
            camera.as_ref().map(|c| &c.sent),
        ];
        let follower = yapp_client_core::spawning::spawn(follow(
            room.clone(),
            silent_once_gone(Arc::downgrade(&room), room_events),
            events,
            Hearing {
                ears: hear.map(|hear| Ears {
                    hear,
                    listening: ears.clone(),
                }),
                direct: direct.clone(),
                for_you: for_you.clone(),
                voices: voices.clone(),
                own_volumes: own_volumes.clone(),
                share_sounds: share_sounds.clone(),
            },
            watchers.clone(),
            Sending {
                microphone: microphone.0.clone(),
                noise: noise.clone(),
                share_sound: own_sound.clone(),
                sent: sent.into_iter().flatten().cloned().collect(),
            },
        ));
        let (platform, at_start) = match devices {
            Some(opened) => (Some(opened.platform), opened.at_start),
            None => (None, (Ok(()), Ok(()))),
        };
        let call = LiveKitCall {
            camera,
            sharers,
            own_sound,
            watchers,
            share_sounds,
            voices,
            sounds: CallSounds::new({
                // A sound that plays doesn't keep the room.
                let room = Arc::downgrade(&room);
                move || room.upgrade().is_some_and(|room| hears_someone(&room))
            }),
            own_volumes,
            direct,
            aside,
            asking,
            for_you,
            unheard,
            #[cfg(target_os = "windows")]
            lost,
            room,
            microphone,
            follower,
            keeper,
            claimer,
            meter,
            mouth,
            ears,
            devices: platform,
            watcher,
            playout,
            noise,
            noise_watch,
            hook,
            totals: Arc::new(Mutex::new(Totals::default())),
        };
        Ok((call, at_start))
    }

    fn stop_tasks(&self) {
        // First: they'd still tell it what happens in the room.
        self.follower.abort();
        self.keeper.abort();
        self.aside.stop();
        self.unheard.look(false);
        self.direct.stop();
        self.sounds.end();
        for sharer in &self.sharers {
            sharer.drop_share();
        }
        if let Some(camera) = &self.camera {
            camera.drop_camera();
        }
        self.watchers.clear();
        self.share_sounds.clear();
        self.claimer.abort();
        self.meter.abort();
        self.noise_watch.abort();
        for task in [&self.watcher, &self.playout].into_iter().flatten() {
            task.abort();
        }
        #[cfg(target_os = "windows")]
        if let Some(lost) = &self.lost {
            lost.stop();
        }
        self.ears.stop_all();
    }
}

impl Call for LiveKitCall {
    fn apply(&self, controls: CallControls) {
        self.microphone.send(controls.send);
        self.direct.send(controls.send);
        self.noise.apply(controls.noise_suppression);
        self.voices.set_on(controls.even_voices);
        self.voices.quieter().set_on(controls.quieter_shares);
        self.voices.use_places(controls.voice_places);
        self.own_volumes.deafen(&self.room, controls.deafened);
        self.direct.deafen(controls.deafened);
        self.share_sounds.deafen(&self.room, controls.deafened);
    }

    fn set_person_volume(&self, identity: &str, volume: PersonVolume) {
        self.own_volumes.set(&self.room, identity, volume);
    }

    fn talk_aside(&self, aside: yapp_client_core::call::Aside) {
        self.aside.set(aside);
    }

    fn shuts_the_room(&self) -> yapp_client_core::call::ShutsTheRoom {
        self.aside.shuts_the_room()
    }

    fn own_voice(&self) -> Option<Arc<dyn yapp_client_core::call::OwnVoice>> {
        Some(Arc::new(self.asking.clone()))
    }

    fn hear_asides(&self, of: HashSet<String>) {
        self.for_you.set(&self.room, of);
    }

    fn look_for_unheard(&self, on: bool) {
        self.unheard.look(on);
    }

    fn play_sound(&self, sound: SoundToPlay) -> BoxFuture<'static, Result<SoundRoute, CallError>> {
        Box::pin(self.sounds.clone().play(sound))
    }

    fn bring_microphone_back(&self) {
        self.microphone.look();
    }

    /// The switch runs on a blocking thread and may finish after client-core stopped
    /// waiting. Two things keep a late finish from undoing what happened meanwhile:
    /// - The SDK's switch restarts capture if it was running. If the microphone is muted by
    ///   then, what it restarts is the made-up silence, and the new device stays closed
    ///   ([`device_in_silence`]). Unmuting opens it.
    /// - After a hang-up, the switch's own handle on the device module is the last one;
    ///   dropping it when done releases the module, which stops capture and playout.
    ///
    /// Not tried with real devices: CI has none, and tests never open a microphone.
    fn use_device(
        &self,
        kind: DeviceKind,
        device: Option<ChosenDevice>,
    ) -> BoxFuture<'static, Result<(), CallError>> {
        let platform = self.devices.clone();
        Box::pin(async move {
            // Headless: there are none to switch.
            let Some(platform) = platform else {
                return Ok(());
            };
            // Restarting the sound card blocks.
            tokio::task::spawn_blocking(move || {
                devices::select(&platform, kind, device.as_ref(), IfGone::Fail)
            })
            .await
            .map_err(|e| CallError::Devices(format!("switching stopped: {e}")))?
        })
    }

    /// The SDK's stats are async (libwebrtc gathers them on its own thread and calls
    /// back), so they're read on the runtime like mute is, not on a blocking thread.
    fn stats(&self) -> BoxFuture<'static, Result<MeasuredStats, CallError>> {
        let (room, totals) = (self.room.clone(), self.totals.clone());
        let watchers = self.watchers.clone();
        let direct = self.direct.measure();
        // Only once the model has run in this call.
        let noise_frames =
            Some(self.noise.frames())
                .filter(|f| f.frames > 0)
                .map(|f| NoiseFrames {
                    frames: f.frames,
                    late: f.late,
                    bursts: f.bursts,
                    stood_in: f.stood_in,
                });
        Box::pin(async move {
            let mut owners = owners(&room, &watchers);
            let camera_owners = camera_owners(&room);
            let voices = voices_to_come(&room);
            let besides = besides_voices(&room);
            let session = room
                .get_stats()
                .await
                .map_err(|e| CallError::Stats(e.to_string()))?;
            let both = [&session.publisher_stats[..], &session.subscriber_stats[..]];
            let mut besides = stats::bytes_of(&both, &besides);
            // Your camera's video isn't your share's: left out, as others' are (`owners`), and
            // so is a second share's.
            let sent = only_first_share(&room, session.publisher_stats);
            // How good the call is goes by voices: a game's sound is no part of that.
            let sounds = share_sound_tracks(&room);
            let mut lists = [sent, session.subscriber_stats]
                .map(|list| stats::without_sounds(list, &sounds))
                .to_vec();
            let direct = match direct {
                Some(direct) => stats::direct::add(direct.read().await, &mut lists, &mut owners),
                None => None,
            };
            let lists: Vec<_> = lists.iter().map(Vec::as_slice).collect();
            let mut totals = totals.lock().unwrap_or_else(|p| p.into_inner());
            let at = Instant::now();
            let (cameras, camera_totals) = stats::cameras(&lists, &camera_owners, &totals, at);
            let (mut measured, mut now) = stats::measure(&lists, &owners, &totals, at);
            now.set_cameras(camera_totals);
            *totals = now;
            if let Some(direct) = direct {
                direct.correct(&mut measured);
            }
            let mut voices = stats::voice_packets(&lists, &voices);
            for person in &mut measured.people {
                person.voice = voices.remove(&person.identity);
                person.besides_voice = besides.remove(&person.identity).unwrap_or(0);
            }
            measured.cameras = cameras;
            measured.noise_frames = noise_frames;
            Ok(measured)
        })
    }

    fn packets(&self) -> Option<Arc<dyn PacketLine>> {
        Some(Arc::new(Packets(self.room.local_participant())))
    }

    fn share(
        &self,
        slot: ShareSlot,
        target: ShareTarget,
        hide_app: bool,
    ) -> BoxFuture<'static, Result<ShareStarted, CallError>> {
        let room = self.room.clone();
        let sharing = self.sharers[slot.index()].share(room, target, hide_app);
        Box::pin(sharing)
    }

    fn switch_share(
        &self,
        slot: ShareSlot,
        target: ShareTarget,
        hide_app: bool,
    ) -> BoxFuture<'static, Result<(), CallError>> {
        let room = self.room.clone();
        let switching = self.sharers[slot.index()].switch(room, target, hide_app);
        Box::pin(switching)
    }

    fn share_up_to(&self, lines: u32) {
        self.sharers[ShareSlot::First.index()].up_to(lines);
    }

    fn stop_sharing(&self, slot: ShareSlot) -> BoxFuture<'static, ()> {
        let stopping = self.sharers[slot.index()].stop(self.room.clone());
        Box::pin(stopping)
    }

    fn share_sound(&self, on: bool, switched: u64) {
        let room = self.room.clone();
        match on {
            true => self.own_sound.turn_on(room, switched),
            false => self.own_sound.turn_off(room),
        }
    }

    fn listen(&self, to: Option<(&str, ShareVolume)>) {
        self.share_sounds.listen(&self.room, to);
    }

    fn share_only_sound(&self, id: u64) -> BoxFuture<'static, Result<(), CallError>> {
        let first = &self.sharers[ShareSlot::First.index()];
        Box::pin(first.share_program(self.room.clone(), id))
    }

    fn stop_only_sound(&self) {
        self.own_sound.stop_program(self.room.clone());
    }

    fn hold_back(&self, held: bool) {
        self.own_sound.hold_back(self.room.clone(), held);
    }

    fn watch(&self, identity: &str, slot: ShareSlot, frames: ShareFrames) {
        (self.watchers).watch(&self.room, identity, source_of(slot), None, frames);
        // The sound is the first's.
        if slot == ShareSlot::First {
            self.share_sounds.open(&self.room, identity, true);
        }
    }

    fn unwatch(&self, identity: &str, slot: ShareSlot) {
        if slot == ShareSlot::First {
            self.share_sounds.open(&self.room, identity, false);
        }
        self.watchers.unwatch(&self.room, identity, source_of(slot));
    }

    fn set_share_volume(&self, identity: &str, volume: ShareVolume) {
        self.share_sounds.set_volume(&self.room, identity, volume);
    }

    fn preview(&self, slot: ShareSlot, preview: Option<(PreviewSize, ShareFrames)>) {
        let as_captured = |size| SelfView {
            size,
            mirrored: false,
        };
        let preview = preview.map(|(size, frames)| (as_captured(size), frames));
        self.sharers[slot.index()].preview.set(preview);
    }

    fn start_camera(&self, setup: CameraSetup) -> BoxFuture<'static, Result<(), CallError>> {
        let Some(camera) = &self.camera else {
            return Box::pin(async { Err(CallError::Camera("this app has no camera".into())) });
        };
        Box::pin(camera.start(self.room.clone(), setup))
    }

    fn stop_camera(&self) -> BoxFuture<'static, ()> {
        match &self.camera {
            Some(camera) => Box::pin(camera.stop(self.room.clone())),
            None => Box::pin(async {}),
        }
    }

    fn watch_camera(&self, identity: &str, size: TileSize, frames: ShareFrames) {
        let size = Some(TrackDimension(size.width, size.height));
        self.watchers
            .watch(&self.room, identity, TrackSource::Camera, size, frames);
    }

    fn resize_camera(&self, identity: &str, size: TileSize) {
        let size = TrackDimension(size.width, size.height);
        self.watchers
            .resize(&self.room, identity, TrackSource::Camera, size);
    }

    fn unwatch_camera(&self, identity: &str) {
        self.watchers
            .unwatch(&self.room, identity, TrackSource::Camera);
    }

    fn camera_preview(&self, preview: Option<(SelfView, ShareFrames)>) {
        if let Some(camera) = &self.camera {
            camera.preview.set(preview);
        }
    }

    fn set_camera_look(&self, look: CameraLook) {
        if let Some(camera) = &self.camera {
            camera.set_look(look);
        }
    }

    fn direct(&self) -> Option<Arc<dyn DirectWay>> {
        Some(Arc::new(self.direct.clone()))
    }

    /// Nothing you say goes out from this call on, before any of the rest is under way.
    fn hang_up(mut self: Box<Self>) -> BoxFuture<'static, ()> {
        self.microphone.end();
        self.direct.stop();
        Box::pin(async move {
            self.stop_tasks();
            leaving::leave(&self.room).await;
            // Our processor out of the device module's capture (its model's thread stops).
            drop(self.hook.take());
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
        // Only now: a device's microphone too goes on until its call has left the room.
        if let Some(mouth) = &self.mouth {
            mouth.abort();
        }
    }
}

/// Who sends each remote track, audio or video, by the track's id (what libwebrtc's
/// stats call its `trackIdentifier`). Shares only while watched: an unwatched one stays
/// subscribed, paused (`crate::share::watch`), and isn't one you receive. Cameras and
/// second shares not at all: the stats measure first shares, and don't tell those apart yet. Nor a share's
/// sound: how well you hear someone is about their voice.
fn owners(room: &Room, watchers: &Watchers) -> HashMap<String, String> {
    let mut owners = HashMap::new();
    for person in room.remote_participants().values() {
        for publication in person.track_publications().values() {
            let source = publication.source();
            if matches!(source, TrackSource::Camera | TrackSource::Unknown)
                || is_share_sound(source)
                || source == TrackSource::Screenshare
                    && !watchers.watches(person.identity().as_str(), source)
            {
                continue;
            }
            let id = match publication.track() {
                Some(RemoteTrack::Audio(track)) => track.rtc_track().id(),
                Some(RemoteTrack::Video(track)) => track.rtc_track().id(),
                None => continue,
            };
            owners.insert(id, person.identity().to_string());
        }
    }
    owners
}

/// Whose voice each track is that should bring something now, by the track's id: not those
/// of someone muted, or whom you've silenced, or whom you hear directly.
fn voices_to_come(room: &Room) -> HashMap<String, String> {
    let mut voices = HashMap::new();
    for person in room.remote_participants().values() {
        for publication in person.track_publications().values() {
            if let Some(RemoteTrack::Audio(track)) = publication.track()
                && always_heard(publication)
                && publication.is_desired()
                && !publication.is_muted()
                && track.is_enabled()
            {
                voices.insert(track.rtc_track().id(), person.identity().to_string());
            }
        }
    }
    voices
}

/// Whose each track is that isn't a voice, by its id: cameras, shares and their sound.
fn besides_voices(room: &Room) -> HashMap<String, String> {
    let mut owners = HashMap::new();
    for person in room.remote_participants().values() {
        for publication in person.track_publications().values() {
            let id = match publication.track() {
                Some(RemoteTrack::Video(track)) => track.rtc_track().id(),
                Some(RemoteTrack::Audio(track)) if is_share_sound(publication.source()) => {
                    track.rtc_track().id()
                }
                _ => continue,
            };
            owners.insert(id, person.identity().to_string());
        }
    }
    owners
}

/// Who sends each camera this call is subscribed to, by the track's id: watched or
/// paused, so a paused one measures as the nothing it costs.
fn camera_owners(room: &Room) -> HashMap<String, String> {
    let mut owners = HashMap::new();
    for person in room.remote_participants().values() {
        for publication in person.track_publications().values() {
            if let (TrackSource::Camera, Some(RemoteTrack::Video(track))) =
                (publication.source(), publication.track())
            {
                owners.insert(track.rtc_track().id(), person.identity().to_string());
            }
        }
    }
    owners
}

/// `stats` less the sources of your camera and your second share, so what those send isn't
/// measured as your share.
fn only_first_share(room: &Room, stats: Vec<RtcStats>) -> Vec<RtcStats> {
    let others: Vec<String> = room
        .local_participant()
        .track_publications()
        .values()
        .filter(|p| matches!(p.source(), TrackSource::Camera | TrackSource::Unknown))
        .filter_map(|p| p.track().map(|t| t.rtc_track().id()))
        .collect();
    stats
        .into_iter()
        .filter(|s| match s {
            RtcStats::MediaSource(source) => !others.contains(&source.source.track_identifier),
            _ => true,
        })
        .collect()
}

/// The sound of every share in `room`, yours too, by the track's id.
fn share_sound_tracks(room: &Room) -> HashSet<String> {
    let ours = room.local_participant().track_publications().into_values();
    let ours = ours.filter(|p| is_share_sound(p.source()));
    let ours = ours.filter_map(|p| p.track().map(|t| t.rtc_track().id()));
    let people = room.remote_participants().into_values();
    let theirs = people.flat_map(|person| person.track_publications().into_values());
    let theirs = theirs.filter(|p| is_share_sound(p.source()));
    let theirs = theirs.filter_map(|p| p.track().map(|t| t.rtc_track().id()));
    ours.chain(theirs).collect()
}

/// Whether anyone's sound comes in from `room` now.
fn hears_someone(room: &Room) -> bool {
    let people = room.remote_participants().into_values();
    people
        .flat_map(|person| person.track_publications().into_values())
        .any(|publication| matches!(publication.track(), Some(RemoteTrack::Audio(_))))
}

/// The others speaking now. Not the event's own list: LiveKit sends only the speakers
/// whose level changed, and the SDK passes that on as if it were everyone (and the
/// steadier voices drop out). It does keep each person's latest word on them, which is
/// what's read here. You: the meter says, sooner.
fn others_speaking(room: &Room) -> Vec<HeardSpeaker> {
    room.remote_participants()
        .values()
        .filter(|p| p.is_speaking())
        .map(|p| HeardSpeaker {
            identity: p.identity().to_string(),
            level: p.audio_level(),
        })
        .collect()
}

/// How the others' connections are, by the server's last word on each. It judges by what is
/// lost and late of all they send and receive, about every five seconds. "Good" is its second
/// best, from about 8 % lost.
fn others_connections(room: &Room) -> Vec<HeardConnection> {
    let people = room.remote_participants().into_values();
    let connections = people.map(|person| HeardConnection {
        identity: person.identity().to_string(),
        quality: match person.connection_quality() {
            ConnectionQuality::Excellent => CallQuality::Good,
            ConnectionQuality::Good => CallQuality::Fair,
            ConnectionQuality::Poor | ConnectionQuality::Lost => CallQuality::Poor,
        },
    });
    let mut connections: Vec<_> = connections.collect();
    connections.sort_by(|a, b| a.identity.cmp(&b.identity));
    connections
}

/// Whether `person` has a microphone in the room other than `publication`: a new one may
/// come before the old one goes.
fn speaks_besides(person: &RemoteParticipant, publication: &RemoteTrackPublication) -> bool {
    (person.track_publications().values()).any(|p| always_heard(p) && p.sid() != publication.sid())
}

/// Whether nobody is in the room but you, as far as we were told.
fn is_empty(room: &Room) -> bool {
    room.remote_participants().is_empty()
}

/// Who is in the room.
fn present(room: &Room) -> Vec<Present> {
    let people = room.remote_participants().into_values();
    let present = people.map(|person| Present {
        identity: person.identity().to_string(),
        microphone: (person.track_publications().values()).any(always_heard),
    });
    present.collect()
}

/// What happens to the audio others send, as it arrives.
struct Hearing {
    ears: Option<Ears>,
    /// Which of their two ways a voice is heard, evened out.
    direct: Direct,
    /// Whose talking aside is.
    for_you: Arc<ForYou>,
    voices: Arc<EvenVoices>,
    own_volumes: Arc<OwnVolumes>,
    share_sounds: Arc<ShareSounds>,
}

/// What you send in the call.
struct Sending {
    microphone: Microphone,
    noise: CallNoise,
    share_sound: OwnSound,
    /// Everything but the microphone.
    sent: Vec<Sent>,
}

/// Headless only: hands what each person says to the call's `hear`.
struct Ears {
    hear: Hear,
    listening: Listening,
}

/// One task for each track heard; the call stops them.
#[derive(Clone, Default)]
struct Listening(Arc<Mutex<HashMap<TrackSid, JoinHandle<()>>>>);

impl Listening {
    fn listen(&self, track: &RemoteAudioTrack, identity: String, hear: Hear) {
        let ear = headless::listen(track.rtc_track(), identity, hear);
        if let Some(before) = self.lock().insert(track.sid(), ear) {
            before.abort();
        }
    }

    /// The track is gone. The next voice may get its place in the connection, and what's
    /// still listening there would hear that one under the wrong name.
    fn stop(&self, track: &TrackSid) {
        if let Some(ear) = self.lock().remove(track) {
            ear.abort();
        }
    }

    fn stop_all(&self) {
        self.lock().drain().for_each(|(_, ear)| ear.abort());
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<TrackSid, JoinHandle<()>>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Turns the room's events into the call's, until the room ends.
async fn follow(
    room: Arc<Room>,
    mut room_events: mpsc::UnboundedReceiver<RoomEvent>,
    events: CallEvents,
    hearing: Hearing,
    watchers: Arc<Watchers>,
    sending: Sending,
) {
    let Sending {
        microphone,
        noise,
        share_sound,
        sent,
    } = sending;
    let me = room.local_participant();
    let mut rights = HeldRights::new(May::by(|source| allowed(&me, source)), me.sid());
    // As last told.
    let mut connections = Vec::new();
    while let Some(event) = room_events.recv().await {
        if let Some(packet) = packets::received(&event) {
            events.send(packet);
            continue;
        }
        // One comes for each person, and the SDK keeps each one's. Someone who is back, or
        // whom you find as you are, begins anew, with no word of it.
        if matches!(
            event,
            RoomEvent::ConnectionQualityChanged { .. }
                | RoomEvent::ParticipantConnected(_)
                | RoomEvent::Reconnected
        ) {
            let now = others_connections(&room);
            if now != connections {
                connections = now.clone();
                events.send(CallEvent::Connections(now));
            }
        }
        if matches!(
            event,
            RoomEvent::ParticipantConnected(_)
                | RoomEvent::ParticipantDisconnected(_)
                | RoomEvent::Reconnected
        ) {
            noise.alone(is_empty(&room));
        }
        match event {
            RoomEvent::TrackPublished {
                publication,
                participant,
            } if is_share_sound(publication.source()) => {
                hearing.share_sounds.published(&publication, &participant);
            }
            RoomEvent::TrackPublished {
                publication,
                participant,
            } => {
                watchers.published(&publication, &participant);
                hearing.for_you.published(&publication, &participant);
            }
            // A voice too may be given back, to be asked for anew ([`keep_claimed`]): they
            // still have it in the room.
            RoomEvent::TrackUnsubscribed {
                publication,
                participant,
                ..
            } => {
                watchers.unsubscribed(&publication, &participant);
                if let Some(ears) = &hearing.ears {
                    ears.listening.stop(&publication.sid());
                }
            }
            RoomEvent::TrackUnpublished {
                publication,
                participant,
            } => {
                watchers.unsubscribed(&publication, &participant);
                if always_heard(&publication) && !speaks_besides(&participant, &publication) {
                    hearing.direct.gone(participant.identity().as_str());
                }
            }
            RoomEvent::TrackSubscribed {
                track: RemoteTrack::Audio(track),
                publication,
                participant,
            } if is_share_sound(publication.source()) => {
                let sounds = &hearing.share_sounds;
                sounds.subscribed(&track, &publication, &participant);
            }
            RoomEvent::TrackSubscribed {
                track,
                publication,
                participant,
            } => {
                watchers.subscribed(&track, &publication, &participant);
                if let RemoteTrack::Audio(track) = track {
                    let identity = participant.identity().to_string();
                    let own = hearing.own_volumes.arrived(&publication, &identity);
                    let voice = always_heard(&publication);
                    if voice {
                        hearing.direct.relayed(&identity, &track.rtc_track(), own);
                    } else if !hearing.for_you.wants(&publication, &participant) {
                        // An aside that isn't for you any more, though it was when it came;
                        // or nothing we know. Silent, as nothing of ours is on it.
                        continue;
                    } else {
                        // Theirs too, beside the other: it never comes directly.
                        let voice = Box::new(hearing.voices.aside(&identity, own));
                        #[cfg(test)]
                        let voice = hearing.voices.seen(voice);
                        track.rtc_track().set_playout_processor(voice);
                    }
                    if let Some(ears) = &hearing.ears {
                        let hear = ears.hear.clone();
                        let hear = if voice {
                            hearing.direct.relay_ear(&identity, hear)
                        } else {
                            hear
                        };
                        ears.listening.listen(&track, identity, hear);
                    }
                }
            }
            RoomEvent::ParticipantConnected(person) => {
                hearing.direct.joined(person.identity().as_str());
            }
            RoomEvent::ParticipantDisconnected(person) => {
                hearing.direct.left(person.identity().as_str());
            }
            RoomEvent::LocalTrackRepublished { publication, .. } => {
                if publication.source() == TrackSource::Microphone && !asides::is_ours(&publication)
                {
                    microphone.republished(&room, &publication).await;
                }
                for sent in &sent {
                    sent.republished(&room, &publication).await;
                }
            }
            RoomEvent::ParticipantPermissionChanged {
                participant: Participant::Local(_),
                permission,
            } => {
                let may = rights.said(May::by(|source| {
                    permission.as_ref().is_none_or(|may| {
                        let sources = may.can_publish_sources().map(TrackSource::from);
                        may_send(source, may.can_publish, sources)
                    })
                }));
                follow_rights(&room, may, &hearing.direct, &microphone, &share_sound).await;
            }
            RoomEvent::ActiveSpeakersChanged { .. } => {
                events.send(CallEvent::Speakers(others_speaking(&room)));
            }
            RoomEvent::Reconnecting => {
                rights.reconnecting();
                hearing.direct.reconnecting();
                events.send(CallEvent::Reconnecting);
            }
            RoomEvent::Reconnected => {
                match rights.reconnected(me.sid()) {
                    After::AsBefore => {}
                    After::Now(may) => {
                        follow_rights(&room, may, &hearing.direct, &microphone, &share_sound).await;
                    }
                    After::Doubtful => {
                        tracing::info!("back with more rights than before: a fresh pass will say");
                        microphone.end();
                        hearing.direct.stop();
                        share_sound.fall_silent();
                        events.send(CallEvent::Ended(CallEnd::Lost));
                        return;
                    }
                }
                // First, so the call is never said to be back with you in it when you aren't.
                microphone.reconnected(&room, &events);
                watchers.ask_again(&room);
                hearing.direct.reconnected(&present(&room));
                events.send(CallEvent::Reconnected);
                let lost: Vec<_> = sent.iter().filter(|sent| sent.is_lost(&room)).collect();
                if (lost.iter()).any(|sent| sent.source() == TrackSource::Screenshare) {
                    // The share is over, and its sound with it: not once more until that's
                    // been dealt with.
                    drop(share_sound.offer(None));
                }
                for sent in lost {
                    tracing::warn!(source = ?sent.source(), "not in the room after a reconnect");
                    if let Some(ended) = ended_by_reconnect(sent.source()) {
                        events.send(ended);
                    }
                }
                share_sound.reconnected(&room).await;
            }
            RoomEvent::Disconnected { reason } => {
                events.send(CallEvent::Ended(end_of(reason.into())));
                return;
            }
            _ => {}
        }
    }
    events.send(CallEvent::Ended(CallEnd::Lost));
}

/// Send what you `may`, and nothing else.
async fn follow_rights(
    room: &Arc<Room>,
    may: May,
    direct: &Direct,
    microphone: &Microphone,
    sound: &OwnSound,
) {
    let may_speak = may.send(TrackSource::Microphone);
    // First: taking the other track out waits for the server.
    direct.may_speak(may_speak);
    microphone.rights_changed(room, may_speak).await;
    let may_share_sound = may.send(TrackSource::ScreenshareAudio);
    sound.rights_changed(room, may_share_sound).await;
}

/// What to say of a track from `source` that a reconnect left out of the room. Nothing of
/// a share's sound, which is put back ([`OwnSound::reconnected`]).
fn ended_by_reconnect(source: TrackSource) -> Option<CallEvent> {
    let why = "it couldn't be sent again after the connection dropped";
    let end = CaptureEnd::Failed(why.into());
    match source {
        TrackSource::Camera => Some(CallEvent::CameraEnded(end)),
        source => slot_of(source).map(|slot| CallEvent::ShareEnded(slot, end)),
    }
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

/// A call's room, before its microphone track goes in: others' screen shares and
/// cameras only when watched (see `crate::share::watch`); dynacast, so a camera layer
/// nobody receives isn't encoded; and the jitter buffer's fast accelerate while its
/// tuning is switched on ([`crate::neteq`]; off by default).
///
/// All its sections go over one transport from the first offer on, as they do in the end
/// (`max_bundle`). Otherwise a slow computer finds its addresses once for each of the eight
/// until the server answers, and lists them all in its next offer. LiveKit (1.14) refuses
/// one that is too long (264 addresses), without a word to the app: whoever comes later is
/// never heard there.
fn room_options() -> RoomOptions {
    let mut options = RoomOptions::default();
    options.auto_subscribe = false;
    options.dynacast = true;
    options.rtc_config.audio_jitter_buffer_fast_accelerate = crate::neteq::tuning();
    options.rtc_config.max_bundle = true;
    options
}

/// How the microphone track is published: with [`VOICE_BITRATE`], and the SDK's DTX
/// (next to nothing sent in pauses) and RED (each packet also carries the one before,
/// so a single lost packet is recovered).
fn microphone_publish_options() -> TrackPublishOptions {
    TrackPublishOptions {
        source: TrackSource::Microphone,
        audio_encoding: Some(AudioEncoding {
            max_bitrate: VOICE_BITRATE,
        }),
        ..Default::default()
    }
}

/// Sets libwebrtc's part of a noise suppression chain on the microphone track: its own
/// suppressor and gain control, which run in the device module's audio processing.
/// Echo cancellation stays on.
fn set_chain(track: &LocalAudioTrack, chain: Chain) {
    let options = AudioSourceOptions {
        echo_cancellation: true,
        noise_suppression: chain.webrtc_noise_suppression,
        auto_gain_control: chain.webrtc_gain_control,
    };
    if let Err(e) = track.rtc_track().set_audio_processing_options(options) {
        tracing::warn!(error = %e, "setting the microphone's audio processing");
    }
}

/// How many calls have a microphone track open for what you say. Held while the device
/// module is told, so the last word it gets is the one that holds.
static OPEN_MICROPHONES: Mutex<usize> = Mutex::new(0);

/// Keeps the microphone's device closed unless a call has a track open for what you say:
/// whatever else the engine records for meanwhile gets silence in its place. Closed from
/// here on, before a call's first track, as a factory begins with it open. Each call says
/// when it opens and closes its own, in turn.
fn device_in_silence() -> InSilence {
    let runtime = LkRuntime::instance();
    let tell = move |open: usize| runtime.pc_factory().set_adm_recording_silent(open == 0);
    let lock = || OPEN_MICROPHONES.lock().unwrap_or_else(|p| p.into_inner());
    tell(*lock());
    Arc::new(move |silent| {
        let mut open = lock();
        *open = match silent {
            true => open.saturating_sub(1),
            false => *open + 1,
        };
        tell(*open);
    })
}

/// Our processor in the capture hook of the audio processing every device call's
/// capture goes through, until dropped. The hook is shared: a call that ends after the
/// next one installed its processor leaves that one in place.
struct Hook {
    slot: CapturePostProcessor,
    /// Which install this is (see [`INSTALLED`]).
    install: u64,
}

/// The latest install, counted from 1. Held while setting or clearing the hook.
static INSTALLED: Mutex<u64> = Mutex::new(0);

impl Hook {
    fn install(processor: Gated) -> Hook {
        let slot = LkRuntime::instance().pc_factory().capture_post_processor();
        let mut installed = INSTALLED.lock().unwrap_or_else(|p| p.into_inner());
        *installed += 1;
        slot.set(Box::new(processor));
        Hook {
            slot,
            install: *installed,
        }
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        let installed = INSTALLED.lock().unwrap_or_else(|p| p.into_inner());
        if *installed == self.install {
            self.slot.clear();
        }
    }
}

/// The platform's microphone and speakers, with echo cancellation, noise suppression and
/// automatic gain on, set to `selection` before anything is captured or played. Which
/// noise suppression and gain control run is the call's preset's ([`set_chain`]).
fn open_devices(selection: &DeviceSelection) -> Result<Opened, CallError> {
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
    // set them. A device that can't be had doesn't stop the call: a pick gone since
    // client-core listed gives way to the default, and client-core hears why.
    let select = |kind| devices::select(&devices, kind, selection.of(kind), IfGone::UseDefault);
    let at_start = (select(DeviceKind::Input), select(DeviceKind::Output));
    let listed = devices::list_with(&devices);
    let playout = DeviceSpeakers::new(devices.clone()).map(Follower::new);
    Ok(Opened {
        platform: devices,
        listed,
        at_start,
        playout,
    })
}

/// Why there is no room, without the `pass` in it.
fn no_room(e: &RoomError, pass: &str) -> CallError {
    let why = without(&e.to_string(), pass);
    match e {
        // What LiveKit says when asked why (`/rtc/validate`). A refusal without that may be
        // a server in trouble.
        RoomError::Engine(EngineError::Signal(SignalError::Client(status, _)))
            if matches!(status.as_u16(), 401 | 403) =>
        {
            CallError::PassRefused(why)
        }
        _ => CallError::Connect(why),
    }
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
mod alone_tests;
#[cfg(test)]
mod aside_tests;
#[cfg(test)]
mod camera_layer_tests;
#[cfg(test)]
mod fresh_start_tests;
#[cfg(test)]
mod held_rights_tests;
#[cfg(test)]
mod microphone_tests;
#[cfg(test)]
mod mute_tests;
#[cfg(test)]
mod next_share_tests;
#[cfg(test)]
mod opened_again_tests;
#[cfg(test)]
mod receiving_tests;
#[cfg(test)]
pub(crate) mod reconnect_tests;
#[cfg(test)]
mod relay;
#[cfg(test)]
mod reused_place_tests;
#[cfg(test)]
mod share_size_tests;
#[cfg(test)]
mod share_sound_tests;
#[cfg(test)]
mod sounds_tests;
#[cfg(test)]
mod stopped_share_tests;
#[cfg(test)]
mod switch_tests;
#[cfg(test)]
mod two_shares_tests;
#[cfg(test)]
mod voices_tests;

/// A test's turn with the device module's switch, which all calls in a process share.
#[cfg(test)]
pub(crate) async fn device_alone() -> Alone {
    static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    Alone {
        _turn: ALONE.lock().await,
    }
}

/// The turn of [`device_alone`]. After it the device is open to whatever records, as a factory
/// begins with it: left closed, the made-up device of every later test in the process records.
#[cfg(test)]
pub(crate) struct Alone {
    _turn: tokio::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for Alone {
    fn drop(&mut self) {
        let runtime = LkRuntime::instance();
        runtime.pc_factory().set_adm_recording_silent(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A factory begins with the device open to whatever records. No test has a microphone:
    /// this goes by what the device module is asked for.
    #[tokio::test]
    async fn the_device_is_closed_unless_a_call_has_a_microphone_open() {
        let _alone = device_alone().await;
        let runtime = LkRuntime::instance();
        let is_closed = || runtime.pc_factory().adm_recording_silent();
        runtime.pc_factory().set_adm_recording_silent(false);
        let one = device_in_silence();
        assert!(is_closed(), "from before a call's first track");
        let another = device_in_silence();
        one(false);
        assert!(!is_closed());
        another(false);
        one(true);
        assert!(!is_closed(), "the other call still has one open");
        another(true);
        assert!(is_closed());
    }

    /// With the switch left on, the made-up device of every later test in the process records.
    #[tokio::test]
    async fn a_tests_turn_leaves_the_device_as_a_factory_begins_with_it() {
        let runtime = LkRuntime::instance();
        {
            let _alone = device_alone().await;
            runtime.pc_factory().set_adm_recording_silent(true);
        }
        let _alone = device_alone().await;
        assert!(!runtime.pc_factory().adm_recording_silent());
    }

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
    fn a_refused_pass_is_told_from_a_server_in_trouble() {
        use tokio_tungstenite::tungstenite::http::StatusCode;
        let why = |e: SignalError| no_room(&EngineError::from(e).into(), "eyJ.secret.sig");
        let said = "invalid token: revoked, eyJ.secret.sig".to_owned();
        let refused = why(SignalError::Client(StatusCode::UNAUTHORIZED, said.clone()));
        let CallError::PassRefused(why_refused) = refused else {
            panic!("{refused}");
        };
        assert!(why_refused.contains("revoked") && !why_refused.contains("secret"));
        for trouble in [
            SignalError::Client(StatusCode::TOO_MANY_REQUESTS, said.clone()),
            SignalError::Server(StatusCode::SERVICE_UNAVAILABLE, said),
            // Nobody said why: it may stand for a server in trouble.
            SignalError::Handshake {
                status: StatusCode::UNAUTHORIZED,
            },
        ] {
            assert!(matches!(why(trouble), CallError::Connect(_)));
        }
    }

    #[test]
    fn the_microphone_goes_out_with_room_for_a_clear_voice() {
        let options = microphone_publish_options();
        assert_eq!(options.source, TrackSource::Microphone);
        let ceiling = options.audio_encoding.map(|e| e.max_bitrate);
        assert_eq!(ceiling, Some(VOICE_BITRATE));
        let default = livekit::options::audio::MUSIC.encoding.max_bitrate;
        assert!(
            ceiling.is_some_and(|c| c > default),
            "more than the SDK's default"
        );
        assert!(options.dtx, "pauses still cost next to nothing");
        assert!(options.red, "a single lost packet is still recovered");
    }

    #[test]
    fn a_call_watches_shares_by_choice() {
        assert!(!room_options().auto_subscribe);
    }

    #[test]
    fn a_layer_nobody_receives_isnt_encoded() {
        assert!(room_options().dynacast);
    }

    /// With no answer yet, as on a computer that is slow to take it.
    #[tokio::test]
    async fn an_offer_lists_each_address_once() {
        use livekit::webrtc::MediaType;
        use livekit::webrtc::peer_connection::OfferOptions;
        use livekit::webrtc::rtp_transceiver::{RtpTransceiverDirection, RtpTransceiverInit};

        let runtime = LkRuntime::instance();
        let factory = runtime.pc_factory();
        let peer = factory
            .create_peer_connection(room_options().rtc_config)
            .unwrap();
        for media in [MediaType::Audio, MediaType::Video].repeat(3) {
            let hears = RtpTransceiverInit {
                direction: RtpTransceiverDirection::RecvOnly,
                stream_ids: Vec::new(),
                send_encodings: Vec::new(),
            };
            peer.add_transceiver_for_media(media, hears).unwrap();
        }
        let (tell, mut found) = mpsc::unbounded_channel();
        peer.on_ice_candidate(Some(Box::new(move |c| drop(tell.send(c.sdp_mid())))));
        let offer = peer.create_offer(OfferOptions::default()).await.unwrap();
        peer.set_local_description(offer).await.unwrap();
        // They come within milliseconds, for each section that looks for them.
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let mut sections = Vec::new();
        while let Ok(section) = found.try_recv() {
            sections.push(section);
        }
        sections.dedup();
        assert_eq!(sections.len(), 1, "{sections:?}");
        peer.close();
    }

    const TUNING_TEST: &str = "call::tests::the_jitter_buffer_tuning_is_off_unless_switched_on";

    #[test]
    fn the_jitter_buffer_tuning_is_off_unless_switched_on() {
        use crate::neteq::{DELAY_MANAGER_TRIAL, TUNING_ENV, tuning};

        let switched_on = std::env::var_os(TUNING_ENV).is_some_and(|v| v == "1");
        // Making the factory opens no device (the platform's audio module comes later,
        // with the first call that uses devices).
        let runtime = LkRuntime::instance();
        let factory = runtime.pc_factory();
        assert_eq!(tuning(), switched_on);
        assert_eq!(
            factory.field_trial(DELAY_MANAGER_TRIAL),
            if switched_on {
                "forget_factor:0.98,resample_interval_ms:200"
            } else {
                ""
            },
            "the glue's (third_party/webrtc-sys/src/peer_connection_factory.cpp)"
        );
        assert_eq!(
            room_options()
                .rtc_config
                .audio_jitter_buffer_fast_accelerate,
            switched_on,
            "both parts, by the one switch"
        );
        // Nothing for NetEq's other trials (no parser behind them in this libwebrtc),
        // nor anything for video.
        for unset in [
            "WebRTC-Audio-NetEqDecisionLogicConfig",
            "WebRTC-Audio-NetEqSmartFlushing",
            "WebRTC-Video-BalancedDegradation",
            "WebRTC-ForcePlayoutDelay",
        ] {
            assert_eq!(factory.field_trial(unset), "", "{unset}");
        }
        // The SDK's own trials are as they were.
        assert_eq!(factory.field_trial("WebRTC-IceHandshakeDtls"), "Enabled");
        assert_eq!(factory.field_trial("WebRTC-FlexFEC-03"), "Enabled");

        // Switched on: in a process of its own, as the glue reads the switch once, when
        // the first factory is made.
        if !switched_on {
            let ran = std::process::Command::new(std::env::current_exe().unwrap())
                .env(TUNING_ENV, "1")
                .args(["--exact", TUNING_TEST, "--test-threads=1"])
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&ran.stdout);
            assert!(ran.status.success(), "{said}");
            assert!(said.contains("1 passed"), "it ran: {said}");
        }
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
