//! A profile's extras from the client (`profile_extras.v1`): your status sentence,
//! local time and colour, and others'.
//!
//! Someone's sentence comes with their presence, live ([`ClientHandle::status_text_of`]);
//! their local time, here since and colour come with their profile
//! ([`ClientHandle::profile`]: `utc_offset_minutes`, `here_since`, `colour`). Sharing your
//! local time sends this device's offset from UTC, and again whenever it changes (summer
//! time, travel), checked once a minute while connected.

use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use time::{OffsetDateTime, UtcOffset};
use yapp_domain::{ProfileColour, StatusText, UserId, UtcOffsetMinutes};
use yapp_protocol::http::{ErrorCode, ProfileDto, UpdateProfileRequest};
use yapp_protocol::profile::StatusTextDto;

#[cfg(feature = "testing")]
use yapp_domain::{Presence, Status};
#[cfg(feature = "testing")]
use yapp_protocol::gateway::PresenceEntry;

use crate::api::ApiError;
use crate::cache::Cache;
use crate::client::{ClientEvent, ClientHandle, ConnectionState};
use crate::engine::Shared;
use crate::error::{ClientError, Result};

/// How often this device's UTC offset is compared with the one sent.
const LOCAL_TIME_CHECK: Duration = Duration::from_secs(60);

/// What this device knows of your own extras.
#[derive(Default)]
pub(crate) struct Mine {
    inner: Mutex<MineState>,
}

#[derive(Default)]
struct MineState {
    /// You share your local time, with this offset, as the server last said.
    shared_offset: Option<UtcOffsetMinutes>,
    /// Your colour, as the server last said.
    colour: Option<ProfileColour>,
    /// When your profile kept here was asked for, unless you changed since.
    asked: Option<Instant>,
    /// An offset tests pretend this device has.
    pretend: Option<UtcOffsetMinutes>,
}

impl Mine {
    /// Your colour as last seen, so your name has it from the first frame.
    pub(crate) fn restored(cache: &Cache, me: UserId) -> Mine {
        let mine = Mine::default();
        match cache.remembered_profile(me, me) {
            Ok(profile) => mine.lock().colour = profile.and_then(|p| p.colour),
            Err(e) => tracing::warn!(error = %e, "reading your colour failed"),
        }
        mine
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MineState> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn shared_offset(&self) -> Option<UtcOffsetMinutes> {
        self.lock().shared_offset
    }

    /// You changed, perhaps on another device: your profile kept here is from before.
    pub(crate) fn changed(&self) {
        self.lock().asked = None;
    }

    /// This device's offset from UTC now.
    fn device_offset(&self) -> UtcOffsetMinutes {
        self.lock().pretend.unwrap_or_else(device_utc_offset)
    }

    /// Forget what the server said (it doesn't have the feature).
    fn forget(&self) {
        let mut mine = self.lock();
        mine.shared_offset = None;
        mine.colour = None;
    }
}

/// This device's offset from UTC now, from the OS's time zone, to the nearest valid one.
pub fn device_utc_offset() -> UtcOffsetMinutes {
    UtcOffsetMinutes::nearest(jiff::Zoned::now().offset().seconds() / 60)
}

/// What a clock `utc_offset_minutes` from UTC shows at `now`: someone's local time from
/// the offset on their profile (format its hour and minute).
pub fn local_time_for(utc_offset_minutes: i16, now: OffsetDateTime) -> OffsetDateTime {
    let offset =
        UtcOffset::from_whole_seconds(i32::from(utc_offset_minutes) * 60).unwrap_or(UtcOffset::UTC);
    now.to_offset(offset)
}

impl ClientHandle {
    /// Whether the server has status sentences, local time, here since and colours
    /// (`profile_extras.v1`), as of the last connection: offer them only then.
    pub fn server_has_profile_extras(&self) -> bool {
        self.shared.server_profile_extras.load(Ordering::Relaxed)
    }

    /// Whether your profile as remembered is what the server said last, with nothing heard
    /// since that it changed: asking again would bring the same.
    pub fn your_profile_is_new(&self) -> bool {
        self.shared.extras.lock().asked.is_some()
    }

    /// Pretend the last connection said whether the server has them, for an app's tests
    /// with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_profile_extras(&self, has: bool) {
        self.shared
            .server_profile_extras
            .store(has, Ordering::Relaxed);
    }

