//! The soundboard in a call (`soundboard.v1`, docs/plans/2026-12-22-soundboard.md): when
//! someone plays a sound, this device plays its own copy, if you want to hear it.
//!
//! The sounds of your room's workspace are fetched when you join, and kept in memory while
//! you're in the call: never on disk, so one that was taken down is gone. Who played what is
//! said whether or not you hear it, and not kept. One sound plays at a time. It stops when you
//! turn sounds off, deafen, or mute or block whoever played it, when it's removed, and when
//! you leave.
//!
//! Those who may keep a workspace's sounds add, change and remove them from here too. The
//! server is asked each time: none are kept for that.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use yapp_domain::{
    ChannelId, ChannelMedium, ReactionEmoji, SoundId, SoundName, UserId, WorkspaceId,
};
use yapp_protocol::http::ListWorkspacesResponse;
use yapp_protocol::soundboard::{
    EditSoundRequest, MAX_BYTES, ONE_EVERY, PlaySoundRequest, SetSoundboardRequest, SoundDto,
};

use crate::call::{SoundToPlay, StopSound};
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::ClientError;

type Result<T> = std::result::Result<T, ClientError>;

/// The preference that keeps [`SoundboardPrefs`].
const KEY: &str = "soundboard";
/// A sound that can't start this soon after it was played isn't funny any more.
const LATE: Duration = Duration::from_secs(1);

/// A workspace's sounds, oldest first.
pub type SoundList = Arc<Vec<SoundDto>>;

/// How this device plays others' sounds and yours in a call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundboardPrefs {
    /// Any at all.
    pub on: bool,
    /// 0 to 100, down from as loud as they're meant to be.
    pub volume: u8,
    /// Whose sounds you don't hear. They aren't told.
    pub muted: BTreeSet<UserId>,
}

impl Default for SoundboardPrefs {
    fn default() -> Self {
        SoundboardPrefs {
            on: true,
            volume: 100,
            muted: BTreeSet::new(),
        }
    }
}

impl SoundboardPrefs {
    fn parse(stored: Option<&str>) -> SoundboardPrefs {
        stored
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default()
    }

    /// The volume as a linear gain, squared as [`crate::SoundPrefs::gain`] is.
    fn gain(&self) -> f32 {
        let volume = f32::from(self.volume.min(100)) / 100.0;
        volume * volume
    }
}

#[derive(Default)]
pub(crate) struct Soundboard(Mutex<Held>);

#[derive(Default)]
struct Held {
    /// Your choices once read or set; `None` until then.
    prefs: Option<SoundboardPrefs>,
    /// The workspaces that have it on.
    on: HashSet<WorkspaceId>,
    /// The voice rooms sounds can be played in, and each one's workspace.
    rooms: HashMap<ChannelId, WorkspaceId>,
    /// The workspace whose sounds are kept: that of your call.
    here: Option<WorkspaceId>,
    /// What `here` has.
    known: KnownSounds,
    /// You want to hear them, so their files are worth keeping.
    hears: bool,
    /// Counts every change of what to keep: a fetch begun before the last is out of date.
    round: u64,
    /// `here`'s sounds, as far as they're fetched.
    files: HashMap<SoundId, Arc<[u8]>>,
    playing: Option<Playing>,
    /// When your last one doesn't hold you up any more, whichever room you're in.
    yours: Option<Instant>,
    /// When a room is free for the next one, as far as this device can tell.
    busy: Option<(ChannelId, Instant)>,
}

/// The sounds of your call's workspace ([`CallSounds::sounds`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum KnownSounds {
    /// Being asked for.
    #[default]
    Loading,
    /// They couldn't be fetched: [`ClientHandle::fetch_call_sounds`] tries again.
    Failed,
    Known(SoundList),
}

/// The soundboard of the call this device is in ([`ClientHandle::call_sounds`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallSounds {
    pub workspace: WorkspaceId,
    pub sounds: KnownSounds,
    /// So long until you can play one, as another is playing or yours was just now. The
    /// server decides; this is what the device can tell.
    pub wait: Option<Duration>,
}

/// The sound last played. It may be over.
struct Playing {
    room: ChannelId,
    by: UserId,
    sound: SoundId,
    stop: StopSound,
}

