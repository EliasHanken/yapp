//! One direct connection: your voice to them, theirs to you, and a beat both ways
//! ([`pulse`](super::pulse)).
//!
//! A peer connection of its own, beside the room's. Your voice is a second track of the
//! same microphone: the room's is muted by the SDK's doing, and this one by ours. The two
//! sides exchange one offer and one answer, complete with addresses, and each is cut down
//! to what it should hold ([`sdp`](super::sdp)). There is no STUN and no TURN server: it
//! connects over a network both are on, or not at all.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use livekit::prelude::{LocalAudioTrack, RtcAudioSource};
use livekit::rtc_engine::lk_runtime::LkRuntime;
use livekit::webrtc::audio_track::RtcAudioTrack;
use livekit::webrtc::data_channel::{DataChannel, DataChannelInit};
use livekit::webrtc::peer_connection::{
    AnswerOptions, IceGatheringState, OfferOptions, PeerConnection, PeerConnectionState,
};
use livekit::webrtc::peer_connection_factory::{ContinualGatheringPolicy, RtcConfiguration};
#[cfg(test)]
use livekit::webrtc::rtp_sender::RtpSender;
use livekit::webrtc::session_description::{SdpType, SessionDescription};
use livekit::webrtc::stats::RtcStats;
use livekit::webrtc::{MediaType, RtcError};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use yapp_client_core::call::CallError;

use super::gate::Gate;
use super::sdp::{self, Addresses, Unusable};
use crate::arriving::silent_until_ours;
use crate::call::VOICE_BITRATE;
use crate::headless::{self, Hear};

/// A device knows its own addresses at once; one network that doesn't answer isn't waited
/// for longer.
const GATHERING: Duration = Duration::from_secs(2);

/// How long it waits for its first address: without one there's nothing to send, and on a
/// very busy computer even that takes a while.
const FIRST_ADDRESS: Duration = Duration::from_secs(10);

/// What the data channel carries: that this side is there, or that it's leaving. Nothing
/// else is taken from it.
const HERE: &[u8] = b"+";
const LEAVING: &[u8] = b"-";

pub(super) struct Path {
    peer: PeerConnection,
    ours: LocalAudioTrack,
    /// Held for the gate on it, too, which goes with it.
    theirs: RtcAudioTrack,
    /// Headless only: hands what they say to the call's `hear`.
    ear: Option<JoinHandle<()>>,
    beats: DataChannel,
    heard: Arc<Heard>,
    /// The source their voice comes from, once they said (its SSRC).
    announced: Mutex<Option<u32>>,
    /// This device's addresses as they're found, then `None`. For the one description.
    found: Mutex<Option<mpsc::UnboundedReceiver<Option<String>>>>,
}

/// What came over the data channel.
#[derive(Default)]
struct Heard {
    last_beat: Mutex<Option<Instant>>,
    /// They're leaving, or sent something a call has no use for: anyone could fill this
    /// device's memory with that.
    over: AtomicBool,
}

