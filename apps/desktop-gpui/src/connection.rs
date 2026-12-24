//! The connection as the shell shows it ([`Shell::connection`]), and what's fetched again
//! on coming online. The shell hears of a change as an event, but one sent before it
//! listened, or among events that were dropped, never comes: then it asks the client
//! ([`Shell::follow_connection`]). Either way a change goes through here, and once.

use gpui::Context;
use yapp_client_core::ConnectionState;

use crate::shell::Shell;

impl Shell {
    /// Take the connection as the client has it, for where its event may have been missed.
    pub(crate) fn follow_connection(&mut self, cx: &mut Context<Self>) {
        self.connection_is(self.client.connection(), cx);
    }

    /// The connection is `state` now. Nothing happens if that was known.
    pub(crate) fn connection_is(&mut self, state: ConnectionState, cx: &mut Context<Self>) {
        if state == self.connection {
            return;
        }
        self.connection = state.clone();
        if state == ConnectionState::AuthExpired {
            self.session_ended(cx);
            return;
        }
        if state == ConnectionState::Online {
            self.came_online(cx);
        }
        self.notifications_connection(&state);
        // Whether this server has requests and friends is known once connected.
        self.requests_changed(cx);
        self.friends_changed(cx);
        self.activity_changed(cx);
    }

    /// Fetch what may have changed while nothing was heard.
    fn came_online(&mut self, cx: &mut Context<Self>) {
        #[cfg(test)]
        tests::came_online(cx);
        self.crash_reports_online(cx);
        self.stickers_changed(None, cx);
        self.load_saved_ids(cx);
        self.profile_images.retry_pictures();
        self.look_banners.retry();
        // Settings opened before this knew what the server offers.
        if let Some(settings) = self.settings_panel() {
            settings.update(cx, |s, cx| s.connected(cx));
        }
        self.tell_run_panel(cx, |r, cx| r.connected(cx));
        self.look_again(cx);
        if let Some(channel) = self.channel {
            self.load_channel_widgets(channel, cx);
            self.look_again_at_links(channel);
        }
        self.channel_people_changed(cx);
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use gpui::{App, Global, TestAppContext};

    use super::*;
    use crate::form::testing::offline_client;
    use crate::shell_fixture;

    /// How often a shell did what coming online takes.
    #[derive(Default)]
    struct CameOnline(usize);

    impl Global for CameOnline {}

    pub(super) fn came_online(cx: &mut App) {
        cx.default_global::<CameOnline>().0 += 1;
    }

    fn times_online(cx: &mut App) -> usize {
        cx.default_global::<CameOnline>().0
    }

    /// The event went out before the shell was there to hear it.
    #[gpui::test]
    fn online_before_the_shell_listens_is_still_noticed(cx: &mut TestAppContext) {
        let (rt, client, _dir) = offline_client();
        client.pretend_connection(ConnectionState::Online);
        let handle = rt.handle().clone();
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Shell::new(handle, client, false, None, Rc::default(), window, cx)
        });
        cx.run_until_parked();
        let (state, times) =
            cx.update(|_, cx| (shell.read(cx).connection.clone(), times_online(cx)));
        assert_eq!((state, times), (ConnectionState::Online, 1));
    }

    /// Its event may be among those that were dropped; if it does come after all, it's no
    /// news.
    #[gpui::test]
    fn online_among_dropped_events_is_noticed_and_only_once(cx: &mut TestAppContext) {
        let mut o = shell_fixture::open(cx, vec![], vec![]);
        // Its event waits: the shell only hears it once this is over.
        let (state, times) = o.shell(|s, _, cx| {
            s.client.pretend_connection(ConnectionState::Online);
            s.on_event(None, cx);
            (s.connection.clone(), times_online(cx))
        });
        assert_eq!((state, times), (ConnectionState::Online, 1));
        let times = o.shell(|_, _, cx| times_online(cx));
        assert_eq!(times, 1, "the event itself came second");

        // Away and back is news again.
        for state in [ConnectionState::Connecting, ConnectionState::Online] {
            o.shell(|s, _, _| s.client.pretend_connection(state));
        }
        assert_eq!(o.shell(|_, _, cx| times_online(cx)), 2);
    }
}
