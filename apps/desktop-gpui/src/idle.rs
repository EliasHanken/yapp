//! Going idle on its own: after a while with no keyboard or mouse input, this device
//! tells the server it's idle, and others see you as idle (if you chose Online and every
//! device of yours is idle). On macOS and Windows input anywhere counts, so someone playing a
//! game isn't idle; on Linux, for now, only input in this app does.

use std::time::{Duration, Instant};

use gpui::Context;

use crate::shell::Shell;

/// How long without input before this device counts as idle.
pub const IDLE_AFTER: Duration = Duration::from_secs(10 * 60);

/// How often to look.
pub const CHECK_EVERY: Duration = Duration::from_secs(20);

/// How often to look while idle with a game's seat given up: whoever comes back to the game waits
/// for this, as the seat is taken again then.
const CHECK_IDLE_EVERY: Duration = Duration::from_secs(2);

/// Watches for input and decides when this device goes idle or comes back.
pub struct IdleWatch {
    last_input: Instant,
    idle: bool,
}

impl IdleWatch {
    pub fn new(now: Instant) -> Self {
        IdleWatch {
            last_input: now,
            idle: false,
        }
    }

    /// How long until the next look. `seat_waits`: a game's seat is taken again on coming back.
    fn next_look(&self, seat_waits: bool) -> Duration {
        match self.idle && seat_waits {
            true => CHECK_IDLE_EVERY,
            false => CHECK_EVERY,
        }
    }

    /// Input in the app.
    pub fn touch(&mut self, now: Instant) {
        self.last_input = now;
    }

    /// Look again: the new state if it changed. `system` is the time since input
    /// anywhere, where the OS tells us; input in the app counts as well.
    pub fn check(&mut self, now: Instant, system: Option<Duration>) -> Option<bool> {
        let in_app = now.saturating_duration_since(self.last_input);
        let idle_for = system.map_or(in_app, |anywhere| anywhere.min(in_app));
        let idle = idle_for >= IDLE_AFTER;
        (idle != self.idle).then(|| {
            self.idle = idle;
            idle
        })
    }
}

impl Shell {
    /// Look now and then whether this device went idle or came back, and tell
    /// the server when it changes (the client re-sends it after reconnecting).
    pub(crate) fn watch_idle(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut wait = CHECK_EVERY;
            loop {
                cx.background_executor().timer(wait).await;
                let alive = this.update(cx, |shell, _| {
                    // Without a window nobody at this computer is looking at the app.
                    let anywhere = crate::HAS_DEVICES.then(system_idle).flatten();
                    let changed = shell.idle.check(Instant::now(), anywhere);
                    let next = shell.idle.next_look(shell.client.seat_goes_while_away());
                    let Some(idle) = changed else {
                        return next;
                    };
                    let client = shell.client.clone();
                    shell.rt.spawn(async move {
                        if let Err(e) = client.set_idle(idle).await {
                            log::debug!("telling the server this device is idle={idle}: {e}");
                        }
                    });
                    next
                });
                match alive {
                    Ok(next) => wait = next,
                    Err(_) => return,
                }
            }
        })
        .detach();
    }
}

/// Time since the last keyboard or mouse input anywhere on this computer.
#[cfg(target_os = "macos")]
pub fn system_idle() -> Option<Duration> {
    use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
    // kCGAnyInputEventType: any kind of input.
    let any_input = CGEventType(u32::MAX);
    let seconds = CGEventSource::seconds_since_last_event_type(
        CGEventSourceStateID::CombinedSessionState,
        any_input,
    );
    (seconds.is_finite() && seconds >= 0.0).then(|| Duration::from_secs_f64(seconds))
}

