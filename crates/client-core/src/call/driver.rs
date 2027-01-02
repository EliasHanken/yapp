//! Makes the call follow the seat: connected while this device holds a seat, to that
//! seat's room, sending and hearing as your mute, deafen and push-to-talk say, on the
//! microphone and speakers you picked (or the stand-ins while they're gone).
//!
//! It also carries your screen shares in the call and the shares you watch ([`share`]),
//! and keeps what the server shows of yours in step ([`announce`]); and your
//! camera and others' ([`super::camera`], carried out in [`camera`]).
//!
//! One task per client, started with it when the app gave a [`CallEngine`]. It wakes
//! when voice state or your device pick changes, when the call reports something, when
//! a retry is due, when the call is due to be sampled ([`stats`]), and when you start or
//! stop sharing or watching.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use time::OffsetDateTime;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::time::Instant;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::share::{MediaSource, ShareSlot, StartShareRequest};

mod aside;
mod camera;
mod direct;
mod listening;
mod only_sound;
mod watching;

use super::announce::{Announcer, Answer, Claim, Outcome, Refusal};
use super::camera::{RecentSpeakers, TileSize};
use super::listening::Listening;
use super::one_call;
use super::person_volume::PersonVolumes;
use super::speaking::Speaking;
use super::{
    Asks, BoxFuture, Call, CallCommand, CallContact, CallControls, CallEngine, CallError,
    CallEvent, CallEvents, CallPath, CallQuiet, CallState, CameraStop, DeviceKind, DeviceSelection,
    HeardSpeaker, MediaPass, MicrophoneState, NoiseSuppressionState, PICK_WAIT, PreviewSize,
    ScreenShare, SelfView, ShareAsk, ShareError, ShareFrames, ShareId, ShareSoundState,
    ShareStarted, ShareStop, ShareTarget, ShareVolume, SoundRoute, SoundToPlay, Speaker,
    app_in_shares, company, delay, devices, effects, even_voices, microphone, noise, person_volume,
    quieter_shares, share, share_volume, stats, terminals, voice_places,
};
use crate::api::ApiError;
use crate::client::ClientEvent;
use crate::engine::Shared;
use crate::voice;

/// Connecting takes a few round trips; past this the media server isn't answering.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// How long a call waits to know whom you've blocked, where that was never read.
const BLOCKS_TIMEOUT: Duration = Duration::from_secs(2);
/// Waits between attempts to connect, doubling up to the cap, with jitter so that a
/// room full of people dropped at once don't all come back in the same instant.
const RETRY_FIRST: Duration = Duration::from_millis(500);
const RETRY_CAP: Duration = Duration::from_secs(15);
/// Without a media service the answer won't change soon: ask again rarely.
const UNAVAILABLE_RETRY: Duration = Duration::from_secs(30);
/// Hanging up tells the media server we've gone; on a dead network that never finishes.
/// Past this we stop waiting (the media server notices by itself), so leaving, moving
/// and shutting down never hang on it.
const HANG_UP_TIMEOUT: Duration = Duration::from_secs(2);
/// Switching devices stops and restarts the sound card; past this something is stuck,
/// and we stop waiting (the engine keeps the microphone as the controls say, however
/// late the switch ends).
const SWITCH_TIMEOUT: Duration = Duration::from_secs(2);
/// Starting a share finds the window, publishes the track and starts capture; past
/// this something is stuck, and the share is given up.
const SHARE_START_TIMEOUT: Duration = Duration::from_secs(15);
/// Stopping one stops capture and takes the track out of the call.
const SHARE_STOP_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a stopped share waits for the server to take it back, before the next may start.
/// Past that the server still hears of the stop first ([`Announcer`]).
const TAKE_BACK_TIMEOUT: Duration = Duration::from_secs(5);

/// How long starting a share of `target` may take.
fn start_timeout(target: ShareTarget) -> Duration {
    match target {
        // The engine waits this long for the person in the system's picker, then starts.
        ShareTarget::SystemPicker => PICK_WAIT + SHARE_START_TIMEOUT,
        ShareTarget::Window(_) | ShareTarget::Screen(_) => SHARE_START_TIMEOUT,
    }
}

/// A share the call receives.
#[derive(Clone, Copy)]
struct Received {
    /// Since when it has been on, once known: another time is another share.
    since: Option<OffsetDateTime>,
    /// How loud its sound was last to play.
    volume: ShareVolume,
}

/// A call that is up, and what it was last told.
struct Live {
    room: ChannelId,
    /// How many lines of your share it was told to send at most.
    share_up_to: u32,
    /// Which stay there it's for ([`crate::voice::Voices::stay`]): the next gets a call of its own.
    stay: u64,
    call: Box<dyn Call>,
    events: mpsc::UnboundedReceiver<CallEvent>,
    controls: CallControls,
    /// Whether it was told that you may not speak in it.
    held_back: bool,
    /// How loud it was told to play whom; the usual for everyone else.
    volumes: PersonVolumes,
    /// The devices it was last asked to use, whether or not that worked: one that
    /// failed isn't asked for again until what it should use changes.
    asked: DeviceSelection,
    /// A device switch under way. One at a time; mute and the like don't wait for it.
    switching: Option<Switching>,
    /// Samples how the call is doing; goes with it.
    sampler: stats::Sampler,
    /// The engine says it's connecting again.
    reconnecting: bool,
    /// Reports your round trip to the server; goes with it.
    reporter: delay::Reporter,
    /// The others speaking in it, as the engine last said: it says so only as that changes.
    heard: Vec<HeardSpeaker>,
    /// Who shows as speaking in it.
    speaking: Speaking,
    /// Your shares in it, by [`ShareSlot::index`].
    shares: [LiveShare; 2],
    /// How often the first came to show something else since it started.
    switched: u64,
    /// Which shares it receives.
    watching: HashMap<ShareId, Received>,
    /// The sound it plays that someone shares without a picture, and how loud.
    listening: Option<(Listening, ShareVolume)>,
    /// How it draws your own shares for you, where it does.
    previewing: [Option<PreviewSize>; 2],
    /// Your camera in it.
    camera: camera::LiveCamera,
    /// Whose cameras it receives, with each one's watch number and size.
    cameras: HashMap<UserId, (u64, TileSize)>,
    /// How it draws your own camera for you, if it does.
    camera_previewing: Option<SelfView>,
    /// The revision of your camera effect it was last given ([`effects::revision`]).
    look_rev: Option<u64>,
    /// Goes last, once it has hung up: then another client's call may open the microphone.
    _line: one_call::Line,
}

/// One of your shares in a call that is up.
enum LiveShare {
    Off,
    Starting {
        target: ShareTarget,
        done: BoxFuture<'static, Result<ShareStarted, CallError>>,
        /// Whoever asked, waiting for the outcome.
        reply: oneshot::Sender<Result<(), ShareError>>,
        /// Whether it shows this app, if that changed before `done` was heard.
        shows_this_app: Option<bool>,
    },
    On(ShareTarget),
    /// On, and about to show something else. The engine's word that it does
    /// ([`CallEvent::ShareSwitched`]) comes among its other events, not with `done`.
    Switching {
        from: ShareTarget,
        /// `None` once it's done well, and only that word is missing.
        done: Option<BoxFuture<'static, Result<(), CallError>>>,
        reply: oneshot::Sender<Result<(), ShareError>>,
    },
}

impl LiveShare {
    /// What others see in it.
    fn shows(&self) -> Option<ShareTarget> {
        match self {
            LiveShare::On(target) | LiveShare::Switching { from: target, .. } => Some(*target),
            LiveShare::Off | LiveShare::Starting { .. } => None,
        }
    }

    /// Whether something is on its way there, perhaps with the system's picker open.
    fn is_on_its_way(&self) -> bool {
        matches!(
            self,
            LiveShare::Starting { .. } | LiveShare::Switching { .. }
        )
    }
}

struct Switching {
    kind: DeviceKind,
    /// Done, with why not if it didn't work.
    done: BoxFuture<'static, Result<(), String>>,
}

/// What a call that is up did next.
enum FromCall {
    Event(Option<CallEvent>),
    Switched(DeviceKind, Result<(), String>),
    Sample(stats::Sampling),
    /// Someone who stopped speaking has shown long enough.
    HoldOver,
    /// Starting the share there ended, either way.
    ShareStarted(ShareSlot, Result<ShareStarted, CallError>),
    /// Showing something else in the share there is done, or didn't work.
    ShareSwitched(ShareSlot, Result<(), CallError>),
    /// The person said yes or no to the system's question about the camera.
    CameraAllowed(Result<(), CallError>),
    /// The server answered that your camera is on.
    CameraAnnounced(Result<(), ApiError>),
    /// Starting your camera ended, either way.
    CameraStarted(Result<(), CallError>),
    /// The server answered a report of your round trip.
    Reported(delay::Reported),
}

