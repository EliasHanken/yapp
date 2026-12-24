//! When to say that a call is connecting: not in the moment most joins take, where the words
//! would only flash by, and truthfully once it lasts longer.

use std::time::Duration;

use gpui::{Context, Task};
use yapp_client_core::call::CallState;

use crate::shell::Shell;

/// How long a call may connect before anything says so.
const QUIET_FOR: Duration = Duration::from_millis(300);

/// The call connecting on this device, if one is.
#[derive(Default)]
pub(crate) enum Connecting {
    #[default]
    Not,
    /// Too short a while to speak of.
    Briefly { _until: Task<()> },
    /// Long enough to say it.
    ForLonger,
}

impl Shell {
    /// Follows the call's state. Called for whatever happens, since it's cheap, and a missed
    /// event must not leave a slow join unsaid.
    pub(crate) fn follow_connecting(&mut self, cx: &mut Context<Self>) {
        if self.client.call_state() != CallState::Connecting {
            self.connecting = Connecting::Not;
        } else if matches!(self.connecting, Connecting::Not) {
            let until = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(QUIET_FOR).await;
                let _ = this.update(cx, |this, cx| {
                    this.connecting = Connecting::ForLonger;
                    cx.notify();
                });
            });
            self.connecting = Connecting::Briefly { _until: until };
        }
    }

    /// Whether to say that the call is connecting.
    pub(crate) fn says_connecting(&self) -> bool {
        matches!(self.connecting, Connecting::ForLonger)
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use yapp_client_core::ClientEvent;

    use super::*;
    use crate::a11y_tree;
    use crate::call_controls::shell_tests::in_call;
    use crate::shell_fixture::Opened;
    use yapp_client_core::call::YourCamera;

    fn call_is(o: &mut Opened<'_>, state: CallState) {
        o.shell(|s, _, cx| {
            s.client.pretend_call_state(state);
            s.on_event(Some(ClientEvent::CallChanged), cx);
            cx.notify();
        });
    }

    fn after(o: &mut Opened<'_>, ms: u64) -> Option<String> {
        o.cx.executor().advance_clock(Duration::from_millis(ms));
        o.cx.run_until_parked();
        let tree = a11y_tree::tree(o.cx);
        let mut regions = tree.with_role("Region").into_iter();
        regions.find_map(|n| n.label.clone().filter(|l| l.starts_with("In voice")))
    }

    #[gpui::test]
    fn a_quick_join_never_says_connecting_and_a_slow_one_does(cx: &mut TestAppContext) {
        let mut o = in_call(cx, YourCamera::Off);
        let there = Some("In voice: lounge".to_owned());
        let slow = Some("In voice: lounge, Connecting…".to_owned());
        call_is(&mut o, CallState::Connecting);
        assert_eq!(after(&mut o, 0), there);
        assert_eq!(after(&mut o, 290), there);
        call_is(&mut o, CallState::Connected);
        assert_eq!(after(&mut o, 1000), there, "nothing left to say it later");

        call_is(&mut o, CallState::Connecting);
        assert_eq!(after(&mut o, 200), there, "counted from this join");
        // Other news doesn't start the wait again.
        call_is(&mut o, CallState::Connecting);
        assert_eq!(after(&mut o, 110), slow);
        call_is(&mut o, CallState::Connected);
        assert_eq!(after(&mut o, 0), there);
        // A call that was there and dropped is said at once.
        call_is(&mut o, CallState::Reconnecting);
        assert_eq!(
            after(&mut o, 0),
            Some("In voice: lounge, Reconnecting…".to_owned())
        );
    }
}