/// Time since the last keyboard or mouse input anywhere in this Windows session. Game
/// controllers don't count as input here, so someone playing with only a controller still
/// goes idle.
#[cfg(windows)]
#[allow(unsafe_code)] // Two Win32 calls; each block says why it is sound.
pub fn system_idle() -> Option<Duration> {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

    let mut last = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `last` is ours to write for the length of the call, and says its own size.
    if !unsafe { GetLastInputInfo(&mut last) }.as_bool() {
        return None;
    }
    // SAFETY: takes nothing and only reads the clock.
    let now = unsafe { GetTickCount() };
    Some(since_tick(last.dwTime, now))
}

/// Not known: Linux has no one way to ask. X11 and each desktop on Wayland have their own,
/// so only input in this app counts.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn system_idle() -> Option<Duration> {
    None
}

/// Time from one Windows tick count to a later one. They are milliseconds since the computer
/// started, in 32 bits, so they start over at 0 every 49.7 days; no longer time can be told.
/// The last input can be stamped a little after `now` (a program that sends input picks the
/// time itself): up to [`TICKS_AHEAD`] that is input just now, not 49 days ago.
#[cfg(any(windows, test))]
fn since_tick(last_input: u32, now: u32) -> Duration {
    if last_input.wrapping_sub(now) <= TICKS_AHEAD {
        return Duration::ZERO;
    }
    Duration::from_millis(now.wrapping_sub(last_input).into())
}

/// How far ahead of the clock an input's tick may be, in milliseconds.
#[cfg(any(windows, test))]
const TICKS_AHEAD: u32 = 60_000;

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_secs(60);

    #[test]
    fn goes_idle_after_a_while_without_input_and_back_on_input() {
        let start = Instant::now();
        let mut w = IdleWatch::new(start);
        assert_eq!(w.check(start + 9 * MIN, None), None, "not yet");
        assert_eq!(w.next_look(true), CHECK_EVERY);
        assert_eq!(w.check(start + 10 * MIN, None), Some(true));
        assert_eq!(w.check(start + 11 * MIN, None), None, "already idle");
        assert_eq!(w.next_look(true), CHECK_IDLE_EVERY, "a game waits");
        assert_eq!(w.next_look(false), CHECK_EVERY, "nothing does");
        w.touch(start + 12 * MIN);
        assert_eq!(w.check(start + 12 * MIN, None), Some(false));
    }

    #[test]
    fn input_anywhere_or_in_the_app_counts() {
        let start = Instant::now();
        let mut w = IdleWatch::new(start);
        let later = start + 30 * MIN;
        assert_eq!(w.check(later, Some(MIN)), None, "busy in another app");
        assert_eq!(
            w.check(later, Some(20 * MIN)),
            Some(true),
            "away from the computer"
        );
        w.touch(later);
        assert_eq!(
            w.check(later, Some(20 * MIN)),
            Some(false),
            "input in the app counts even if the OS lags"
        );
    }
    #[test]
    fn windows_ticks_count_on_past_their_wrap() {
        let ms = Duration::from_millis;
        assert_eq!(since_tick(1_000, 601_000), 10 * MIN, "long before the wrap");
        assert_eq!(since_tick(u32::MAX - 500, u32::MAX), ms(500), "just before");
        assert_eq!(since_tick(u32::MAX, 0), ms(1), "at the wrap");
        assert_eq!(since_tick(u32::MAX - 999, 599_000), 10 * MIN, "after it");
    }

    #[test]
    fn a_windows_tick_from_just_ahead_is_input_now() {
        assert_eq!(since_tick(5_016, 5_000), Duration::ZERO);
        assert_eq!(
            since_tick(10, u32::MAX - 5),
            Duration::ZERO,
            "over the wrap"
        );
        assert_eq!(since_tick(7, 7), Duration::ZERO);
    }

    #[test]
    fn weeks_away_on_windows_are_still_away() {
        let days = |n: u32| n * 24 * 60 * 60 * 1000;
        assert_eq!(
            since_tick(days(10), days(40)),
            Duration::from_millis(days(30).into())
        );
        assert_eq!(
            since_tick(days(40), days(20)),
            Duration::from_millis((u32::MAX - days(20) + 1).into()),
            "over the wrap"
        );
    }
}