/// Why no call came up this time.
enum NoCall {
    /// Nothing to connect with now (no media service, or none this engine speaks).
    Unavailable,
    /// The seat moved while we fetched the pass.
    Moved,
    /// A join from this device is on its way, with a pass: its answer wakes us.
    Joining,
    /// The microphone or speakers wouldn't open: waits for you to act.
    NoDevices,
    /// The media server didn't take the pass, such as one it voided as we were taken out.
    PassRefused,
    /// Worth trying again soon.
    Failed,
}

pub(crate) async fn run(
    sh: Arc<Shared>,
    engine: Arc<dyn CallEngine>,
    commands: mpsc::UnboundedReceiver<CallCommand>,
) {
    let direct = direct::GoingDirect::new(sh.user.id);
    let mut driver = Driver {
        wake: sh.events.subscribe(),
        sh,
        engine,
        live: None,
        wanted: (None, 0),
        retry: Retry::default(),
        commands,
        telling_shares: Default::default(),
        camera_announcer: Announcer::default(),
        camera_announcing: None,
        recent: RecentSpeakers::default(),
        direct,
        aside: aside::GoingAside::new(),
        telling: watching::Telling::default(),
        telling_listening: listening::TellingListening::default(),
        only_sound: only_sound::GoingOnlySound::default(),
    };
    loop {
        if driver.follow_seat().await == Next::Stop {
            break;
        }
        if driver.wait().await == Next::Stop {
            break;
        }
    }
    // What was asked and not looked at yet goes unanswered from here on.
    driver.commands.close();
    camera::end(&driver.sh, driver.live.as_mut(), CameraStop::Left);
    driver.only_sound.call_over(&driver.sh, ShareStop::Left);
    hang_up(&driver.sh, driver.live.take(), ShareStop::Left).await;
    crate::soundboard::follow(&driver.sh, None);
}

struct Driver {
    sh: Arc<Shared>,
    engine: Arc<dyn CallEngine>,
    wake: broadcast::Receiver<ClientEvent>,
    live: Option<Live>,
    /// The room last wanted, and in which stay; a new one starts the attempts afresh.
    wanted: (Option<ChannelId>, u64),
    retry: Retry,
    /// Start and stop sharing, and watching changes, from the app.
    commands: mpsc::UnboundedReceiver<CallCommand>,
    /// What the server shows of your shares follows them, by [`ShareSlot::index`].
    telling_shares: [TellingShare; 2],
    /// What the server shows of your camera follows it, once it's on.
    camera_announcer: Announcer<bool>,
    camera_announcing: Option<BoxFuture<'static, Answer>>,
    /// Who spoke last, for which cameras come first.
    recent: RecentSpeakers,
    /// The connection straight to the other person's device.
    direct: direct::GoingDirect,
    /// Those you talk aside to, and those who do to you.
    aside: aside::GoingAside,
    /// The server hears which shares you watch.
    telling: watching::Telling,
    /// And whose sound you listen to.
    telling_listening: listening::TellingListening,
    /// The sound you share without a picture.
    only_sound: only_sound::GoingOnlySound,
}

/// Telling the server about one of your shares.
#[derive(Default)]
struct TellingShare {
    announcer: Announcer<Claim>,
    /// It being told, with its answer to come.
    announcing: Option<BoxFuture<'static, Answer>>,
    /// [`Announcer::may_be_shown`], for whoever waits until it isn't.
    shown: watch::Sender<bool>,
}

impl TellingShare {
    /// The server took it back, or that takes too long.
    fn taken_back(&self) -> impl Future<Output = ()> + Send + use<> {
        let mut shown = self.shown.subscribe();
        async move {
            let gone = shown.wait_for(|shown| !shown);
            if tokio::time::timeout(TAKE_BACK_TIMEOUT, gone).await.is_err() {
                tracing::warn!("the server still shows a share that was stopped");
            }
        }
    }

    fn note_shown(&self) {
        self.shown.send_replace(self.announcer.may_be_shown());
    }

    /// The next answer about any of `both`, and which that was about.
    async fn answered(both: &mut [TellingShare; 2]) -> (ShareSlot, Answer) {
        let [first, second] = both;
        tokio::select! {
            answer = answered(&mut first.announcing) => (ShareSlot::First, answer),
            answer = answered(&mut second.announcing) => (ShareSlot::Second, answer),
        }
    }
}

#[derive(PartialEq, Eq)]
enum Next {
    Continue,
    /// You're signing out, or the client is shutting down.
    Stop,
}

impl Driver {
    /// Bring the call in line with the seat and the controls: hang up, connect or
    /// apply, as needed.
    async fn follow_seat(&mut self) -> Next {
        let next = self.follow_seat_call().await;
        if next == Next::Continue {
            self.follow_watching();
            self.follow_listening();
            self.follow_only_sound();
            self.follow_preview();
            self.announce();
            self.follow_cameras();
            self.follow_camera_preview();
            self.announce_camera();
            self.follow_direct();
            crate::soundboard::follow(&self.sh, self.wanted.0);
        }
        next
    }

    async fn follow_seat_call(&mut self) -> Next {
        loop {
            let sh = &self.sh;
            if sh.calls_end.is_cancelled() {
                return Next::Stop;
            }
            let (want, stay) = sh.voice.here_now();
            if (want, stay) != self.wanted {
                self.wanted = (want, stay);
                self.retry.reset();
                // Before connecting, which may take a while.
                crate::soundboard::follow(sh, want);
            }
            if self.live.as_ref().is_some_and(|l| l.stay != stay) {
                self.direct.call_over();
                self.only_sound.call_over(sh, ShareStop::Left);
                hang_up(sh, self.live.take(), ShareStop::Left).await;
                self.aside.call_over(sh);
                self.retry.reset();
            }
            self.follow_aside();
            let sh = &self.sh;
            match (self.live.as_mut(), want) {
                (Some(live), Some(_)) => {
                    let controls = controls(sh);
                    if controls != live.controls {
                        live.call.apply(controls);
                        live.controls = controls;
                    }
                    // Offline and until the server has said who sits where, it holds on.
                    let held =
                        sh.voice.held_back().is_some() || live.held_back && !sh.voice.seats_known();
                    if held != live.held_back {
                        live.call.hold_back(held);
                        live.held_back = held;
                    }
                    follow_volumes(sh, live);
                    let look_rev = effects::revision(sh);
                    if live.look_rev != Some(look_rev) {
                        live.call.set_camera_look(effects::look(sh));
                        live.look_rev = Some(look_rev);
                    }
                    hush(sh, live);
                    show_others(sh, live);
                    if live.switching.is_none() {
                        start_switch(live, devices::selection(sh));
                    }
                }
                (None, Some(room)) if self.retry.due() => {
                    let state = if self.retry.attempts > 0 {
                        CallState::Reconnecting
                    } else {
                        CallState::Connecting
                    };
                    set_state(sh, state);
                    let asks = &sh.calls.asks;
                    let shut = self.aside.begins_shut(sh) || asks.takes_your_voice();
                    // Leaving or moving while connecting gives the connect up (dropping
                    // it closes what it opened); mute and the like are applied once it's
                    // up, below.
                    let attempt = tokio::select! {
                        _ = sh.calls_end.cancelled() => return Next::Stop,
                        () = stay_ends(&mut self.wake, sh, stay) => continue,
                        // Your voice could be out before the call is told: begun anew it's shut.
                        () = asks.held(), if !shut => continue,
                        attempt = connect(sh, self.engine.as_ref(), (room, stay), shut) => attempt,
                    };
                    match attempt {
                        Ok(live) => {
                            sh.calls.set_up_in(Some(live.room));
                            terminals::line_is(sh, live.call.packets());
                            sh.calls.asks.voice_is(live.call.own_voice());
                            self.live = Some(live);
                            self.retry.reset();
                            set_state(sh, CallState::Connected);
                            stats::began(sh);
                            delay::refresh(sh);
                        }
                        // The frame saying where the seat went is on its way; it wakes us.
                        Err(NoCall::Moved) => self.retry.back_off(),
                        Err(NoCall::Joining) => return Next::Continue,
                        Err(NoCall::Unavailable) => {
                            set_state(sh, CallState::Unavailable);
                            self.retry.wait(UNAVAILABLE_RETRY);
                        }
                        Err(NoCall::NoDevices) => {
                            set_state(sh, CallState::NoDevices);
                            self.retry.hold();
                        }
                        Err(NoCall::PassRefused) => {
                            set_state(sh, CallState::Reconnecting);
                            self.retry.with_another_pass();
                        }
                        Err(NoCall::Failed) => {
                            set_state(sh, CallState::Reconnecting);
                            self.retry.back_off();
                        }
                    }
                    // Look again: the seat or the controls may have changed meanwhile.
                    continue;
                }
                (None, None) => {
                    self.retry.reset();
                    set_state(sh, CallState::Idle);
                }
                // A retry is due later; or a call without a seat, hung up above.
                (None, Some(_)) | (Some(_), None) => {}
            }
            return Next::Continue;
        }
    }