    /// Pretend you chose `colour`, for an app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_colour(&self, colour: Option<ProfileColour>) {
        self.shared.extras.lock().colour = colour;
    }

    /// `user`'s status sentence (yours too), while it shows: they show as connected and
    /// not invisible, and its end hasn't passed. Changes arrive as
    /// [`ClientEvent::PresenceChanged`]; an end passing doesn't send one, so a view
    /// showing a sentence with `clear_at` asks again then.
    pub fn status_text_of(&self, user: UserId) -> Option<StatusTextDto> {
        let now = OffsetDateTime::now_utc();
        if user == self.shared.user.id {
            return self.shared.presence.my_sentence(now);
        }
        self.shared.presence.sentence(user, now)
    }

    /// Show `text` beside your name until `clear_at` (or until you change it). Checked
    /// here first. Needs a connection to a server with the feature.
    pub async fn set_status_text(
        &self,
        text: &str,
        clear_at: Option<OffsetDateTime>,
    ) -> Result<ProfileDto> {
        let text =
            StatusText::parse(text).map_err(|e| ClientError::InvalidProfile(e.to_string()))?;
        if clear_at.is_some_and(|at| at <= OffsetDateTime::now_utc()) {
            return Err(ClientError::InvalidProfile(
                "a status's end must be in the future".into(),
            ));
        }
        self.update_extras(UpdateProfileRequest {
            status_text: Some(Some(text.as_str().to_owned())),
            status_clear_at: Some(clear_at),
            ..Default::default()
        })
        .await
    }

    /// Stop showing a status sentence.
    pub async fn clear_status_text(&self) -> Result<ProfileDto> {
        self.update_extras(UpdateProfileRequest {
            status_text: Some(None),
            ..Default::default()
        })
        .await
    }

    /// Whether you share your local time, as the server last said.
    pub fn local_time_on(&self) -> bool {
        self.shared.extras.shared_offset().is_some()
    }

    /// Share your local time (this device's offset from UTC, kept up to date while
    /// connected) with the people who see your profile, or stop and have the server
    /// forget it.
    pub async fn set_local_time(&self, on: bool) -> Result<ProfileDto> {
        let offset = on.then(|| self.shared.extras.device_offset().minutes());
        self.update_extras(UpdateProfileRequest {
            local_time: Some(on),
            utc_offset_minutes: offset,
            ..Default::default()
        })
        .await
    }

    /// Your colour, as the server last said (`None`: the app picks one from your id).
    pub fn my_colour(&self) -> Option<ProfileColour> {
        self.shared.extras.lock().colour
    }

    /// Choose your colour, or `None` for the one the app picks from your id.
    pub async fn set_colour(&self, colour: Option<ProfileColour>) -> Result<ProfileDto> {
        if colour == Some(ProfileColour::Unknown) {
            return Err(ClientError::InvalidProfile(
                "that colour isn't one of the eight".into(),
            ));
        }
        self.update_extras(UpdateProfileRequest {
            colour: Some(colour),
            ..Default::default()
        })
        .await
    }

    async fn update_extras(&self, req: UpdateProfileRequest) -> Result<ProfileDto> {
        if !self.server_has_profile_extras() {
            return Err(ClientError::ServerOutdated);
        }
        let asked = Instant::now();
        let profile = self.shared.api.update_profile(&req).await?;
        remember_mine(&self.shared, &profile, asked).await;
        Ok(profile)
    }

    /// Pretend you're shown as `presence` with `sentence`, as the server would have said.
    #[cfg(feature = "testing")]
    pub fn pretend_my_status(&self, presence: Presence, sentence: Option<StatusTextDto>) {
        self.shared.presence.set_mine(presence);
        self.shared.presence.set_my_sentence(sentence);
    }

    /// Pretend `user` is shown as `status` with `sentence`, as the server would have said.
    #[cfg(feature = "testing")]
    pub fn pretend_shown(&self, user: UserId, status: Status, sentence: Option<StatusTextDto>) {
        self.shared.presence.update(PresenceEntry {
            user_id: user,
            status,
            status_text: sentence,
        });
    }

    /// Pretend this device's clock is `minutes` from UTC (`None`: the real one again),
    /// as travelling or summer time would.
    #[cfg(feature = "testing")]
    pub fn pretend_utc_offset(&self, minutes: Option<i16>) {
        self.shared.extras.lock().pretend = minutes.and_then(|m| UtcOffsetMinutes::new(m).ok());
    }

    /// What the minute's check does: send this device's offset if it moved while local
    /// time is shared.
    #[cfg(feature = "testing")]
    pub async fn check_local_time_now(&self) {
        check_local_time(&self.shared).await;
    }
}

