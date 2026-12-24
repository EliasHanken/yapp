//! You leave a call by yourself once you're alone in it, so a forgotten call doesn't keep
//! your microphone open for hours. When the others have left, that's after two minutes;
//! when you came first and nobody has come yet, after ten, so there's time to wait for
//! friends. For the last half minute the app says so and offers to stay
//! ([`ClientHandle::leaving_alone`], [`ClientHandle::stay_alone`]).
//!
//! Who is there is what the server says: anyone else with a seat in the room. Someone
//! whose connection drops keeps their seat a while, so they haven't left. You on another
//! device are still you, and a bot can't have a seat. While your own connection is down
//! nobody can tell, nor in the moment after a restart of the server when others may still be
//! on their way back, so the clock stands still, and you always get the whole half minute
//! once it runs again.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;
use yapp_domain::ChannelId;

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::ClientError;
use crate::voice::{self, voice_changed};

/// The preference that keeps the choice, per device like the rest of voice.
const PREF: &str = "voice.leave_when_alone";
const ON: &str = "on";
const OFF: &str = "off";

/// Later than this past its time, the clock can't have been watched: the computer slept
/// with the last half minute running, and nobody could read it.
const ASLEEP: Duration = Duration::from_secs(5);

/// How long you stay in a call alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AloneTimes {
    /// Once the others have left.
    pub others_left: Duration,
    /// When you came first and nobody has come.
    pub nobody_came: Duration,
    /// The last part of either, when you're told.
    pub told_for: Duration,
}

impl Default for AloneTimes {
    fn default() -> Self {
        AloneTimes {
            others_left: Duration::from_secs(2 * 60),
            nobody_came: Duration::from_secs(10 * 60),
            told_for: Duration::from_secs(30),
        }
    }
}

/// Why you were alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AloneBecause {
    OthersLeft,
    NobodyCame,
}

/// The call you left by yourself, as you were alone in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeftAlone {
    pub channel: ChannelId,
    pub because: AloneBecause,
}

/// The clock, and what came of it.
#[derive(Debug, Default)]
pub(crate) struct Alone(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    watch: Watch,
    left: Option<LeftAlone>,
}

impl Alone {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Your time alone in the call this device is in.
#[derive(Debug, Default)]
struct Watch {
    room: Option<ChannelId>,
    /// Someone else has been here since you came.
    had_company: bool,
    /// You chose to stay, until someone has come and gone again.
    stays: bool,
    /// Running while you're alone.
    clock: Option<Clock>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Clock {
    /// `left` until you're told, from `since` on; standing still without one.
    Quiet {
        left: Duration,
        since: Option<Instant>,
    },
    /// You're told, and leave then.
    Told { until: Instant },
}

impl Watch {
    /// Look at `now`: this device is in `room`, with `company` or not (`None`: nobody can
    /// tell). Says why once you're to leave.
    fn look(
        &mut self,
        room: Option<ChannelId>,
        company: Option<bool>,
        on: bool,
        times: &AloneTimes,
        now: Instant,
    ) -> Option<AloneBecause> {
        if self.room != room {
            *self = Watch {
                room,
                ..Watch::default()
            };
        }
        if company == Some(true) {
            self.had_company = true;
            self.stays = false;
        }
        if room.is_none() || company == Some(true) || self.stays || !on {
            self.clock = None;
            return None;
        }
        if company.is_none() {
            self.stand_still(now);
            return None;
        }
        self.run(times, now)
    }

    fn run(&mut self, times: &AloneTimes, now: Instant) -> Option<AloneBecause> {
        let (because, after) = match self.had_company {
            true => (AloneBecause::OthersLeft, times.others_left),
            false => (AloneBecause::NobodyCame, times.nobody_came),
        };
        let told = Clock::Told {
            until: now + times.told_for,
        };
        let clock = self.clock.unwrap_or(Clock::Quiet {
            left: after.saturating_sub(times.told_for),
            since: None,
        });
        self.clock = Some(match clock {
            Clock::Quiet { left, since } => {
                let since = since.unwrap_or(now);
                match now.saturating_duration_since(since) >= left {
                    true => told,
                    false => Clock::Quiet {
                        left,
                        since: Some(since),
                    },
                }
            }
            Clock::Told { until } if now >= until + ASLEEP => told,
            Clock::Told { until } if now >= until => {
                *self = Watch::default();
                return Some(because);
            }
            told => told,
        });
        None
    }