    /// Wait until voice state changes, the call reports something, or a retry is due.
    async fn wait(&mut self) -> Next {
        loop {
            let [first, second] = &self.telling_shares;
            let tell_again = [
                first.announcer.wake_at(),
                second.announcer.wake_at(),
                self.telling.wake_at(),
                self.telling_listening.wake_at(),
                self.only_sound.wake_at(),
            ];
            let tell_again = tell_again.into_iter().flatten().min();
            tokio::select! {
                _ = self.sh.calls_end.cancelled() => return Next::Stop,
                command = self.commands.recv() => {
                    // The sender lives as long as the client; `None` can't come while
                    // it runs.
                    if let Some(command) = command {
                        self.on_command(command);
                    }
                    return Next::Continue;
                },
                (slot, answer) = TellingShare::answered(&mut self.telling_shares) => {
                    let telling = &mut self.telling_shares[slot.index()];
                    telling.announcing = None;
                    let outcome = telling.announcer.answered(answer, Instant::now());
                    telling.note_shown();
                    if let Outcome::Stop(_) = outcome {
                        self.stop_share(slot, ShareStop::NotAllowed);
                    }
                    return Next::Continue;
                },
                answer = answered(&mut self.camera_announcing) => {
                    self.camera_announcing = None;
                    let outcome = self.camera_announcer.answered(answer, Instant::now());
                    if let Outcome::Stop(why) = outcome {
                        self.stop_camera(camera::stop_of(why));
                    }
                    return Next::Continue;
                },
                () = sleep_until(self.camera_announcer.wake_at()) => return Next::Continue,
                refused = self.telling.answered() => {
                    if let Some(of) = refused {
                        let stay = self.telling.stay();
                        self.sh.calls.update_watching(stay, |watching| watching.remove(&of));
                    }
                    return Next::Continue;
                },
                refused = self.telling_listening.answered() => {
                    if let Some(to) = refused {
                        super::listening::over(&self.sh, to);
                    }
                    return Next::Continue;
                },
                turn = self.only_sound.next() => {
                    self.only_sound_turn(turn);
                    return Next::Continue;
                },
                () = sleep_until(tell_again) => return Next::Continue,
                woke = self.wake.recv() => match woke {
                    Ok(ClientEvent::VoiceChanged | ClientEvent::Connection(_))
                    | Err(broadcast::error::RecvError::Lagged(_)) => {
                        // Someone may have joined or left the call.
                        delay::refresh(&self.sh);
                        return Next::Continue;
                    }
                    Ok(
                        ClientEvent::AudioDevicesChanged
                        | ClientEvent::NoiseSuppressionChanged
                        | ClientEvent::CameraEffectChanged
                        | ClientEvent::CameraSettingsChanged
                        | ClientEvent::BlocksChanged
                        | ClientEvent::EvenVoicesChanged
                        | ClientEvent::QuieterSharesChanged
                        | ClientEvent::VoicePlacesChanged
                        | ClientEvent::SoundboardPrefsChanged
                        | ClientEvent::RoomBellsChanged
                        // Sounds may have been turned on or off in the call's workspace.
                        | ClientEvent::ChannelsChanged
                        | ClientEvent::PersonVolumesChanged,
                    ) => {
                        return Next::Continue;
                    }
                    // Messages and the like: nothing for the call.
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Closed) => return Next::Stop,
                },
                answer = self.aside.next() => {
                    self.aside_answered(answer);
                    return Next::Continue;
                },
                turn = self.direct.next() => {
                    self.direct_turn(turn);
                    return Next::Continue;
                },
                from_call = from_call(self.live.as_mut()) => {
                    let event = match from_call {
                        FromCall::Event(event) => event,
                        FromCall::Sample(stats::Sampling::Due) => {
                            if let Some(live) = self.live.as_mut() {
                                live.sampler.start(live.call.as_ref());
                            }
                            continue;
                        }
                        FromCall::Sample(stats::Sampling::Done(sample)) => {
                            if let Some(live) = self.live.as_mut() {
                                stats::sampled(&self.sh, &mut live.sampler, *sample);
                                show_line(&self.sh, live);
                                delay::sampled(&self.sh, &mut live.reporter);
                            }
                            continue;
                        }
                        FromCall::Reported(answer) => {
                            if let Some(live) = self.live.as_mut() {
                                live.reporter.answered(answer, Instant::now());
                            }
                            continue;
                        }
                        FromCall::HoldOver => {
                            if let Some(live) = self.live.as_mut() {
                                live.speaking.expire(Instant::now());
                                set_speakers(&self.sh, live.speaking.shown());
                            }
                            continue;
                        }
                        FromCall::ShareStarted(slot, result) => {
                            self.share_started(slot, result);
                            return Next::Continue;
                        }
                        FromCall::ShareSwitched(slot, result) => {
                            self.share_switch_ended(slot, result);
                            return Next::Continue;
                        }
                        FromCall::CameraAllowed(result) => {
                            self.camera_allowed(result);
                            return Next::Continue;
                        }
                        FromCall::CameraAnnounced(result) => {
                            self.camera_announced(result);
                            return Next::Continue;
                        }
                        FromCall::CameraStarted(result) => {
                            self.camera_started(result);
                            return Next::Continue;
                        }
                        FromCall::Switched(kind, result) => {
                            if let Some(live) = self.live.as_mut() {
                                live.switching = None;
                            }
                            switch_failed(&self.sh, kind, result.err());
                            // Maybe the other kind of device is next.
                            return Next::Continue;
                        }
                    };
                    match event {
                        Some(CallEvent::Speakers(heard)) => {
                            if let Some(live) = self.live.as_mut() {
                                live.heard = heard;
                                let others = show_others(&self.sh, live);
                                self.recent.heard(others);
                            }
                        }
                        Some(CallEvent::Connections(theirs)) => {
                            delay::connections(&self.sh, theirs);
                            // Nothing in the call changed.
                            continue;
                        }
                        Some(CallEvent::YouSpeaking(level)) => {
                            if let Some(live) = self.live.as_mut() {
                                // Unheard, you never show, whatever the engine says.
                                let heard = heard(&self.sh, live);
                                let you = level.filter(|_| heard).map(|level| {
                                    Speaker {
                                        user: self.sh.user.id,
                                        level,
                                    }
                                });
                                live.speaking.you(you, Instant::now());
                                set_speakers(&self.sh, live.speaking.shown());
                            }
                        }
                        // Followed once this returns: you go dark ([`hush`]).
                        Some(CallEvent::Microphone(state)) => {
                            microphone::set(&self.sh, state);
                        }
                        Some(CallEvent::DevicesChanged(lists)) => devices::listed(&self.sh, lists),
                        Some(CallEvent::DeviceRestarted(kind, restarted)) => {
                            restart_failed(&self.sh, kind, restarted.err());
                        }
                        Some(CallEvent::NoiseSuppression { running, fallback }) => {
                            // Only while the call is up: hanging up says nothing runs.
                            if self.live.is_some() {
                                let state = NoiseSuppressionState { running, fallback };
                                noise::set_active(&self.sh, Some(state));
                            }
                        }
                        Some(CallEvent::Reconnecting) => {
                            terminals::line_is(&self.sh, None);
                            if let Some(live) = self.live.as_mut() {
                                live.reconnecting = true;
                                show_line(&self.sh, live);
                            }
                        }
                        Some(CallEvent::Reconnected) => {
                            if let Some(live) = self.live.as_mut() {
                                terminals::line_is(&self.sh, live.call.packets());
                                live.reconnecting = false;
                                live.sampler.connected_anew();
                                show_line(&self.sh, live);
                            }
                        }
                        Some(CallEvent::Packet { from, packet }) => {
                            terminals::received(&self.sh, &from, &packet);
                            // Nothing in the call changed.
                            continue;
                        }
                        Some(CallEvent::ShareEnded(slot, end)) => {
                            tracing::info!(?slot, ?end, "the share ended by itself");
                            self.stop_share(slot, end.into());
                        }
                        Some(CallEvent::ShareSound(state)) => set_share_sound(&self.sh, state),
                        Some(CallEvent::OnlySound(news)) => self.only_sound_news(news),
                        Some(CallEvent::ShareShowsThisApp(slot, shows)) => {
                            self.share_shows_us(slot, shows);
                        }
                        Some(CallEvent::ShareSwitched(slot, target, started)) => {
                            self.share_switched(slot, target, started);
                        }
                        Some(CallEvent::CameraFinding(finding)) => {
                            self.sh.calls.lock().camera_finding = Some(finding);
                        }
                        Some(CallEvent::CameraEffect(fallback)) => {
                            // From the camera up or coming up; a late word from one
                            // turned off is no news.
                            let camera_up = self.live.as_ref().is_some_and(|l| {
                                matches!(
                                    l.camera,
                                    camera::LiveCamera::On | camera::LiveCamera::Starting { .. }
                                )
                            });
                            if camera_up {
                                effects::set_fallback(&self.sh, fallback);
                            }
                        }
                        Some(CallEvent::CameraEnded(end)) => {
                            tracing::info!(?end, "the camera ended by itself");
                            self.stop_camera(end.into());
                        }
                        Some(CallEvent::Aside(way)) => self.aside_way(way),
                        Some(CallEvent::Unheard(who)) => {
                            aside::unheard(&self.sh, &who);
                            // Nothing in the call changed.
                            continue;
                        }
                        Some(CallEvent::Direct(of, news)) => self.direct_news(of, news),
                        Some(CallEvent::Ended(why)) => {
                            tracing::info!(?why, "the call ended; connecting again if still seated");
                            self.call_ended().await;
                        }
                        // The engine dropped its sender without saying why: the same.
                        None => self.call_ended().await,
                    }
                    return Next::Continue;
                }
                _ = self.retry.sleep() => return Next::Continue,
                () = self.sh.calls.retry_wanted() => {
                    self.retry.reset();
                    return Next::Continue;
                }
            }
        }
    }

    /// The engine ended the call: forget it, and come back soon if still seated here (not
    /// if the restarted server hasn't given the seat back yet: that call is over). A share
    /// in it is over: it isn't started again by itself.
    async fn call_ended(&mut self) {
        // First, so that it isn't taken for a call that goes on.
        self.sh.calls.set_up_in(None);
        voice::call_stopped(&self.sh);
        camera::end(&self.sh, self.live.as_mut(), CameraStop::CallLost);
        self.direct.call_over();
        self.only_sound.call_over(&self.sh, ShareStop::CallLost);
        hang_up(&self.sh, self.live.take(), ShareStop::CallLost).await;
        self.aside.call_over(&self.sh);
        set_state(&self.sh, CallState::Reconnecting);
        self.retry.back_off();
    }

    fn on_command(&mut self, command: CallCommand) {
        match command {
            CallCommand::Start(ask, reply) => self.start_share(ask, reply),
            CallCommand::Stop(slot, reply) => {
                self.stop_share(slot, ShareStop::You);
                let _ = reply.send(());
            }
            CallCommand::ShareSound(on, switches) => {
                if on && switches != self.sh.calls.lock().yours(ShareSlot::First).switches {
                    // Meant for the sound of what was shared before.
                    return;
                }
                if on {
                    // One person has one sound.
                    self.stop_only_sound(ShareStop::You, ShareError::Stopped);
                }
                self.send_share_sound(on);
            }
            CallCommand::OnlySoundOn(ask) => self.start_only_sound(ask),
            CallCommand::OnlySoundOff => self.stop_only_sound(ShareStop::You, ShareError::Stopped),
            // Followed once this returns.
            CallCommand::Follow => {}
            CallCommand::BringMicrophoneBack => {
                if let Some(live) = &self.live {
                    live.call.bring_microphone_back();
                }
            }
            CallCommand::Direct(word) => self.direct_word(word),
            CallCommand::Aside(word) => self.aside_word(word),
            CallCommand::PlaySound(sound, latest) => self.play_sound(sound, latest),
            CallCommand::CameraOn(ask, reply) => self.start_camera(ask, reply),
            CallCommand::CameraOff(reply) => {
                self.stop_camera(CameraStop::You);
                let _ = reply.send(());
            }
        }
    }

    /// Whether it's still wanted is looked at right after ([`crate::soundboard::follow`]).
    fn play_sound(&self, sound: SoundToPlay, latest: Instant) {
        let Some(live) = &self.live else {
            return;
        };
        // It waited here while the call connected, or was for the room before.
        if sound.stop.is_stopped() || Instant::now() > latest {
            return;
        }
        let playing = live.call.play_sound(sound.clone());
        let events = self.sh.events.clone();
        crate::spawning::spawn(async move {
            match playing.await {
                Ok(SoundRoute::Call) => {}
                Ok(SoundRoute::Speakers) if sound.stop.is_stopped() => {}
                Ok(SoundRoute::Speakers) => {
                    let _ = events.send(ClientEvent::PlaySound(sound));
                }
                Err(e) => tracing::warn!(error = %e, "couldn't play a sound in the call"),
            }
        });
    }

    /// Start capturing what `ask` is for into the call; [`Self::share_started`] finishes it.
    fn start_share(&mut self, ask: ShareAsk, reply: oneshot::Sender<Result<(), ShareError>>) {
        if !self.sh.calls.wants_share(&ask) {
            let _ = reply.send(Err(ShareError::Stopped));
            return;
        }
        let connected = self.sh.calls.lock().state == CallState::Connected;
        let Some(live) = self.live.as_mut().filter(|_| connected) else {
            let _ = reply.send(Err(ShareError::NotInCall));
            return;
        };
        let ShareAsk {
            slot, target, asks, ..
        } = ask;
        let stopping = self.sh.calls.share(slot) == ScreenShare::Stopping;
        // Also while the other one starts: that may have the system's picker open.
        let mut both = live.shares.iter();
        if stopping || both.any(LiveShare::is_on_its_way) {
            let _ = reply.send(Err(ShareError::Busy));
            return;
        }
        // The system's picker doesn't say what was picked, so that can't be told.
        let others = (ShareSlot::BOTH.into_iter()).filter(|other| *other != slot);
        let mut shown = others.filter_map(|other| live.shares[other.index()].shows());
        if target != ShareTarget::SystemPicker && shown.any(|other| other == target) {
            let _ = reply.send(Err(ShareError::AlreadyShared));
            return;
        }
        if asks == Asks::Switch {
            return self.switch_share(slot, target, reply);
        }
        let starting = live
            .call
            .share(slot, target, app_in_shares::chosen(&self.sh));
        let done = async move {
            tokio::time::timeout(start_timeout(target), starting)
                .await
                .unwrap_or_else(|_| {
                    Err(CallError::Share("starting the share took too long".into()))
                })
        };
        live.shares[slot.index()] = LiveShare::Starting {
            target,
            done: Box::pin(done),
            reply,
            shows_this_app: None,
        };
        set_share(&self.sh, slot, ScreenShare::Starting(target));
    }

    /// Show `target` in the share in `slot`, which goes on until then. Never starts one:
    /// it may have ended by itself while you picked.
    fn switch_share(
        &mut self,
        slot: ShareSlot,
        target: ShareTarget,
        reply: oneshot::Sender<Result<(), ShareError>>,
    ) {
        let live = self.live.as_mut();
        let on = live.and_then(|live| {
            let from = live.shares[slot.index()].shows()?;
            Some((live, from))
        });
        let Some((live, from)) = on else {
            let _ = reply.send(Err(ShareError::Stopped));
            return;
        };
        let hide_app = app_in_shares::chosen(&self.sh);
        let switching = live.call.switch_share(slot, target, hide_app);
        let done = async move {
            tokio::time::timeout(start_timeout(target), switching)
                .await
                .unwrap_or_else(|_| Err(CallError::Share("it took too long".into())))
        };
        live.shares[slot.index()] = LiveShare::Switching {
            from,
            done: Some(Box::pin(done)),
            reply,
        };
        self.sh.calls.set_switching(slot, Some(target));
        let _ = self.sh.events.send(ClientEvent::ShareChanged);
    }

    /// The share in `slot` shows `target` now, also if that was given up a moment ago.
    fn share_switched(&mut self, slot: ShareSlot, target: ShareTarget, started: ShareStarted) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let share = &mut live.shares[slot.index()];
        if share.shows().is_none() {
            return;
        }
        let before = std::mem::replace(share, LiveShare::On(target));
        if slot == ShareSlot::First {
            live.switched += 1;
        }
        (self.sh.calls).set_share(slot, ScreenShare::On(target), started);
        let _ = self.sh.events.send(ClientEvent::ShareChanged);
        if let LiveShare::Switching { reply, .. } = before {
            let _ = reply.send(Ok(()));
        }
    }

    fn share_switch_ended(&mut self, slot: ShareSlot, result: Result<(), CallError>) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let share = &mut live.shares[slot.index()];
        let LiveShare::Switching { from, done, .. } = share else {
            return;
        };
        let why = match result {
            Ok(()) => {
                *done = None;
                return;
            }
            Err(CallError::ShareCancelled) => ShareError::Cancelled,
            Err(e) => {
                tracing::warn!(error = %e, "couldn't share something else");
                ShareError::Failed(e.to_string())
            }
        };
        // What was shared goes on.
        let on = LiveShare::On(*from);
        let LiveShare::Switching { reply, .. } = std::mem::replace(share, on) else {
            return;
        };
        self.sh.calls.set_switching(slot, None);
        let _ = self.sh.events.send(ClientEvent::ShareChanged);
        let _ = reply.send(Err(why));
    }

    /// What your share in `slot` captures includes this app's windows now, or no longer does.
    fn share_shows_us(&mut self, slot: ShareSlot, shows: bool) {
        let live = self.live.as_mut();
        match live.map(|live| &mut live.shares[slot.index()]) {
            Some(LiveShare::Starting { shows_this_app, .. }) => *shows_this_app = Some(shows),
            Some(LiveShare::On(_) | LiveShare::Switching { .. }) => {
                if self.sh.calls.set_share_shows_us(slot, shows) {
                    let _ = self.sh.events.send(ClientEvent::ShareChanged);
                }
            }
            Some(LiveShare::Off) | None => {}
        }
    }

    fn share_started(&mut self, slot: ShareSlot, result: Result<ShareStarted, CallError>) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let LiveShare::Starting {
            target,
            reply,
            shows_this_app,
            ..
        } = std::mem::replace(&mut live.shares[slot.index()], LiveShare::Off)
        else {
            return;
        };
        match result {
            Ok(mut started) => {
                started.shows_this_app = shows_this_app.unwrap_or(started.shows_this_app);
                live.shares[slot.index()] = LiveShare::On(target);
                if slot == ShareSlot::First {
                    live.switched = 0;
                }
                if (self.sh.calls).set_share(slot, ScreenShare::On(target), started) {
                    let _ = self.sh.events.send(ClientEvent::ShareChanged);
                }
                let _ = reply.send(Ok(()));
            }
            // Nothing was picked: you called it off, which isn't a failure.
            Err(CallError::ShareCancelled) => {
                set_share(&self.sh, slot, ScreenShare::Stopped(ShareStop::You));
                let _ = reply.send(Err(ShareError::Cancelled));
            }
            Err(e) => {
                tracing::warn!(error = %e, "couldn't start sharing");
                let why = e.to_string();
                // Whatever it got as far as goes.
                let stopping = live.call.stop_sharing(slot);
                let failed = ShareStop::Failed(why.clone());
                close_share(&self.sh, slot, stopping, async {}, failed, || {
                    let _ = reply.send(Err(ShareError::Failed(why)));
                });
            }
        }
    }

    /// Stop your share in `slot`, if there is one, for `why`. Doesn't wait for it
    /// ([`close_share`] follows that): mute, your camera and the rest go on meanwhile.
    ///
    /// It's over once the server took it back too: until then whoever watches it would see
    /// and hear the next one as this one, without having opened it. That isn't waited for
    /// longer than [`TAKE_BACK_TIMEOUT`], nor at all while the server is out of reach, which
    /// may last as long as the call; it then hears of the stop before the next one.
    fn stop_share(&mut self, slot: ShareSlot, why: ShareStop) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        match std::mem::replace(&mut live.shares[slot.index()], LiveShare::Off) {
            LiveShare::Off => return,
            LiveShare::Starting { reply, .. } | LiveShare::Switching { reply, .. } => {
                let _ = reply.send(Err(ShareError::Stopped));
            }
            LiveShare::On(_) => {}
        }
        let taken_back =
            (self.sh.voice.seats_known()).then(|| self.telling_shares[slot.index()].taken_back());
        let taken_back = async move {
            if let Some(taken_back) = taken_back {
                taken_back.await;
            }
        };
        let stopping = live.call.stop_sharing(slot);
        close_share(&self.sh, slot, stopping, taken_back, why, || {});
    }

    /// Send the sound of your first share too, or stop that, if there is one with a sound.
    fn send_share_sound(&mut self, on: bool) {
        let Some(live) = &self.live else {
            return;
        };
        if self.sh.calls.own_share_sound().is_none() {
            return;
        }
        set_share_sound(
            &self.sh,
            match on {
                true => ShareSoundState::Starting,
                false => ShareSoundState::Off,
            },
        );
        live.call.share_sound(on, live.switched);
    }

    /// Receive the shares you watch, and no others: forget those no longer there to
    /// watch, and bring the call in line.
    ///
    /// Offline, who shares is unknown and no share is on screen, though the call may go on:
    /// the ones you had open stay received but silent, until it's known whether each is
    /// still the same share. After a restart that's once its sharer is back.
    ///
    /// Where the server can say who watches, it hears that you do before a picture is
    /// received ([`watching`]).
    fn follow_watching(&mut self) {
        let sh = &self.sh;
        company::forget_the_past(sh);
        let known = sh.voice.seats_known();
        let (here, stay) = sh.voice.here_now();
        let room = here.map(|room| sh.voice.in_channel(room));
        let room = room.as_deref().unwrap_or(&[]);
        let coming_back = sh.voice.others_coming_back(std::time::Instant::now());
        let watchable = sh.calls.update_watching(stay, |watching| {
            if known {
                let blocked = |user| sh.blocks.contains(user);
                *watching =
                    share::still_watchable(watching, room, sh.user.id, blocked, coming_back);
            }
            watching.clone()
        });
        if known || here.is_none() {
            self.telling.follow(sh, (here, stay), room, &watchable);
        }
        // One of an earlier stay is hung up next.
        let Some(live) = self.live.as_mut().filter(|live| live.stay == stay) else {
            return;
        };
        for of in no_longer_watched(&live.watching, &watchable) {
            live.watching.remove(&of);
            live.call.unwatch(&of.user.to_string(), of.slot);
            sh.calls.frames.close(of);
            sh.calls.narrow.forget(of);
        }
        let up_to = company::your_share_up_to(sh);
        if known && std::mem::replace(&mut live.share_up_to, up_to) != up_to {
            live.call.share_up_to(up_to);
        }
        if !known {
            for (of, Received { volume, .. }) in &mut live.watching {
                if std::mem::replace(volume, ShareVolume::SILENT) != ShareVolume::SILENT {
                    let silent = ShareVolume::SILENT;
                    live.call.set_share_volume(&of.user.to_string(), silent);
                }
            }
            return;
        }
        for (of, since) in watchable {
            if !live.watching.contains_key(&of) && !self.telling.may_receive(sh, of, since) {
                continue;
            }
            let back = room.iter().any(|seat| seat.user_id == of.user);
            let volume = match back && of.slot == ShareSlot::First {
                true => share_volume::chosen(sh, of.user),
                false => ShareVolume::SILENT,
            };
            let before = live.watching.insert(of, Received { since, volume });
            // The sound is the first's: opening the second leaves it as it is.
            if before.map(|b| b.volume) != Some(volume) && of.slot == ShareSlot::First {
                live.call.set_share_volume(&of.user.to_string(), volume);
            }
            if before.is_some() {
                continue;
            }
            let frames = frames_of(sh, of);
            live.call.watch(&of.user.to_string(), of.slot, frames);
        }
    }

    /// Receive the sound you listen to, and no other: as with the shares you watch
    /// ([`Self::follow_watching`]), it's silent while nobody can say whether it's still the
    /// same one, and the server hears first that you do ([`listening`]).
    fn follow_listening(&mut self) {
        let sh = &self.sh;
        let (here, stay) = sh.voice.here_now();
        let sounds = company::sounds(sh);
        if let Some(to) = sh.calls.listening() {
            let there = (sounds.as_ref()).map(|all| all.iter().any(|sound| to.is(sound)));
            let coming_back = sh.voice.others_coming_back(std::time::Instant::now());
            let ended = there == Some(false) && !coming_back;
            if to.stay != stay || ended || sh.blocks.contains(to.user) {
                super::listening::over(sh, to);
            }
        }
        let want = sh.calls.listening();
        if sh.voice.seats_known() || here.is_none() {
            self.telling_listening.follow(sh, (here, stay), want);
        }
        let Some(live) = self.live.as_mut().filter(|live| live.stay == stay) else {
            return;
        };
        let before = live.listening;
        let received = |to| before.is_some_and(|(now, _)| now == to);
        let may = |to: &Listening| received(*to) || self.telling_listening.may_receive(*to);
        let now = want.filter(may).map(|to| {
            let there = (sounds.iter().flatten()).any(|sound| to.is(sound));
            let volume = match there {
                true => share_volume::chosen(sh, to.user),
                false => ShareVolume::SILENT,
            };
            (to, volume)
        });
        if now != before {
            live.listening = now;
            let named = now.map(|(to, volume)| (to.user.to_string(), volume));
            live.call
                .listen(named.as_ref().map(|(who, volume)| (who.as_str(), *volume)));
        }
    }

    /// Draw your own shares as the app shows them now: their frames, as captured, go to the
    /// app under your own id.
    fn follow_preview(&mut self) {
        let sh = &self.sh;
        let Some(live) = self.live.as_mut() else {
            return;
        };
        for slot in ShareSlot::BOTH {
            let want = sh.calls.preview(slot);
            if std::mem::replace(&mut live.previewing[slot.index()], want) == want {
                continue;
            }
            let yours = ShareId::new(sh.user.id, slot);
            if want.is_none() {
                sh.calls.frames.close(yours);
            }
            let preview = want.map(|size| (size, frames_of(sh, yours)));
            live.call.preview(slot, preview);
        }
    }

    /// Tell the server about your shares where what it shows differs.
    fn announce(&mut self) {
        // A server that came back older knows of no second share, and can tell nobody of one.
        if !self.sh.calls.company.server_has_second_share() {
            self.stop_share(ShareSlot::Second, ShareStop::NotAllowed);
        } else {
            self.announce_share(ShareSlot::Second);
        }
        self.announce_share(ShareSlot::First);
    }

    fn announce_share(&mut self, slot: ShareSlot) {
        let sh = &self.sh;
        let live = self.live.as_ref();
        let want = match live.and_then(|live| live.shares[slot.index()].shows()) {
            Some(target) => Claim::Sharing {
                kind: target.kind(),
                sound: sh.calls.share_has_sound(slot),
            },
            None => Claim::NotSharing,
        };
        // Only the device holding the seat knows what the server shows of its share.
        let shown = (sh.voice.here().is_some() && sh.voice.seats_known())
            .then(|| sh.voice.of(sh.user.id).and_then(|seat| seat.share(slot)));
        let server = shown.map(|share| match share {
            Some(share) => Claim::Sharing {
                kind: share.kind,
                sound: share.sound,
            },
            None => Claim::NotSharing,
        });
        let telling = &mut self.telling_shares[slot.index()];
        let claim = telling.announcer.next(want, server, Instant::now());
        telling.note_shown();
        if let Some(share) = shown.flatten()
            && telling.announcer.shows_the_last()
        {
            sh.calls.share_is_over(slot, share.since);
        }
        let Some(claim) = claim else {
            return;
        };
        let sh = self.sh.clone();
        telling.announcing = Some(Box::pin(async move {
            let said = match claim {
                Claim::Sharing { kind, sound } => {
                    let req = StartShareRequest { kind, sound };
                    sh.api.share_is_on(slot, &req).await
                }
                Claim::NotSharing => sh.api.stop_share(slot).await,
            };
            answer_of(said)
        }));
    }
}

