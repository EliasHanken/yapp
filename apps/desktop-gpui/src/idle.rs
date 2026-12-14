//! Going idle on its own: after a while with no keyboard or mouse input, this device
//! tells the server it's idle, and others see you as idle (if you chose Online and every
//! device of yours is idle). On macOS input anywhere counts; elsewhere, for now, only
//! input in this app does.

use std::time::{Duration, Instant};

use gpui::Context;

use crate::shell::Shell;

/// How long without input before this device counts as idle.
pub const IDLE_AFTER: Duration = Duration::from_secs(10 * 60);

/// How often to look.
pub const CHECK_EVERY: Duration = Duration::from_secs(20);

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
    /// Look every [`CHECK_EVERY`] whether this device went idle or came back, and tell
    /// the server when it changes (the client re-sends it after reconnecting).
    pub(crate) fn watch_idle(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CHECK_EVERY).await;
                let alive = this.update(cx, |shell, _| {
                    let Some(idle) = shell.idle.check(Instant::now(), system_idle()) else {
                        return;
                    };
                    let client = shell.client.clone();
                    shell.rt.spawn(async move {
                        if let Err(e) = client.set_idle(idle).await {
                            log::debug!("telling the server this device is idle={idle}: {e}");
                        }
                    });
                });
                if alive.is_err() {
                    return;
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

#[cfg(not(target_os = "macos"))]
pub fn system_idle() -> Option<Duration> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_secs(60);

    #[test]
    fn goes_idle_after_a_while_without_input_and_back_on_input() {
        let start = Instant::now();
        let mut w = IdleWatch::new(start);
        assert_eq!(w.check(start + 9 * MIN, None), None, "not yet");
        assert_eq!(w.check(start + 10 * MIN, None), Some(true));
        assert_eq!(w.check(start + 11 * MIN, None), None, "already idle");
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
}