    /// Nobody can tell whether you're alone: what has run counts, and being told starts
    /// over, as the app says other things meanwhile.
    fn stand_still(&mut self, now: Instant) {
        let left = match self.clock {
            None => return,
            Some(Clock::Quiet { left, since }) => {
                let ran = since.map_or(Duration::ZERO, |s| now.saturating_duration_since(s));
                left.saturating_sub(ran)
            }
            Some(Clock::Told { .. }) => Duration::ZERO,
        };
        self.clock = Some(Clock::Quiet { left, since: None });
    }

    /// When to look again, if nothing changes before.
    fn next(&self) -> Option<Instant> {
        match self.clock? {
            Clock::Quiet { left, since } => Some(since? + left),
            Clock::Told { until } => Some(until),
        }
    }

    fn told_until(&self) -> Option<Instant> {
        match self.clock? {
            Clock::Quiet { .. } => None,
            Clock::Told { until } => Some(until),
        }
    }
}

impl ClientHandle {
    /// Whether you leave a call by yourself once you're alone in it (on until you change
    /// it).
    pub fn leaves_when_alone(&self) -> bool {
        chosen(&self.shared)
    }

    /// Kept on this device. Turned on in a call you're alone in, your time starts then.
    pub async fn set_leaves_when_alone(&self, on: bool) -> Result<(), ClientError> {
        let value = if on { ON } else { OFF };
        self.shared.cache.set_pref(PREF, value).await?;
        // The clock hears it too.
        voice_changed(&self.shared);
        Ok(())
    }

    /// How long until you leave the call you're alone in, while it's to be said: for the
    /// last half minute. [`ClientEvent::VoiceChanged`] says when that begins and ends.
    pub fn leaving_alone(&self) -> Option<Duration> {
        let until = self.shared.alone.lock().watch.told_until()?;
        Some(until.saturating_duration_since(now()))
    }

    /// Stay in the call you're alone in, until someone has come and gone again.
    pub fn stay_alone(&self) {
        {
            let watch = &mut self.shared.alone.lock().watch;
            watch.stays = watch.room.is_some();
            watch.clock = None;
        }
        voice_changed(&self.shared);
    }

    /// The call you left by yourself, until you've seen that
    /// ([`Self::seen_left_alone`]) or are in a call again.
    pub fn left_alone(&self) -> Option<LeftAlone> {
        self.shared.alone.lock().left
    }

    /// You've seen that you left ([`Self::left_alone`]).
    pub fn seen_left_alone(&self) {
        self.shared.alone.lock().left = None;
        voice_changed(&self.shared);
    }

    /// Pretend you're alone and leave this soon, or not, for an app's tests with an
    /// offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_leaving_alone(&self, within: Option<Duration>) {
        let watch = &mut self.shared.alone.lock().watch;
        watch.clock = within.map(|d| Clock::Told { until: now() + d });
    }