/// Of the shares the call receives, those that aren't among the `watchable` any more. Also one
/// whose next was opened before the call was told that it's over: it lets go of that first.
fn no_longer_watched(
    received: &HashMap<ShareId, Received>,
    watchable: &share::Watching,
) -> Vec<ShareId> {
    let goes_on = |of: &ShareId, known: &Received| {
        let now = watchable.get(of);
        now.is_some_and(|since| share::same(known.since, *since))
    };
    let all = received.iter();
    let over = all.filter(|(of, known)| !goes_on(of, known));
    over.map(|(of, _)| *of).collect()
}

/// How the server's answer to telling it about a share reads.
fn answer_of(said: Result<(), ApiError>) -> Answer {
    use yapp_protocol::http::ErrorCode;
    match said {
        Ok(()) => Answer::Done,
        Err(ApiError::Status {
            code: ErrorCode::Forbidden,
            ..
        }) => Answer::Refused(Refusal::NotAllowed),
        Err(ApiError::Status {
            code: ErrorCode::CamerasFull,
            ..
        }) => Answer::Refused(Refusal::Full),
        Err(e) => {
            tracing::warn!(error = %e, "couldn't tell the server about the share or camera");
            let retry_after = match e {
                ApiError::Status { retry_after_s, .. } => retry_after_s.map(Duration::from_secs),
                ApiError::Transport(_) | ApiError::TryingOut => None,
            };
            Answer::Failed { retry_after }
        }
    }
}