impl Path {
    /// A connection that sends `source`, if you're to `send`, and plays what comes through
    /// `gate`. It isn't even handed that unless it's `active` ([`Self::set_active`]). It finds
    /// no addresses and connects to nothing yet.
    pub(super) fn new(
        source: RtcAudioSource,
        send: bool,
        active: bool,
        gate: Gate,
        ear: Option<(String, Hear)>,
    ) -> Result<Path, CallError> {
        // libwebrtc plays what comes without having been announced, too.
        silent_until_ours();
        let runtime = LkRuntime::instance();
        let factory = runtime.pc_factory();
        let mut config = RtcConfiguration::default();
        config.continual_gathering_policy = ContinualGatheringPolicy::GatherOnce;
        config.audio_jitter_buffer_fast_accelerate = crate::neteq::tuning();
        let peer = factory
            .create_peer_connection(config)
            .map_err(|_| failed("no connection could be made"))?;
        let found = addresses_of(&peer);

        // Muted before it's added, so it never sends a sound it shouldn't.
        let ours = LocalAudioTrack::create_audio_track("microphone", source);
        turn(&ours, send);
        peer.add_track(ours.rtc_track().into(), &["direct"])
            .map_err(|_| failed("it took no microphone"))?;
        let transceiver = (peer.transceivers().into_iter().next())
            .ok_or_else(|| failed("it has no place for a voice"))?;
        // A mute alone comes too late for the first piece it's handed.
        (transceiver.sender().set_active(active))
            .map_err(|_| failed("its microphone couldn't be stopped"))?;
        // As through the media server: RED first (each packet also carries the one before,
        // so a single lost one is recovered), around Opus.
        let mut codecs = factory
            .get_rtp_receiver_capabilities(MediaType::Audio)
            .codecs;
        let place = |mime: &str| {
            ["audio/red", "audio/opus"]
                .iter()
                .position(|codec| codec.eq_ignore_ascii_case(mime))
        };
        codecs.retain(|codec| place(&codec.mime_type).is_some());
        codecs.sort_by_key(|codec| place(&codec.mime_type));
        transceiver
            .set_codec_preferences(codecs)
            .map_err(|_| failed("it takes no voice codec"))?;

        // On theirs before anything can come.
        let theirs = match transceiver.receiver().track() {
            Some(livekit::webrtc::media_stream_track::MediaStreamTrack::Audio(track)) => track,
            _ => return Err(failed("it plays no voice")),
        };
        let route = gate.route();
        theirs.set_playout_processor(Box::new(gate));
        let ear = ear.map(|(who, hear)| headless::listen(theirs.clone(), who, hear));

        // Both sides open it by the same number, and a late beat is worth nothing.
        let beats = DataChannelInit {
            ordered: false,
            max_retransmits: Some(0),
            negotiated: true,
            id: 0,
            ..DataChannelInit::default()
        };
        let beats = peer
            .create_data_channel("beats", beats)
            .map_err(|_| failed("it has no data channel"))?;
        let heard = Arc::new(Heard::default());
        beats.on_message(Some(Box::new({
            let heard = heard.clone();
            move |message| {
                if message.data == HERE {
                    let now = Instant::now();
                    *lock(&heard.last_beat) = Some(now);
                    route.beat(now);
                } else {
                    heard.over.store(true, Ordering::SeqCst);
                }
            }
        })));
        // The one above is agreed on without this; it's for any other they open.
        peer.on_data_channel(Some(Box::new({
            let heard = heard.clone();
            move |_| heard.over.store(true, Ordering::SeqCst)
        })));
        Ok(Path {
            peer,
            ours,
            theirs,
            ear,
            beats,
            heard,
            announced: Mutex::new(None),
            found: Mutex::new(Some(found)),
        })
    }

    /// What to send them, to begin. `described` is called once this side's part stands, and
    /// its addresses are still to be found.
    pub(super) async fn offer(&self, described: impl FnOnce()) -> Result<String, CallError> {
        // Not the default, which would make it send only.
        let both_ways = OfferOptions {
            offer_to_receive_audio: None,
            offer_to_receive_video: None,
            ..OfferOptions::default()
        };
        let offer = (self.peer.create_offer(both_ways).await)
            .map_err(|_| failed("it couldn't make an offer"))?;
        self.describe(offer, described).await
    }

    /// What to send back for `offer`, whose addresses count towards `theirs`.
    pub(super) async fn answer(
        &self,
        offer: &str,
        theirs: &Mutex<Addresses>,
        described: impl FnOnce(),
    ) -> Result<String, CallError> {
        self.take(offer, SdpType::Offer, theirs).await?;
        let answer = (self.peer.create_answer(AnswerOptions::default()).await)
            .map_err(|_| failed("it couldn't answer"))?;
        let answer = self.describe(answer, described).await?;
        self.limit_bitrate();
        Ok(answer)
    }

    /// They answered.
    pub(super) async fn accept(
        &self,
        answer: &str,
        theirs: &Mutex<Addresses>,
    ) -> Result<(), CallError> {
        self.take(answer, SdpType::Answer, theirs).await?;
        self.limit_bitrate();
        Ok(())
    }

