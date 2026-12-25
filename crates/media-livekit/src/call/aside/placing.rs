//! Putting the second track into the room, and making sure that it has its own place with
//! the media server ([`crate::announcing`]). In another's it could be had by everyone.
//!
//! LiveKit reports on every track that has a place, and on none that's left over. So this
//! one has a place once it's reported on, and its own if none but its own was free from when
//! it was announced until then. That's seen to by both ends: every other sound had arrived
//! before, and no other was announced meanwhile. What tells of that is the track itself, on
//! trial: it's open with what the room gets, silence while you hold the key, and nobody is on
//! its list.
//!
//! If it isn't reported on, some track of this connection was never announced and has taken
//! its place. Which one can't be told, so all your sounds are announced anew, once in a
//! connection: that's a second in which nobody hears you. The same if another sound was
//! announced meanwhile, as then it can't be told whose place is whose.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use livekit::prelude::*;

use super::super::microphone::{Microphone, Told};
use super::super::microphone_publish_options;
use crate::announcing::Announcing;
use crate::reception::{self, Numbers, Reception};
use crate::share::OwnSound;
use crate::taking_out::{UNTIL_GONE, take_out};

/// How often to look whether the media server has reported on it, which it does within a
/// second of the first it gets.
const LOOK: Duration = Duration::from_millis(50);

/// What became of the second track.
pub(super) enum Placed {
    /// It's in the room, by this id, over that connection, and has its own place.
    In(String, ParticipantSid),
    NotIn,
    /// The media server gets sounds, and not this one, or it may have another's place.
    LeftOver(ParticipantSid),
    /// The other sounds come first.
    NotYet,
    /// Those that had no business there were taken out.
    Cleared,
}

/// All your sounds in a call, of which at most one for a few.
#[derive(Clone)]
pub(super) struct Sounds {
    pub(super) room: Arc<Room>,
    pub(super) microphone: Microphone,
    /// Your share's.
    pub(super) share: OwnSound,
}

/// The sounds beside the second track, as long as none is announced and none goes.
#[derive(PartialEq, Eq)]
struct Others {
    session: ParticipantSid,
    sids: BTreeSet<String>,
    announced: u64,
}

impl Sounds {
    /// Takes out `strays`. If one may never have been announced, it's to `wait` until another
    /// can be.
    pub(super) async fn clear(self, strays: Vec<TrackSid>, wait: bool) -> Placed {
        for sid in &strays {
            take_out(&self.room.local_participant(), sid).await;
        }
        if wait {
            tokio::time::sleep(UNTIL_GONE).await;
        }
        Placed::Cleared
    }

    /// Each goes out and comes back by what looks after it: the microphone's keeper is woken
    /// for that ([`Microphone::announce_anew`]).
    pub(super) fn announce_anew(&self) {
        self.microphone.announce_anew();
        self.share.announce_anew(self.room.clone());
    }

    /// Puts a second track into the room, for nobody to have yet.
    pub(super) async fn place(self) -> Placed {
        match self.microphone.is_announced(&self.room) {
            Told::Yes => {}
            Told::NotYet => return Placed::NotYet,
            Told::Doubtful => {
                self.announce_anew();
                return Placed::NotYet;
            }
        }
        let Some(others) = self.all_arrived().await else {
            return Placed::NotYet;
        };
        let me = self.room.local_participant();
        let track = self.microphone.new_aside();
        let id = track.rtc_track().id();
        let options = microphone_publish_options();
        let published = me.publish_track(LocalTrack::Audio(track), options).await;
        let publication = match published {
            Ok(publication) => publication,
            Err(e) => {
                tracing::warn!(error = %e, "couldn't publish the track for talking aside");
                self.microphone.tried_aside();
                return Placed::NotIn;
            }
        };
        let reception = self.reception(&others.session, &id).await;
        self.microphone.tried_aside();
        let sid = publication.sid();
        let is_its_own = self.others(Some(&sid)).is_some_and(|now| now == others);
        match reception {
            Reception::Received if is_its_own => Placed::In(sid.to_string(), others.session),
            // It's a stray.
            _ if me.sid() != others.session => Placed::NotIn,
            // Also if another sound came meanwhile: one that has its place loses that as it
            // goes, and nobody would hear it again.
            Reception::Received | Reception::NotReceived => Placed::LeftOver(others.session),
            Reception::Unknown | Reception::NotSent => Placed::NotIn,
        }
    }

    /// The others, if each of them is where it belongs as far as this device knows; `None`
    /// while one is on its way, or a reconnect is.
    fn others(&self, but: Option<&TrackSid>) -> Option<Others> {
        // First: one announced after this is one too many the next time.
        let announced = self.announced()?;
        let me = self.room.local_participant();
        let share = self.share.sent();
        let all_there = self.microphone.is_announced(&self.room) == Told::Yes
            && (!share.is_wanted() || share.is_there(&self.room));
        let sids = sounds(&me).map(|publication| publication.sid());
        all_there.then(|| Others {
            session: me.sid(),
            sids: (sids.filter(|sid| Some(sid) != but))
                .map(|sid| sid.to_string())
                .collect(),
            announced,
        })
    }