async fn answered(announcing: &mut Option<BoxFuture<'static, Answer>>) -> Answer {
    match announcing {
        Some(answer) => answer.await,
        None => std::future::pending().await,
    }
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Where the engine hands the frames of the share `of`, from now on: the app is told of them.
fn frames_of(sh: &Arc<Shared>, of: ShareId) -> ShareFrames {
    let watch = sh.calls.frames.open(of);
    let (slots, events) = (sh.calls.frames.clone(), sh.events.clone());
    let narrow = sh.calls.narrow.clone();
    let frames = ShareFrames::new(move |frame| {
        if narrow.came(of, &frame) {
            let _ = events.send(ClientEvent::ShareMadeSmaller { share: of });
        }
        if slots.put(of, watch, frame) {
            let _ = events.send(ClientEvent::ShareFrame { share: of });
        }
    });
    // The call holds on to this, and must not to the client.
    let sh = Arc::downgrade(sh);
    frames.heard_stopping(move || {
        let Some(sh) = sh.upgrade() else { return };
        let asked = sh.calls.shown_up_to(of).is_some();
        if (sh.calls.narrow).stopped(of, asked, std::time::Instant::now()) {
            tracing::info!("a large shared screen kept stopping: asking for a smaller one");
            sh.calls.command(CallCommand::Follow);
        }
    })
}

/// Your share in `slot` is `share`, which isn't on.
fn set_share(sh: &Shared, slot: ShareSlot, share: ScreenShare) {
    if sh.calls.set_share(slot, share, ShareStarted::default()) {
        let _ = sh.events.send(ClientEvent::ShareChanged);
    }
}

/// The sound of your share is `state`, if you have a share with one.
fn set_share_sound(sh: &Shared, state: ShareSoundState) {
    if sh.calls.set_own_share_sound(state) {
        let _ = sh.events.send(ClientEvent::ShareChanged);
    }
}

/// Your share in `slot` is stopping until `stopping` is done, then stopped for `why`, which is when
/// `then` is called. Followed apart from the call, which goes on meanwhile. No other
/// starts there before ([`Driver::start_share`]).
fn close_share(
    sh: &Arc<Shared>,
    slot: ShareSlot,
    stopping: BoxFuture<'static, ()>,
    taken_back: impl Future<Output = ()> + Send + 'static,
    why: ShareStop,
    then: impl FnOnce() + Send + 'static,
) {
    set_share(sh, slot, ScreenShare::Stopping);
    let sh = sh.clone();
    // Detached: it ends with the share.
    drop(crate::spawning::spawn(async move {
        let stopping = tokio::time::timeout(SHARE_STOP_TIMEOUT, stopping);
        let (stopped, ()) = tokio::join!(stopping, taken_back);
        if stopped.is_err() {
            tracing::warn!("stopping the share took too long");
        }
        set_share(&sh, slot, ScreenShare::Stopped(why));
        then();
    }));
}

/// Fetch a pass for `room` and connect with it, the microphone `shut` until it's up or as
/// you chose.
async fn connect(
    sh: &Shared,
    engine: &dyn CallEngine,
    (room, stay): (ChannelId, u64),
    shut: bool,
) -> Result<Live, NoCall> {
    if sh.voice.joining() == Some(room) {
        return Err(NoCall::Joining);
    }
    // You're in a call of another server's, or its client is about to hear that you left.
    let Some(line) = sh.calls.one_call().line(sh).await else {
        return Err(NoCall::Moved);
    };
    let started = Instant::now();
    // Known before anyone is heard: someone you've blocked is muted from the start.
    let (pass, ()) = tokio::join!(voice::media_grant(sh), blocks_read(sh));
    let pass = match pass {
        Ok(Some(pass)) => pass,
        // No seat here any more (the frame saying so is on its way), or no media service.
        Ok(None) if sh.voice.here() != Some(room) => return Err(NoCall::Moved),
        Ok(None) => return Err(NoCall::Unavailable),
        Err(e) => {
            tracing::warn!(error = %e, "couldn't get a pass into the voice room");
            return Err(NoCall::Failed);
        }
    };
    if pass.room != room.to_string() {
        return Err(NoCall::Moved);
    }
    if pass.engine != engine.kind() {
        tracing::warn!(engine = ?pass.engine, "the server's media service isn't one this app speaks");
        return Err(NoCall::Unavailable);
    }
    let admitted = started.elapsed();
    // A fresh list, so that a pick unplugged since isn't asked for.
    devices::refresh(sh, engine).await;
    let listed = started.elapsed();
    let devices = devices::selection(sh);
    let (mut controls, volumes) = (controls(sh), person_volume::all(sh));
    controls.send &= !shut;
    let (events, receiver) = CallEvents::channel();
    let pass = MediaPass {
        url: pass.url,
        token: pass.token,
        microphone: pass.sources.contains(&MediaSource::Microphone),
        share_max_kbps: pass.share_max_kbps,
    };
    let connecting = engine.connect(pass, controls, volumes.clone(), devices.clone(), events);
    match tokio::time::timeout(CONNECT_TIMEOUT, connecting).await {
        Ok(Ok(super::Connected {
            call,
            input,
            output,
        })) => {
            // Where a join's time went on this device; the engine logs its own part.
            tracing::info!(
                pass_ms = admitted.as_millis(),
                list_ms = (listed - admitted).as_millis(),
                engine_ms = (started.elapsed() - listed).as_millis(),
                "in the call"
            );
            switch_failed(sh, DeviceKind::Input, input.err().map(|e| e.to_string()));
            switch_failed(sh, DeviceKind::Output, output.err().map(|e| e.to_string()));
            Ok(Live {
                room,
                share_up_to: super::share::USUAL_LINES,
                stay,
                call,
                events: receiver,
                controls,
                held_back: false,
                volumes,
                asked: devices,
                switching: None,
                sampler: stats::Sampler::new(),
                reconnecting: false,
                reporter: delay::Reporter::new(),
                heard: Vec::new(),
                speaking: Speaking::default(),
                shares: [LiveShare::Off, LiveShare::Off],
                switched: 0,
                watching: HashMap::new(),
                listening: None,
                previewing: [None; 2],
                camera: camera::LiveCamera::Off,
                cameras: HashMap::new(),
                camera_previewing: None,
                look_rev: None,
                _line: line,
            })
        }
        Ok(Err(e @ CallError::Devices(_))) => {
            tracing::warn!(error = %e, "couldn't open the microphone or speakers");
            Err(NoCall::NoDevices)
        }
        Ok(Err(e @ CallError::PassRefused(_))) => {
            tracing::warn!(error = %e, "couldn't connect the call");
            Err(NoCall::PassRefused)
        }
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "couldn't connect the call");
            Err(NoCall::Failed)
        }
        Err(_) => {
            tracing::warn!("connecting the call timed out");
            Err(NoCall::Failed)
        }
    }
}