    /// Takes what they sent. An error never quotes it: it holds their addresses.
    async fn take(
        &self,
        text: &str,
        kind: SdpType,
        theirs: &Mutex<Addresses>,
    ) -> Result<(), CallError> {
        let (text, source) = sdp::received(text, &mut lock(theirs)).map_err(unusable)?;
        *lock(&self.announced) = Some(source);
        let description = SessionDescription::parse(&text, kind)
            .map_err(|_| failed("what they sent can't be read"))?;
        (self.peer.set_remote_description(description).await)
            .map_err(|_| failed("what they sent doesn't fit"))
    }

    /// Finds this device's addresses, and says it all in one.
    async fn describe(
        &self,
        description: SessionDescription,
        described: impl FnOnce(),
    ) -> Result<String, CallError> {
        let text = description.to_string();
        let found = lock(&self.found).take();
        let mut found = found.ok_or_else(|| failed("it's described already"))?;
        (self.peer.set_local_description(description).await)
            .map_err(|_| failed("it doesn't take its own description"))?;
        described();
        sdp::to_send(&text, &gathered(&mut found).await).map_err(unusable)
    }

    /// Opus's ceiling, as through the media server.
    fn limit_bitrate(&self) {
        for sender in self.peer.senders() {
            let mut parameters = sender.parameters();
            for encoding in &mut parameters.encodings {
                encoding.max_bitrate = Some(VOICE_BITRATE);
            }
            if sender.set_parameters(parameters).is_err() {
                tracing::warn!("a direct connection didn't take the voice's bitrate");
            }
        }
    }

    #[cfg(test)]
    pub(super) fn peer(&self) -> &PeerConnection {
        &self.peer
    }

    #[cfg(test)]
    pub(super) fn ends(&self) -> (RtpSender, RtcAudioTrack) {
        (self.peer.senders().remove(0), self.theirs.clone())
    }

    pub(super) fn ours(&self) -> &LocalAudioTrack {
        &self.ours
    }

    /// Sends your voice, or silence.
    pub(super) fn send(&self, send: bool) {
        turn(&self.ours, send);
    }

    /// Whether it's handed your voice at all: not while that's said to a few. False if it
    /// couldn't be told, and may still send.
    pub(super) fn set_active(&self, active: bool) -> bool {
        let told = (self.peer.senders().iter()).all(|sender| sender.set_active(active).is_ok());
        told || self.peer.connection_state() == PeerConnectionState::Closed
    }

    pub(super) fn beat(&self) {
        self.say(HERE);
    }

    pub(super) fn say(&self, what: &[u8]) {
        // Not open yet, or not any more: they'll notice.
        let _ = self.beats.send(what, true);
    }

    /// Tells them this side is leaving, so they needn't find out.
    pub(super) fn say_leaving(&self) {
        self.say(LEAVING);
    }

    pub(super) fn last_beat(&self) -> Option<Instant> {
        *lock(&self.heard.last_beat)
    }

    /// Whether it won't come back: they're leaving, sent what they shouldn't, or nothing
    /// connects them any more.
    pub(super) fn is_over(&self) -> bool {
        use PeerConnectionState::{Closed, Failed};
        self.heard.over.load(Ordering::SeqCst)
            || matches!(self.peer.connection_state(), Closed | Failed)
    }

    /// Whether anything else comes than the one voice they said they'd send. It isn't
    /// played ([`silent_until_ours`]), but nobody who means well sends it.
    pub(super) async fn has_strangers(&self) -> bool {
        let announced = *lock(&self.announced);
        has_strangers(self.peer.get_stats().await, announced)
    }

    pub(super) async fn stats(&self) -> Vec<RtcStats> {
        self.peer.get_stats().await.unwrap_or_default()
    }

    /// Their voice's track, by the name the numbers have for it.
    pub(super) fn their_track(&self) -> String {
        self.theirs.id()
    }
}

impl Drop for Path {
    fn drop(&mut self) {
        if let Some(ear) = &self.ear {
            ear.abort();
        }
        self.peer.close();
    }
}

/// The addresses `peer` finds from here on, and then `None`.
fn addresses_of(peer: &PeerConnection) -> mpsc::UnboundedReceiver<Option<String>> {
    let (tx, found) = mpsc::unbounded_channel();
    peer.on_ice_candidate(Some(Box::new({
        let tx = tx.clone();
        move |candidate| drop(tx.send(Some(candidate.candidate())))
    })));
    peer.on_ice_gathering_state_change(Some(Box::new(move |state| {
        if state == IceGatheringState::Complete {
            let _ = tx.send(None);
        }
    })));
    found
}