impl Soundboard {
    fn lock(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take what the workspace list says.
    pub(crate) fn take_directory(&self, dir: &ListWorkspacesResponse) {
        let on = || dir.workspaces.iter().filter(|w| w.soundboard);
        let rooms = on().flat_map(|w| {
            let voice = (w.channels.iter()).filter(|c| c.medium == ChannelMedium::Voice);
            voice.map(|c| (c.id, w.id))
        });
        let mut held = self.lock();
        held.rooms = rooms.collect();
        held.on = on().map(|w| w.id).collect();
    }
}

impl Held {
    /// The sound `id`, if it's one of your call's workspace and known.
    fn sound(&self, id: SoundId) -> Option<&SoundDto> {
        match &self.known {
            KnownSounds::Known(sounds) => sounds.iter().find(|s| s.id == id),
            KnownSounds::Loading | KnownSounds::Failed => None,
        }
    }

    /// Nobody can play one in `room` for `wait` from now; what was known of a longer wait
    /// there stays.
    fn busy_for(&mut self, room: ChannelId, wait: Duration) {
        let before = self.busy_until(room);
        self.busy = before.max(Some(Instant::now() + wait)).map(|t| (room, t));
    }

    fn busy_until(&self, room: ChannelId) -> Option<Instant> {
        let (busy, until) = self.busy?;
        (busy == room).then_some(until)
    }

    /// How long until you can play one in `room`.
    fn wait(&self, room: ChannelId) -> Option<Duration> {
        let until = self.yours.max(self.busy_until(room))?;
        let wait = until.checked_duration_since(Instant::now())?;
        Some(wait).filter(|wait| !wait.is_zero())
    }