    /// Pretend you left by yourself: out of the call, and it's to be said.
    #[cfg(feature = "testing")]
    pub fn pretend_left_alone(&self, left: LeftAlone) {
        self.shared.voice.leave_here(self.shared.user.id);
        let mut alone = self.shared.alone.lock();
        alone.watch = Watch::default();
        alone.left = Some(left);
    }
}

/// Your choice, as kept on this device: on unless turned off, whatever else a newer app
/// may have written.
fn chosen(sh: &Shared) -> bool {
    sh.cache.pref(PREF).ok().flatten().as_deref() != Some(OFF)
}

/// The clock, which a test may hold.
fn now() -> Instant {
    tokio::time::Instant::now().into_std()
}

/// Watch the call this device is in, for as long as the client runs. `events` were
/// subscribed to before anything could happen.
pub(crate) async fn run(sh: Arc<Shared>, times: AloneTimes, events: Receiver<ClientEvent>) {
    // Closing the app waits for neither the clock nor a slow server being told: the call
    // ends with the app.
    tokio::select! {
        () = watch(&sh, times, events) => {}
        () = sh.cancel.cancelled() => {}
    }
}

async fn watch(sh: &Shared, times: AloneTimes, mut events: Receiver<ClientEvent>) {
    loop {
        let next = look(sh, &times);
        if let Err(left) = next {
            tracing::info!(because = ?left.because, "alone in the call, so leaving it");
            // As with any leave, the call is over here even if the server can't be told.
            if let Err(e) = voice::leave(sh).await {
                tracing::warn!(error = %e, "telling the server that you left failed");
            }
            continue;
        }
        let due = async {
            match next {
                Ok(Some(at)) => tokio::time::sleep_until(at.into()).await,
                _ => std::future::pending().await,
            }
        };
        tokio::select! {
            () = due => {}
            on = something_changed(&mut events) => if !on { return },
        }
    }
}

/// Look at the call now: when to look again, or the call to leave, which is then noted.
fn look(sh: &Shared, times: &AloneTimes) -> Result<Option<Instant>, LeftAlone> {
    let on = chosen(sh);
    let mut alone = sh.alone.lock();
    let (room, company) = sh.voice.company(sh.user.id);
    if room.is_some() {
        alone.left = None;
    }
    let before = alone.watch.told_until();
    let leave = alone.watch.look(room, company, on, times, now());
    if let (Some(channel), Some(because)) = (room, leave) {
        let left = LeftAlone { channel, because };
        alone.left = Some(left);
        return Err(left);
    }
    let (told, next) = (alone.watch.told_until(), alone.watch.next());
    drop(alone);
    if told != before {
        voice_changed(sh);
    }
    Ok(next)
}

/// Wait until who is in voice, the connection or the setting may have changed; false if
/// no event can come any more. That isn't how a client ends: whoever watches keeps its
/// events open.
async fn something_changed(events: &mut Receiver<ClientEvent>) -> bool {
    loop {
        match events.recv().await {
            Ok(ClientEvent::VoiceChanged | ClientEvent::Connection(_))
            | Err(RecvError::Lagged(_)) => return true,
            Ok(_) => {}
            Err(RecvError::Closed) => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    /// A watch looked at each second, as a running app would at least when it matters.
    struct Call {
        watch: Watch,
        room: Option<ChannelId>,
        now: Instant,
        on: bool,
    }

    impl Call {
        fn joined() -> Call {
            Call {
                watch: Watch::default(),
                room: Some(ChannelId::new()),
                now: Instant::now(),
                on: true,
            }
        }

        fn look(&mut self, company: Option<bool>) -> Option<AloneBecause> {
            let times = AloneTimes::default();
            (self.watch).look(self.room, company, self.on, &times, self.now)
        }

        /// `seconds` go by with `company`: after how many you left, and why.
        fn go_by(&mut self, seconds: u32, company: Option<bool>) -> Option<(u32, AloneBecause)> {
            assert_eq!(self.look(company), None);
            for second in 1..=seconds {
                self.now += SECOND;
                if let Some(why) = self.look(company) {
                    return Some((second, why));
                }
            }
            None
        }

        /// The seconds you're told you still have.
        fn told(&self) -> Option<u64> {
            let until = self.watch.told_until()?;
            Some(until.duration_since(self.now).as_secs())
        }
    }

    const NOBODY: Option<bool> = Some(false);
    const SOMEBODY: Option<bool> = Some(true);
    const CANT_TELL: Option<bool> = None;

    #[test]
    fn two_minutes_after_the_others_left_you_leave() {
        let mut call = Call::joined();
        assert_eq!(call.go_by(3_600, SOMEBODY), None);
        let left = call.go_by(600, NOBODY);
        assert_eq!(left, Some((120, AloneBecause::OthersLeft)));
    }

    #[test]
    fn when_nobody_came_it_takes_ten() {
        let left = Call::joined().go_by(3_600, NOBODY);
        assert_eq!(left, Some((600, AloneBecause::NobodyCame)));
    }

    #[test]
    fn youre_told_for_the_last_half_minute() {
        let mut call = Call::joined();
        call.go_by(1, SOMEBODY);
        assert_eq!(call.go_by(89, NOBODY), None);
        assert_eq!(call.told(), None);
        assert_eq!(call.go_by(1, NOBODY), None);
        assert_eq!(call.told(), Some(30));
        assert_eq!(call.go_by(29, NOBODY), None);
        assert_eq!(call.told(), Some(1));
    }

    #[test]
    fn anyone_coming_stops_it_even_in_the_last_second() {
        let mut call = Call::joined();
        assert_eq!(call.go_by(599, NOBODY), None);
        assert_eq!(call.told(), Some(1));
        call.now += SECOND;
        assert_eq!(call.look(SOMEBODY), None, "just as the time was up");
        assert_eq!(call.told(), None);
        // They've been there now, and their time is a whole one.
        let left = call.go_by(600, NOBODY);
        assert_eq!(left, Some((120, AloneBecause::OthersLeft)));
    }

    #[test]
    fn staying_holds_until_someone_has_come_and_gone() {
        let mut call = Call::joined();
        call.go_by(580, NOBODY);
        call.watch.stays = true;
        call.watch.clock = None;
        assert_eq!(call.go_by(36_000, NOBODY), None);
        assert_eq!(call.go_by(60, CANT_TELL), None);
        assert_eq!(call.go_by(3_600, NOBODY), None, "a drop changes nothing");
        assert_eq!(call.go_by(10, SOMEBODY), None);
        let left = call.go_by(600, NOBODY);
        assert_eq!(left, Some((120, AloneBecause::OthersLeft)));
    }

    #[test]
    fn while_you_cant_tell_the_clock_stands_still() {
        let mut call = Call::joined();
        assert_eq!(call.go_by(300, NOBODY), None);
        assert_eq!(call.go_by(3_600, CANT_TELL), None);
        assert_eq!(call.watch.next(), None, "nothing to wake up for");
        let left = call.go_by(600, NOBODY);
        assert_eq!(left, Some((300, AloneBecause::NobodyCame)));
    }

    #[test]
    fn back_in_the_last_half_minute_you_get_a_whole_one() {
        let mut call = Call::joined();
        assert_eq!(call.go_by(598, NOBODY), None);
        assert_eq!(call.go_by(60, CANT_TELL), None);
        assert_eq!(call.told(), None, "the app says other things meanwhile");
        assert_eq!(call.look(NOBODY), None);
        assert_eq!(call.told(), Some(30));
        assert_eq!(call.go_by(60, NOBODY), Some((30, AloneBecause::NobodyCame)));
    }

    /// They went while you were away: their two minutes start when you hear of it.
    #[test]
    fn others_gone_while_you_were_away_count_from_when_youre_back() {
        let mut call = Call::joined();
        call.go_by(60, SOMEBODY);
        call.go_by(600, CANT_TELL);
        let left = call.go_by(600, NOBODY);
        assert_eq!(left, Some((120, AloneBecause::OthersLeft)));
    }

    /// Some computers count their sleep. Nobody read the line then.
    #[test]
    fn after_a_sleep_youre_told_first() {
        let mut call = Call::joined();
        call.go_by(60, NOBODY);
        call.now += Duration::from_secs(8 * 3_600);
        assert_eq!(call.look(NOBODY), None);
        assert_eq!(call.told(), Some(30));
        call.go_by(20, NOBODY);
        call.now += Duration::from_secs(8 * 3_600);
        assert_eq!(call.look(NOBODY), None);
        assert_eq!(call.told(), Some(30));
        assert!(call.go_by(30, NOBODY).is_some());
    }

    #[test]
    fn turned_off_you_stay_and_turned_on_your_time_starts() {
        let mut call = Call::joined();
        call.go_by(580, NOBODY);
        call.on = false;
        assert_eq!(call.go_by(36_000, NOBODY), None);
        assert_eq!(call.told(), None);
        call.on = true;
        let left = call.go_by(3_600, NOBODY);
        assert_eq!(left, Some((600, AloneBecause::NobodyCame)));
    }

    #[test]
    fn another_room_is_another_wait() {
        let mut call = Call::joined();
        call.go_by(60, SOMEBODY);
        call.go_by(100, NOBODY);
        call.room = Some(ChannelId::new());
        let left = call.go_by(3_600, NOBODY);
        assert_eq!(left, Some((600, AloneBecause::NobodyCame)));
        call.room = None;
        assert_eq!(call.go_by(3_600, NOBODY), None, "in no call");
        assert_eq!(call.watch.next(), None);
    }

    #[test]
    fn it_wakes_only_when_it_has_something_to_do() {
        let mut call = Call::joined();
        let came = call.now;
        call.look(NOBODY);
        let told = came + Duration::from_secs(570);
        assert_eq!(call.watch.next(), Some(told));
        call.now = told;
        call.look(NOBODY);
        assert_eq!(call.watch.next(), Some(told + Duration::from_secs(30)));
        call.look(SOMEBODY);
        assert_eq!(call.watch.next(), None);
    }
}