/// Start moving `live` to `wanted`, one kind of device at a time.
fn start_switch(live: &mut Live, wanted: DeviceSelection) {
    for kind in [DeviceKind::Input, DeviceKind::Output] {
        let device = wanted.of(kind);
        if device == live.asked.of(kind) {
            continue;
        }
        let switching = live.call.use_device(kind, device.cloned());
        live.asked.set(kind, device.cloned());
        let done = async move {
            match tokio::time::timeout(SWITCH_TIMEOUT, switching).await {
                Ok(result) => result.map_err(|e| e.to_string()),
                Err(_) => Err("switching took too long; the device may still change".into()),
            }
        };
        live.switching = Some(Switching {
            kind,
            done: Box::pin(done),
        });
        return;
    }
}

/// Note why a switch of `kind` didn't work (`None`: it did), and say so if that's news.
fn switch_failed(sh: &Shared, kind: DeviceKind, why: Option<String>) {
    if let Some(why) = &why {
        tracing::warn!(?kind, why, "couldn't switch the call's device");
    }
    if sh.calls.set_switch_failed(kind, why) {
        let _ = sh.events.send(ClientEvent::AudioDevicesChanged);
    }
}

/// Note why the engine's own restart of `kind` didn't work (`None`: it did), and say so
/// if that's news. Apart from a switch's failure: neither says anything about the other.
fn restart_failed(sh: &Shared, kind: DeviceKind, why: Option<String>) {
    if let Some(why) = &why {
        tracing::warn!(?kind, why, "the engine couldn't restart the call's device");
    }
    if sh.calls.set_restart_failed(kind, why) {
        let _ = sh.events.send(ClientEvent::AudioDevicesChanged);
    }
}