    fn stop(&mut self) {
        if let Some(playing) = self.playing.take() {
            playing.stop.stop();
        }
    }
}

/// You sit in `room` on this device now, or nowhere; or what you want to hear may have
/// changed. By the seat and not the call: without a microphone, or while it connects, you
/// can still play sounds to the others. Cheap when nothing changed.
pub(crate) fn follow(sh: &Arc<Shared>, room: Option<ChannelId>) {
    let prefs = chosen(sh);
    let mut held = sh.soundboard.lock();
    if let Some(playing) = &held.playing
        && (room != Some(playing.room) || !wanted(sh, &prefs, playing.room, playing.by))
    {
        held.stop();
    }
    let here = room.and_then(|room| held.rooms.get(&room).copied());
    if held.here == here && held.hears == prefs.on {
        return;
    }
    if held.here != here {
        held.here = here;
        held.known = KnownSounds::Loading;
        held.files.clear();
    }
    // Files of sounds nobody will hear aren't worth keeping.
    held.hears = prefs.on;
    if !held.hears {
        held.files.clear();
    }
    held.round += 1;
    let round = held.round;
    drop(held);
    if let Some(workspace) = here {
        gather(sh, workspace, round);
    }
}

/// Your call is about to end: the sound that plays ends before it. What is known stays, as
/// the next call may be in the same workspace: see [`follow`].
pub(crate) fn stop(sh: &Shared) {
    sh.soundboard.lock().stop();
}

/// `workspace`'s sounds changed.
pub(crate) fn changed(sh: &Arc<Shared>, workspace: WorkspaceId) {
    let _ = sh.events.send(ClientEvent::SoundsChanged {
        workspace_id: workspace,
    });
    look_again(sh, Some(workspace));
}

/// Fetch the sounds of your call's workspace again, if that's `workspace` or none is
/// named: they changed, or may have while we weren't connected.
pub(crate) fn look_again(sh: &Arc<Shared>, workspace: Option<WorkspaceId>) {
    let mut held = sh.soundboard.lock();
    let Some(here) = held.here.filter(|w| workspace.is_none_or(|ws| ws == *w)) else {
        return;
    };
    held.round += 1;
    let round = held.round;
    drop(held);
    gather(sh, here, round);
}

/// Fetch `workspace`'s sounds that aren't held, and let go of those that are gone.
fn gather(sh: &Arc<Shared>, workspace: WorkspaceId, round: u64) {
    let sh = sh.clone();
    crate::spawning::spawn(async move {
        if let Err(e) = gathered(&sh, workspace, round).await {
            // One that is played is fetched then.
            tracing::debug!(error = %e, "fetching the call's sounds failed");
            let mut held = sh.soundboard.lock();
            if held.round == round && held.known == KnownSounds::Loading {
                held.known = KnownSounds::Failed;
                drop(held);
                let _ = sh.events.send(ClientEvent::CallSoundsChanged);
            }
        }
    });
}

async fn gathered(sh: &Shared, workspace: WorkspaceId, round: u64) -> Result<()> {
    let sounds = Arc::new(sh.api.sounds(workspace).await?);
    let hears = {
        let mut held = sh.soundboard.lock();
        if held.round != round {
            return Ok(());
        }
        let there = |id: &SoundId| sounds.iter().any(|s| s.id == *id);
        held.files.retain(|id, _| there(id));
        if held.playing.as_ref().is_some_and(|p| !there(&p.sound)) {
            held.stop();
        }
        held.known = KnownSounds::Known(sounds.clone());
        held.hears
    };
    let _ = sh.events.send(ClientEvent::CallSoundsChanged);
    for sound in sounds.iter().filter(|_| hears) {
        fetched(sh, sound.id, round).await?;
        if sh.soundboard.lock().round != round {
            return Ok(());
        }
    }
    Ok(())
}

/// The file of `sound`: held already, or fetched now, and kept if `round` still goes.
async fn fetched(sh: &Shared, sound: SoundId, round: u64) -> Result<Arc<[u8]>> {
    let file = held_or_fetched(sh, sound).await?;
    let mut held = sh.soundboard.lock();
    if held.round == round && held.hears && held.here.is_some() {
        held.files.insert(sound, file.clone());
    }
    Ok(file)
}

async fn held_or_fetched(sh: &Shared, sound: SoundId) -> Result<Arc<[u8]>> {
    if let Some(file) = sh.soundboard.lock().files.get(&sound) {
        return Ok(file.clone());
    }
    let file = sh.api.sound_file(sound, MAX_BYTES).await?;
    let file = file.ok_or_else(|| ClientError::Corrupt("a sound larger than one may be".into()))?;
    Ok(file.into())
}

/// `by` played `sound` in `room`: say so if that's your call, and play it if you want to
/// hear it.
pub(crate) fn played(sh: &Arc<Shared>, room: ChannelId, by: UserId, sound: SoundId) {
    let latest = tokio::time::Instant::now() + LATE;
    let prefs = chosen(sh);
    let stop = StopSound::default();
    let round = {
        let mut held = sh.soundboard.lock();
        if !shown(sh, &prefs, room, by) {
            return;
        }
        let known = held.sound(sound);
        let name = known.map(|s| s.name.clone());
        let length = known.map_or(0, |s| s.duration_ms);
        held.busy_for(room, Duration::from_millis(length.into()));
        let _ = sh.events.send(ClientEvent::SoundPlayed { by, name });
        if !wanted(sh, &prefs, room, by) {
            return;
        }
        // The server lets one play at a time; two would be a noise.
        held.stop();
        held.playing = Some(Playing {
            room,
            by,
            sound,
            stop: stop.clone(),
        });
        held.round
    };
    let sh = sh.clone();
    crate::spawning::spawn(async move {
        let file = tokio::time::timeout_at(latest, fetched(&sh, sound, round)).await;
        match file {
            Ok(Ok(file)) if !stop.is_stopped() => {
                let volume = prefs.gain();
                let sound = SoundToPlay { file, volume, stop };
                // The call may be connecting, and get to it only then.
                sh.calls.play_sound(sound, latest);
            }
            Ok(Ok(_)) => {}
            Ok(Err(e)) => tracing::debug!(error = %e, "fetching a sound that was played failed"),
            Err(_) => tracing::debug!("a sound came too late to be played"),
        }
    });
}

/// Whether you want to hear what `by` plays in `room`.
fn wanted(sh: &Shared, prefs: &SoundboardPrefs, room: ChannelId, by: UserId) -> bool {
    prefs.on && !crate::call::deafened(sh) && shown(sh, prefs, room, by)
}

/// Whether you want to know that `by` played something in `room`, heard or not: you both are
/// there, and you want to hear of them.
fn shown(sh: &Shared, prefs: &SoundboardPrefs, room: ChannelId, by: UserId) -> bool {
    sh.voice.here() == Some(room)
        // Whoever left, or was put out or kept out, isn't heard there any more.
        && !sh.voice.elsewhere(by, room)
        && !prefs.muted.contains(&by)
        // Whoever you muted for yourself is unheard altogether.
        && !crate::call::heard_at(sh, by).is_silent()
        // The server doesn't tell us of theirs; this is for one blocked just now.
        && !sh.blocks.contains(by)
}

fn chosen(sh: &Shared) -> SoundboardPrefs {
    let mut held = sh.soundboard.lock();
    held.prefs
        .get_or_insert_with(|| {
            let stored = sh.cache.pref(KEY).ok().flatten();
            SoundboardPrefs::parse(stored.as_deref())
        })
        .clone()
}

impl ClientHandle {
    /// Whether the server has a soundboard: offer its settings only then.
    pub fn server_has_soundboard(&self) -> bool {
        self.shared.server_soundboard.load(Ordering::Relaxed)
    }

