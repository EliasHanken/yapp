//! Asking for your camera, and taking that back. Between your press and an open camera
//! there may be the system's question, our server, a slow device and a call that ends. So
//! each press is an ask of its own, noted at the press, and off takes it back at once:
//! not when the driver gets round to it. Whatever comes of the ask later is looked at
//! again before each step ([`is_wanted`]), and opens nothing once it was taken back.

use yapp_domain::ChannelId;

use super::{Calls, CameraSetup, YourCamera};
use crate::engine::Shared;

/// One time you asked for your camera.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CameraAsk {
    number: u64,
    /// The call it was asked for in: another one doesn't get it.
    pub(super) room: Option<ChannelId>,
    /// The camera, as you chose it then.
    pub(super) setup: CameraSetup,
}

impl Calls {
    /// You ask for your camera as `setup` says, in the call in `room`. It shows as
    /// starting from now on, unless it's on already or still turning off: the driver then
    /// says so. Returns the ask, and whether what shows changed.
    pub(super) fn ask_for_camera(
        &self,
        room: Option<ChannelId>,
        setup: CameraSetup,
    ) -> (CameraAsk, bool) {
        let mut inner = self.lock();
        let idle = matches!(inner.camera, YourCamera::Off | YourCamera::Stopped(_));
        if idle {
            inner.camera_asks += 1;
            inner.camera = YourCamera::Starting;
        }
        let ask = CameraAsk {
            number: inner.camera_asks,
            room,
            setup,
        };
        (ask, idle)
    }

    /// Take back whatever was asked until now. The driver, told next, turns off what came
    /// of it.
    pub(crate) fn take_back_camera(&self) {
        self.lock().camera_asks += 1;
    }

    /// Nothing came of an ask: what shows as starting is `now`. Returns whether it changed.
    pub(super) fn settle_camera_ask(&self, now: YourCamera) -> bool {
        let mut inner = self.lock();
        let starting = inner.camera == YourCamera::Starting;
        if starting {
            inner.camera = now;
        }
        starting
    }
}

/// Whether your camera may still come on for `ask`: you didn't take it back, you're
/// still in the call you asked in, and you aren't signing out.
pub(super) fn is_wanted(sh: &Shared, ask: &CameraAsk) -> bool {
    sh.calls.lock().camera_asks == ask.number
        && sh.voice.here() == ask.room
        && !sh.calls_end.is_cancelled()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::call::CameraStop;

    fn ask(calls: &Calls) -> CameraAsk {
        calls.ask_for_camera(None, CameraSetup::default()).0
    }

    /// Whether `ask` stands, by the count alone.
    fn stands(calls: &Calls, ask: &CameraAsk) -> bool {
        calls.lock().camera_asks == ask.number
    }

    #[test]
    fn whats_taken_back_stays_so_and_the_next_ask_stands() {
        let calls = Calls::default();
        let first = ask(&calls);
        assert!(stands(&calls, &first));
        assert_eq!(calls.lock().camera, YourCamera::Starting, "at once");
        let again = ask(&calls);
        assert!(stands(&calls, &first) && stands(&calls, &again), "one ask");

        calls.take_back_camera();
        assert!(!stands(&calls, &first) && !stands(&calls, &again));
        let next = ask(&calls);
        assert!(stands(&calls, &next) && !stands(&calls, &first));
    }

    #[test]
    fn an_ask_that_came_to_nothing_changes_only_what_it_showed() {
        let calls = Calls::default();
        ask(&calls);
        assert!(calls.settle_camera_ask(YourCamera::Off));
        assert_eq!(calls.lock().camera, YourCamera::Off);

        let stopped = YourCamera::Stopped(CameraStop::Denied);
        for shown in [YourCamera::On, YourCamera::Stopping, stopped] {
            calls.set_camera(shown.clone());
            assert!(!calls.settle_camera_ask(YourCamera::Off));
            assert_eq!(calls.lock().camera, shown);
        }
    }
}