/// Hang `live` up; the shares in it stop for `why`.
async fn hang_up(sh: &Arc<Shared>, live: Option<Live>, why: ShareStop) {
    sh.calls.set_up_in(None);
    sh.calls.asks.voice_is(None);
    // First: one on the speakers isn't the call's to end, and one still being read would
    // be sent there once the call is over.
    crate::soundboard::stop(sh);
    terminals::line_is(sh, None);
    if let Some(mut live) = live {
        camera::leave(sh, &mut live, &why);
        let shared = live.shares.map(|share| match share {
            LiveShare::Off => false,
            LiveShare::Starting { reply, .. } | LiveShare::Switching { reply, .. } => {
                let _ = reply.send(Err(ShareError::Stopped));
                true
            }
            LiveShare::On(_) => true,
        });
        for of in live.watching.keys() {
            sh.calls.frames.close(*of);
        }
        for yours in ShareId::both(sh.user.id) {
            sh.calls.frames.close(yours);
        }
        if tokio::time::timeout(HANG_UP_TIMEOUT, live.call.hang_up())
            .await
            .is_err()
        {
            tracing::warn!("hanging up took too long; left to the media server");
        }
        for slot in ShareSlot::BOTH {
            if shared[slot.index()] {
                set_share(sh, slot, ScreenShare::Stopped(why.clone()));
            }
        }
    }
    set_speakers(sh, Vec::new());
    microphone::set(sh, MicrophoneState::InTheCall);
    noise::set_active(sh, None);
    stats::ended(sh);
    delay::ended(sh);
    for kind in [DeviceKind::Input, DeviceKind::Output] {
        switch_failed(sh, kind, None);
        restart_failed(sh, kind, None);
    }
}

/// Returns once this device's seat isn't that of `stay` any more.
async fn stay_ends(wake: &mut broadcast::Receiver<ClientEvent>, sh: &Shared, stay: u64) {
    loop {
        match wake.recv().await {
            Ok(ClientEvent::VoiceChanged | ClientEvent::Connection(_))
            | Err(broadcast::error::RecvError::Lagged(_)) => {
                if sh.voice.stay() != stay {
                    return;
                }
            }
            Ok(_) => {}
            // Shutting down: the cancel token says so.
            Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
        }
    }
}

async fn from_call(live: Option<&mut Live>) -> FromCall {
    let Some(Live {
        events,
        switching,
        sampler,
        reporter,
        speaking,
        shares,
        camera,
        ..
    }) = live
    else {
        return std::future::pending().await;
    };
    let share_started = async {
        // One at a time ([`Driver::start_share`]).
        for (slot, share) in ShareSlot::BOTH.into_iter().zip(shares) {
            match share {
                LiveShare::Starting { done, .. } => {
                    return FromCall::ShareStarted(slot, done.as_mut().await);
                }
                LiveShare::Switching {
                    done: Some(done), ..
                } => return FromCall::ShareSwitched(slot, done.as_mut().await),
                _ => {}
            }
        }
        std::future::pending().await
    };
    let switched = async {
        match switching {
            Some(switching) => {
                let result = (&mut switching.done).await;
                FromCall::Switched(switching.kind, result)
            }
            None => std::future::pending().await,
        }
    };
    let hold_over = async {
        match speaking.next_expiry() {
            Some(at) => tokio::time::sleep_until(at).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        event = events.recv() => FromCall::Event(event),
        switched = switched => switched,
        sampling = sampler.next() => FromCall::Sample(sampling),
        () = hold_over => FromCall::HoldOver,
        started = share_started => started,
        camera = camera.next() => camera,
        answer = reporter.answer() => FromCall::Reported(answer),
    }
}

/// Whether you hear nothing of the call: by choice, or while you record.
pub(crate) fn deafened(sh: &Shared) -> bool {
    sh.voice.choice().self_deaf || sh.calls.one_call().quiet().now() == Some(CallQuiet::Everything)
}

/// Done once it's known whom you've blocked: at once, but for the first call on a new
/// device. A server that doesn't say in time doesn't keep you from the call; they're
/// muted when it does, as whoever you blocked on another device meanwhile.
async fn blocks_read(sh: &Shared) {
    if sh.blocks.known() {
        return;
    }
    match tokio::time::timeout(BLOCKS_TIMEOUT, sh.refresh_blocks()).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!(error = %e, "a call starts without knowing your blocks"),
        Err(_) => tracing::warn!("a call starts without knowing your blocks: no answer yet"),
    }
}

fn controls(sh: &Shared) -> CallControls {
    CallControls {
        send: voice::mic_open_now(sh),
        deafened: deafened(sh),
        noise_suppression: noise::chosen(sh),
        even_voices: even_voices::chosen(sh),
        quieter_shares: quieter_shares::chosen(sh),
        voice_places: voice_places::used(sh),
    }
}