    /// Pretend the last connection said whether the server has a soundboard, as `ready`
    /// would, until the next one does.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_soundboard(&self, has: bool) {
        self.shared.server_soundboard.store(has, Ordering::Relaxed);
    }

    /// Pretend this device sits in one of `workspace`'s `rooms`, all of which have the
    /// soundboard on, and knows its sounds.
    #[cfg(feature = "testing")]
    pub fn pretend_call_sounds(
        &self,
        workspace: WorkspaceId,
        rooms: &[ChannelId],
        sounds: KnownSounds,
    ) {
        let mut held = self.shared.soundboard.lock();
        held.rooms = rooms.iter().map(|room| (*room, workspace)).collect();
        held.here = Some(workspace);
        held.known = sounds;
        drop(held);
        let _ = self.shared.events.send(ClientEvent::CallSoundsChanged);
    }

    /// Pretend `workspace` has the soundboard on.
    #[cfg(feature = "testing")]
    pub fn pretend_soundboard_on(&self, workspace: WorkspaceId) {
        self.shared.soundboard.lock().on.insert(workspace);
    }

    /// Pretend the server said `by` played `sound` in `room`.
    #[cfg(feature = "testing")]
    pub fn pretend_sound_played(&self, room: ChannelId, by: UserId, sound: SoundId) {
        played(&self.shared, room, by, sound);
    }

    /// The soundboard of the call this device is in; `None` in no call, and in one where
    /// there is none: a conversation's, a workspace that has it off, an older server.
    /// [`ClientEvent::CallSoundsChanged`] says when to ask again, and the channel list when
    /// it's turned on or off.
    pub fn call_sounds(&self) -> Option<CallSounds> {
        let sh = &self.shared;
        let room = sh.voice.here().filter(|_| self.server_has_soundboard())?;
        let held = sh.soundboard.lock();
        let workspace = *held.rooms.get(&room)?;
        let sounds = match held.here == Some(workspace) {
            true => held.known.clone(),
            false => KnownSounds::Loading,
        };
        Some(CallSounds {
            workspace,
            sounds,
            wait: held.wait(room),
        })
    }

    /// Ask for the call's sounds again, after [`KnownSounds::Failed`].
    pub fn fetch_call_sounds(&self) {
        let sh = &self.shared;
        let mut held = sh.soundboard.lock();
        if held.known == KnownSounds::Failed {
            held.known = KnownSounds::Loading;
        }
        drop(held);
        let _ = sh.events.send(ClientEvent::CallSoundsChanged);
        look_again(sh, None);
    }

    /// How sounds in calls play on this device.
    pub fn soundboard_prefs(&self) -> SoundboardPrefs {
        chosen(&self.shared)
    }

    /// Change that as `change` does: kept on this device, and at once in a call that is up
    /// (a new volume from the next sound on). [`ClientEvent::SoundboardPrefsChanged`]
    /// follows.
    pub fn change_soundboard_prefs(&self, change: impl FnOnce(&mut SoundboardPrefs)) -> Result<()> {
        let sh = &self.shared;
        let mut prefs = chosen(sh);
        change(&mut prefs);
        let json =
            serde_json::to_string(&prefs).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        sh.soundboard.lock().prefs = Some(prefs);
        // Whether or not it could be kept, it holds until you quit.
        let kept = sh.cache.queue_pref(KEY, &json);
        // A call that is up follows it when it hears this.
        let _ = sh.events.send(ClientEvent::SoundboardPrefsChanged);
        kept
    }