/// Everything [`addresses_of`] brings, or what it brought by the time there's no more waiting.
async fn gathered(found: &mut mpsc::UnboundedReceiver<Option<String>>) -> Vec<String> {
    let begun = tokio::time::Instant::now();
    let mut candidates = Vec::new();
    loop {
        let patience = match candidates.is_empty() {
            true => FIRST_ADDRESS,
            false => GATHERING,
        };
        match tokio::time::timeout_at(begun + patience, found.recv()).await {
            Ok(Some(Some(candidate))) => candidates.push(candidate),
            // That was all, or what was found by now will do.
            Ok(Some(None) | None) | Err(_) => return candidates,
        }
    }
}

/// Whether `stats` show a source other than the one they `announced`, or can't say.
fn has_strangers(stats: Result<Vec<RtcStats>, RtcError>, announced: Option<u32>) -> bool {
    let Ok(stats) = stats else {
        return true;
    };
    stats.iter().any(|stats| match stats {
        RtcStats::InboundRtp(inbound) => Some(inbound.stream.ssrc) != announced,
        _ => false,
    })
}

fn turn(track: &LocalAudioTrack, send: bool) {
    if send {
        track.enable();
    } else {
        track.disable();
    }
}

fn failed(why: &str) -> CallError {
    CallError::Direct(why.to_owned())
}

fn unusable(why: Unusable) -> CallError {
    CallError::Direct(why.to_string())
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use livekit::webrtc::RtcErrorType;
    use livekit::webrtc::stats::InboundRtpStats;

    use super::*;

    fn comes_from(sources: &[u32]) -> Result<Vec<RtcStats>, RtcError> {
        let inbound = |ssrc: &u32| {
            let mut stats = InboundRtpStats::default();
            stats.stream.ssrc = *ssrc;
            RtcStats::InboundRtp(stats)
        };
        Ok(sources.iter().map(inbound).collect())
    }

    /// What's gathered when addresses come after these many milliseconds, and how long it
    /// took. It's never said that those were all, unless `complete` says when.
    async fn gathers(after: &[u64], complete: Option<u64>) -> (usize, u64) {
        let (tx, mut found) = mpsc::unbounded_channel();
        let begun = tokio::time::Instant::now();
        let some = |ms: &u64| (*ms, Some("an address".to_owned()));
        for (ms, news) in after.iter().map(some).chain(complete.map(|ms| (ms, None))) {
            let tx = tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(ms)).await;
                let _ = tx.send(news);
            });
        }
        let count = gathered(&mut found).await.len();
        drop(tx);
        (count, begun.elapsed().as_millis() as u64)
    }

    #[tokio::test(start_paused = true)]
    async fn a_network_that_doesnt_answer_isnt_waited_for_but_a_first_address_is() {
        assert_eq!(gathers(&[5, 10], Some(20)).await, (2, 20), "all of them");
        assert_eq!(gathers(&[5, 5_000], None).await, (1, 2_000));
        assert_eq!(gathers(&[3_500, 9_000], None).await, (1, 3_500), "late");
        assert_eq!(gathers(&[], Some(30)).await, (0, 30), "no network at all");
        assert_eq!(gathers(&[], None).await, (0, 10_000));
    }

    #[test]
    fn whoever_wasnt_announced_is_a_stranger_alone_or_not() {
        assert!(!has_strangers(comes_from(&[]), Some(7)), "nothing yet");
        assert!(!has_strangers(comes_from(&[7]), Some(7)));
        assert!(has_strangers(comes_from(&[7, 8]), Some(7)));
        assert!(has_strangers(comes_from(&[8]), Some(7)), "alone");
        assert!(has_strangers(comes_from(&[7]), None), "none announced yet");
    }

    #[test]
    fn not_knowing_who_comes_counts_as_a_stranger() {
        let error = RtcError {
            error_type: RtcErrorType::Internal,
            message: String::new(),
        };
        assert!(has_strangers(Err(error), Some(7)));
    }
}