/// Says whether the call that's up is connected. What comes over it knows first: the engine
/// notices that nothing does after some ten seconds, and is sure that it's all back three
/// seconds after everyone is heard again. The microphone doesn't go by this.
fn show_line(sh: &Shared, live: &Live) {
    // A voice that comes straight from the other person says nothing of the way to the server.
    let direct = || {
        let path = sh.calls.stats().and_then(|stats| stats.path);
        matches!(path, Some(CallPath::Direct { .. }))
    };
    let connected = match live.sampler.contact() {
        CallContact::Alive => !(live.reconnecting && direct()),
        CallContact::Dead => false,
        CallContact::Unknown => !live.reconnecting,
    };
    let state = match connected {
        true => CallState::Connected,
        false => CallState::Reconnecting,
    };
    set_state(sh, state);
}

fn set_state(sh: &Shared, state: CallState) {
    if sh.calls.set_state(state) {
        let _ = sh.events.send(ClientEvent::CallChanged);
    }
}

/// The others in `heard`. Our rooms name people by user id; anyone else isn't someone we
/// can show. You come from [`CallEvent::YouSpeaking`] only, and someone [`quiet`] is quiet
/// whatever is heard of them (audio still on its way).
fn others(sh: &Shared, heard: &[HeardSpeaker]) -> Vec<Speaker> {
    heard
        .iter()
        .filter_map(|h| {
            let user = h.identity.parse::<UserId>().ok()?;
            (user != sh.user.id && !quiet(sh, user)).then_some(Speaker {
                user,
                level: h.level,
            })
        })
        .collect()
}

/// Shows who of the others speaks, as last heard: also who you've come to hear again. Gives
/// them back.
fn show_others(sh: &Shared, live: &mut Live) -> Vec<UserId> {
    let others = others(sh, &live.heard);
    let users = others.iter().map(|s| s.user).collect();
    live.speaking.others(others, Instant::now());
    set_speakers(sh, live.speaking.shown());
    users
}

/// Whether `user` muted themselves (deafened is muted too), as their voice state says.
fn muted(sh: &Shared, user: UserId) -> bool {
    sh.voice
        .of(user)
        .is_some_and(|state| state.self_mute || state.self_deaf)
}

/// Whether nothing of `user` is to be heard: muted by themselves, silent for you, or talking
/// aside to others. A ring says there's something to hear.
fn quiet(sh: &Shared, user: UserId) -> bool {
    let to_you = aside::to_you(sh, user);
    !to_you.unwrap_or(!muted(sh, user)) || person_volume::heard_at(sh, user).is_silent()
}

/// Tells `live` how loud you want people, where that changed.
fn follow_volumes(sh: &Shared, live: &mut Live) {
    let volumes = person_volume::all(sh);
    if volumes == live.volumes {
        return;
    }
    let people: BTreeSet<_> = live.volumes.keys().chain(volumes.keys()).collect();
    for user in people {
        let [was, now] =
            [&live.volumes, &volumes].map(|v| v.get(user).copied().unwrap_or_default());
        if was != now {
            live.call.set_person_volume(&user.to_string(), now);
        }
    }
    live.volumes = volumes;
}

/// Whether others can hear you in `live`: you're sending (not muted, nor push-to-talk let
/// go, nor asking a bot aloud), and your microphone is in the call.
fn heard(sh: &Shared, live: &Live) -> bool {
    live.controls.send
        && !sh.calls.asks.takes_your_voice()
        && sh.calls.microphone() == MicrophoneState::InTheCall
}

/// Whoever can't be heard now goes dark at once, without the hold: you when not
/// [`heard`], others when [`quiet`].
fn hush(sh: &Shared, live: &mut Live) {
    let gone_quiet: Vec<UserId> = live
        .speaking
        .shown()
        .iter()
        .map(|s| s.user)
        .filter(|&user| {
            if user == sh.user.id {
                !heard(sh, live)
            } else {
                quiet(sh, user)
            }
        })
        .collect();
    if gone_quiet.is_empty() {
        return;
    }
    for user in gone_quiet {
        live.speaking.silence(user);
    }
    set_speakers(sh, live.speaking.shown());
}

fn set_speakers(sh: &Shared, speakers: Vec<Speaker>) {
    if sh.calls.set_speakers(speakers) {
        let _ = sh.events.send(ClientEvent::SpeakingChanged);
    }
}

/// When to try connecting again.
#[derive(Default)]
struct Retry {
    at: Option<Instant>,
    /// Failed attempts in a row.
    attempts: u32,
    /// Not until asked (a new room, or [`crate::ClientHandle::retry_call`]).
    held: bool,
    /// A refused pass was replaced at once already.
    replaced: bool,
}

impl Retry {
    fn due(&self) -> bool {
        !self.held && self.at.is_none_or(|at| at <= Instant::now())
    }

    fn hold(&mut self) {
        self.attempts += 1;
        self.at = None;
        self.held = true;
    }

    fn reset(&mut self) {
        *self = Retry::default();
    }

    fn back_off(&mut self) {
        let doubled = RETRY_FIRST.saturating_mul(1 << self.attempts.min(5));
        let wait = doubled.min(RETRY_CAP);
        // Up to a quarter more, so that retries spread out.
        let jitter = wait.mul_f64(fastrand::f64() / 4.0);
        self.attempts += 1;
        self.at = Some(Instant::now() + wait + jitter);
    }

    /// The media server is there, so another pass is asked for at once; but one that
    /// refuses each isn't asked over and over.
    fn with_another_pass(&mut self) {
        if std::mem::replace(&mut self.replaced, true) {
            self.back_off();
        } else {
            self.wait(Duration::ZERO);
        }
    }

    fn wait(&mut self, wait: Duration) {
        self.attempts += 1;
        self.at = Some(Instant::now() + wait);
    }

    async fn sleep(&self) {
        match self.at {
            Some(at) => tokio::time::sleep_until(at).await,
            None => std::future::pending().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_is_let_go_when_its_closed_and_when_the_next_one_is_opened() {
        let began = |second| Some(OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(second));
        let of = ShareId::from(UserId::new());
        let lets_go = |known, now: Option<Option<OffsetDateTime>>| {
            let volume = ShareVolume::FULL;
            let received = HashMap::from([(
                of,
                Received {
                    since: known,
                    volume,
                },
            )]);
            let watchable = now.map(|since| (of, since)).into_iter().collect();
            no_longer_watched(&received, &watchable) == [of]
        };
        assert!(lets_go(began(1), None), "closed, or over");
        assert!(!lets_go(began(1), Some(began(1))));
        assert!(lets_go(began(1), Some(began(2))), "the next one");
        assert!(!lets_go(None, Some(began(1))), "known only now");
        assert!(
            !lets_go(began(1), Some(None)),
            "its sharer is on the way back"
        );
    }

    #[test]
    fn retries_wait_longer_each_time_up_to_a_cap() {
        let mut retry = Retry::default();
        assert!(retry.due(), "the first attempt doesn't wait");
        let mut waits = Vec::new();
        for _ in 0..8 {
            let before = Instant::now();
            retry.back_off();
            waits.push(retry.at.unwrap() - before);
        }
        assert!(
            waits[0] >= RETRY_FIRST && waits[0] <= RETRY_FIRST * 5 / 4 + Duration::from_millis(5)
        );
        assert!(waits[1] > waits[0]);
        assert!(
            waits
                .iter()
                .all(|w| *w <= RETRY_CAP * 5 / 4 + Duration::from_millis(5))
        );
        assert!(!retry.due());
        retry.reset();
        assert!(retry.due());
    }

    #[test]
    fn a_refused_pass_is_replaced_at_once_but_only_once() {
        let mut retry = Retry::default();
        // As when the call that ended was taken out of the room.
        retry.back_off();
        retry.with_another_pass();
        assert!(retry.due(), "the media server is there");
        for _ in 0..2 {
            retry.with_another_pass();
            assert!(!retry.due(), "it refuses whatever we bring");
        }
        retry.reset();
        retry.with_another_pass();
        assert!(retry.due(), "another call");
    }

    #[test]
    fn the_system_picker_gets_time_for_the_person_to_choose() {
        assert_eq!(start_timeout(ShareTarget::Window(1)), SHARE_START_TIMEOUT);
        assert_eq!(start_timeout(ShareTarget::Screen(1)), SHARE_START_TIMEOUT);
        let picker = start_timeout(ShareTarget::SystemPicker);
        assert_eq!(picker, PICK_WAIT + SHARE_START_TIMEOUT);
        assert!(
            picker > PICK_WAIT,
            "a choice made late still has time to start"
        );
    }
}