    /// Hear the sounds `user` plays, or not. As [`Self::change_soundboard_prefs`].
    pub fn hear_sounds_of(&self, user: UserId, hear: bool) -> Result<()> {
        self.change_soundboard_prefs(|prefs| {
            if hear {
                prefs.muted.remove(&user);
            } else {
                prefs.muted.insert(user);
            }
        })
    }

    /// `workspace`'s sounds now. [`ClientEvent::SoundsChanged`] says when to ask again.
    pub async fn sounds(&self, workspace: WorkspaceId) -> Result<SoundList> {
        Ok(Arc::new(self.shared.api.sounds(workspace).await?))
    }

    /// Whether sounds can be played in `workspace`'s voice rooms.
    pub fn soundboard_is_on(&self, workspace: WorkspaceId) -> bool {
        self.shared.soundboard.lock().on.contains(&workspace)
    }

    /// Turn the soundboard on or off for everyone in `workspace`: whoever manages it.
    pub async fn set_soundboard(&self, workspace: WorkspaceId, enabled: bool) -> Result<()> {
        let req = SetSoundboardRequest { enabled };
        self.shared.api.set_soundboard(workspace, req).await?;
        self.refresh_workspaces().await
    }

    /// Add `file` to `workspace`'s sounds: one mono Ogg Opus stream, no longer nor larger than
    /// a sound may be. Whoever may add emoji.
    pub async fn add_sound(
        &self,
        workspace: WorkspaceId,
        name: SoundName,
        emoji: Option<ReactionEmoji>,
        file: Vec<u8>,
    ) -> Result<SoundDto> {
        let label = EditSoundRequest { name, emoji };
        Ok(self.shared.api.add_sound(workspace, &label, file).await?)
    }

    /// Give `sound` another name and emoji: your own, or that of someone below you.
    pub async fn edit_sound(
        &self,
        sound: &SoundDto,
        name: SoundName,
        emoji: Option<ReactionEmoji>,
    ) -> Result<SoundDto> {
        let (api, label) = (&self.shared.api, EditSoundRequest { name, emoji });
        Ok(api.edit_sound(sound.workspace_id, sound.id, &label).await?)
    }

    /// Remove `sound`, for everyone and for good: the same people.
    pub async fn remove_sound(&self, sound: &SoundDto) -> Result<()> {
        Ok(self
            .shared
            .api
            .remove_sound(sound.workspace_id, sound.id)
            .await?)
    }

    /// The file of `sound`, to hear it outside a call. It isn't kept.
    pub async fn sound_file(&self, sound: SoundId) -> Result<Arc<[u8]>> {
        held_or_fetched(&self.shared, sound).await
    }

    /// Play `sound` to everyone in your call, you included: it comes back as anyone else's
    /// does.
    pub async fn play_sound(&self, sound: SoundId) -> Result<()> {
        let sh = &self.shared;
        let req = PlaySoundRequest { sound_id: sound };
        let room = sh.voice.here();
        let played = sh.api.play_sound(&req).await.map_err(ClientError::from);
        let mut held = sh.soundboard.lock();
        match &played {
            Ok(()) => held.yours = Some(Instant::now() + ONE_EVERY),
            // Your own are known, so this is the room's, or another device's of yours.
            Err(ClientError::RateLimited { retry_after_s, .. }) => {
                if let Some(room) = room {
                    held.busy_for(room, Duration::from_secs(*retry_after_s));
                }
            }
            Err(_) => return played,
        }
        drop(held);
        let _ = sh.events.send(ClientEvent::CallSoundsChanged);
        played
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_play_in_full_until_you_say_otherwise_whatever_was_stored() {
        for stored in [None, Some(""), Some("{}"), Some("[1]")] {
            assert_eq!(SoundboardPrefs::parse(stored), SoundboardPrefs::default());
        }
        let quieter = SoundboardPrefs::parse(Some(r#"{"volume":50,"later":1}"#));
        assert!(quieter.on && quieter.gain() == 0.25);
        let over = SoundboardPrefs::parse(Some(r#"{"volume":255}"#));
        assert_eq!(over.gain(), 1.0, "only ever down");
    }

    #[test]
    fn whom_you_muted_is_kept() {
        let ada = UserId::new();
        let mut prefs = SoundboardPrefs::default();
        prefs.muted.insert(ada);
        let kept = serde_json::to_string(&prefs).unwrap_or_default();
        assert_eq!(SoundboardPrefs::parse(Some(&kept)), prefs);
    }
}