/// Your own profile as the server answered when asked at `asked`: your name and picture
/// (another device may have changed them), your sentence, and whether (and with what offset)
/// you share your local time.
async fn remember_mine(sh: &Shared, profile: &ProfileDto, asked: Instant) {
    sh.keep_profile(profile, asked).await;
    let changed = sh.cache.changed_since(profile.user.id, asked);
    {
        let mut mine = sh.extras.lock();
        mine.asked = (!changed).then_some(asked);
        mine.shared_offset = profile
            .utc_offset_minutes
            .and_then(|m| UtcOffsetMinutes::new(m).ok());
        mine.colour = profile.colour;
    }
    // After it's kept: this tells the app.
    sh.learn_people([&profile.user], asked).await;
    if sh.presence.set_my_sentence(profile.status_text.clone()) {
        let _ = sh.events.send(ClientEvent::PresenceChanged);
    }
    let _ = sh.events.send(ClientEvent::UserChanged {
        user_id: profile.user.id,
    });
}

/// Connected (`ready`): learn your own extras, and send this device's offset if it moved
/// while away. A sentence changed on another device while this fetch is on its way
/// arrives as `presence.set` and may be overwritten by the older answer until the next
/// change; rare, and only on your own screen.
pub(crate) fn connected(sh: &std::sync::Arc<Shared>, has_feature: bool) {
    sh.server_profile_extras
        .store(has_feature, Ordering::Relaxed);
    // You may have changed while this device was away.
    sh.extras.changed();
    if !has_feature {
        sh.extras.forget();
        if sh.presence.set_my_sentence(None) {
            let _ = sh.events.send(ClientEvent::PresenceChanged);
        }
        return;
    }
    let sh = sh.clone();
    crate::spawning::spawn(async move {
        let asked = Instant::now();
        match sh.api.profile(sh.user.id).await {
            Ok(profile) => {
                remember_mine(&sh, &profile, asked).await;
                check_local_time(&sh).await;
            }
            Err(e) => tracing::debug!(error = %e, "fetching your profile after connecting failed"),
        }
    });
}

/// Send this device's offset if it differs from the one shared.
async fn check_local_time(sh: &Shared) {
    let Some(shared) = sh.extras.shared_offset() else {
        return;
    };
    let now = sh.extras.device_offset();
    if now == shared
        || *sh.state.borrow() != ConnectionState::Online
        || !sh.server_profile_extras.load(Ordering::Relaxed)
    {
        return;
    }
    let req = UpdateProfileRequest {
        utc_offset_minutes: Some(now.minutes()),
        ..Default::default()
    };
    let asked = Instant::now();
    match sh.api.update_profile(&req).await {
        Ok(profile) => remember_mine(sh, &profile, asked).await,
        // Turned off on another device since this one last heard: stop sending.
        Err(ApiError::Status {
            code: ErrorCode::InvalidRequest,
            ..
        }) => sh.extras.lock().shared_offset = None,
        Err(e) => tracing::debug!(error = %e, "sending a new UTC offset failed"),
    }
}

/// Check this device's offset once a minute, until the client shuts down.
pub(crate) async fn local_time_loop(sh: std::sync::Arc<Shared>) {
    let mut tick = tokio::time::interval(LOCAL_TIME_CHECK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            () = sh.cancel.cancelled() => return,
        }
        check_local_time(&sh).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn local_time_is_the_moment_at_their_offset() {
        let now = datetime!(2026-12-19 13:32:00 UTC);
        let theirs = local_time_for(60, now);
        assert_eq!((theirs.hour(), theirs.minute()), (14, 32));
        let theirs = local_time_for(-210, now);
        assert_eq!((theirs.hour(), theirs.minute()), (10, 2));
        assert_eq!(
            local_time_for(345, now).unix_timestamp(),
            now.unix_timestamp()
        );
    }

    #[test]
    fn this_devices_offset_is_a_valid_one() {
        let offset = device_utc_offset();
        assert!(UtcOffsetMinutes::new(offset.minutes()).is_ok());
    }
}