    fn announced(&self) -> Option<u64> {
        let count = |of: &Announcing| of.so_far();
        Some(count(&self.microphone.announcing)? + count(&self.share.announcing)?)
    }

    /// The others, once the media server has been offered every one of them. It gives a track
    /// its place by the offer, before anything of it is sent, and goes by one offer after the
    /// other: none can take a place later than a track that's published now, be it one that
    /// was silent until then.
    async fn all_arrived(&self) -> Option<Others> {
        let others = self.others(None)?;
        let stats = reception::numbers_of(&self.room).await?;
        let offered = |publication: LocalTrackPublication| match publication.track() {
            Some(LocalTrack::Audio(track)) => Numbers::of(&stats, &track.rtc_track().id()).offered,
            _ => false,
        };
        let all = sounds(&self.room.local_participant()).all(offered);
        (all && self.others(None)? == others).then_some(others)
    }

    /// Whether the media server gets the track `id` in this `session`.
    async fn reception(&self, session: &ParticipantSid, id: &str) -> Reception {
        let numbers = async || {
            let stats = reception::numbers_of(&self.room).await?;
            let is_same = self.room.local_participant().sid() == *session;
            is_same.then(|| Numbers::of(&stats, id))
        };
        let reported = async {
            loop {
                tokio::time::sleep(LOOK).await;
                let now = numbers().await;
                if now.is_some_and(|now| now.reported.is_some()) {
                    return Reception::Received;
                }
            }
        };
        let unanswered = Mutex::default();
        tokio::select! {
            reception = reported => reception,
            // That it doesn't takes longer to tell.
            reception = reception::watch(numbers, &unanswered) => reception,
        }
    }
}

/// All your sounds in the room.
fn sounds(me: &LocalParticipant) -> impl Iterator<Item = LocalTrackPublication> {
    let all = me.track_publications().into_values();
    all.filter(|publication| publication.kind() == TrackKind::Audio)
}

#[cfg(test)]
mod tests {
    use livekit::rtc_engine::lk_runtime::LkRuntime;
    use livekit::webrtc::audio_source::RtcAudioSource;
    use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;
    use yapp_client_core::call::CallEvents;
    use yapp_domain::ChannelId;
    use yapp_protocol::share::MediaSource;

    use super::super::super::microphone::InSilence;
    use super::super::super::reconnect_tests::{livekit, pass, turn};
    use super::super::super::{device_alone, device_in_silence};
    use super::*;
    use crate::gate::Gate;

    /// What becomes of the second track of someone muted, whose microphone is a device's.
    async fn placed_muted(in_silence: Option<InSilence>) -> Option<Placed> {
        let pass = pass(&livekit()?, ChannelId::new(), &[MediaSource::Microphone]);
        let connected = Room::connect(&pass.url, &pass.token, RoomOptions::default());
        let room = Arc::new(connected.await.unwrap().0);
        let track = LocalAudioTrack::create_audio_track("microphone", RtcAudioSource::Device);
        let told = Arc::new(|_| {});
        let microphone = Microphone::new(track, Gate::default(), false, true, told, in_silence);
        let usual = LocalTrack::Audio(microphone.track());
        let me = room.local_participant();
        me.publish_track(usual, microphone_publish_options())
            .await
            .unwrap();
        let sounds = Sounds {
            room: room.clone(),
            microphone,
            share: OwnSound::new(CallEvents::channel().0),
        };
        let until = tokio::time::Instant::now() + Duration::from_secs(20);
        let placed = loop {
            match sounds.clone().place().await {
                Placed::NotYet if tokio::time::Instant::now() < until => {
                    tokio::time::sleep(LOOK).await
                }
                placed => break placed,
            }
        };
        room.close().await.unwrap();
        Some(placed)
    }

    /// The system shows that a microphone is on, so it's to stay off. No test has one: what's
    /// sent here can only be the silence in its place.
    #[tokio::test(flavor = "multi_thread")]
    async fn muted_the_trial_needs_no_microphone() {
        let _turn = turn().await;
        let _alone = device_alone().await;
        let runtime = LkRuntime::instance();
        let Some(placed) = placed_muted(Some(device_in_silence())).await else {
            return;
        };
        assert!(matches!(placed, Placed::In(..)));
        assert!(!runtime.pc_factory().recording_is_initialized());
        assert_eq!(
            runtime.pc_factory().recording_devices(),
            0,
            "none was looked for"
        );
        // It was the silence in the device's place: with the device open there's nothing to
        // send, as none is there.
        runtime.pc_factory().set_adm_recording_silent(false);
        let without = placed_muted(None).await;
        runtime.pc_factory().set_adm_recording_silent(true);
        assert!(!matches!(without, Some(Placed::In(..))), "nothing was sent");
    }
}
