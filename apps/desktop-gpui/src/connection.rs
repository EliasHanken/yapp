//! The connection as the shell shows it ([`Shell::connection`]), and what's fetched again
//! on coming online. The shell hears of a change as an event, but one sent before it
//! listened, or among events that were dropped, never comes: then it asks the client
//! ([`Shell::follow_connection`]). Either way a change goes through here, and once.

use std::time::Duration;

use gpui::{Context, Task};
use yapp_client_core::ConnectionState;
use yapp_domain::Status;

use crate::shell::Shell;

/// How long the connection may be gone before that's shown: it's often back by then.
pub(crate) const SHORT_DROP: Duration = Duration::from_secs(2);

/// The connection was lost only just.
pub(crate) struct ShortDrop {
    /// What it was, which is shown still.
    before: ConnectionState,
    _over: Task<()>,
}

impl Shell {
    /// The connection as the banner and your bar tell of it: one that was lost shows after
    /// a moment.
    pub(crate) fn shown_connection(&self) -> &ConnectionState {
        match (&self.connection, &self.short_drop) {
            (ConnectionState::Offline { .. }, Some(drop)) => &drop.before,
            (now, _) => now,
        }
    }

    /// Whether what's still to come is on its way: there's a connection, or the first one is being
    /// made. Without one it waits, also while that's tried again.
    pub(crate) fn is_hearing(&self) -> bool {
        match self.shown_connection() {
            ConnectionState::Online => true,
            ConnectionState::Connecting => !self.cut_off,
            _ => false,
        }
    }

    /// Your status by [`Self::shown_connection`].
    pub(crate) fn shown_status(&self) -> Status {
        (self.client).my_status_when(*self.shown_connection() == ConnectionState::Online)
    }

    /// The connection goes from what it was to `state`.
    fn mind_a_short_drop(&mut self, state: &ConnectionState, cx: &mut Context<Self>) {
        let offline = |s: &ConnectionState| matches!(s, ConnectionState::Offline { .. });
        match (offline(&self.connection), offline(state)) {
            (false, true) => {
                let over = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SHORT_DROP).await;
                    let _ = this.update(cx, |this, cx| {
                        this.short_drop = None;
                        this.cut_off = true;
                        cx.notify();
                    });
                });
                self.short_drop = Some(ShortDrop {
                    before: self.connection.clone(),
                    _over: over,
                });
            }
            (true, true) => {}
            (_, false) => self.short_drop = None,
        }
    }

    /// The server had us connect afresh, and nobody noticed: as on coming online, what it
    /// catches up on is no news, and what isn't told live is fetched.
    pub(crate) fn connection_renewed(&mut self, cx: &mut Context<Self>) {
        self.came_online(cx);
        self.notifications_connection(&ConnectionState::Online);
        self.requests_changed(cx);
        self.friends_changed(cx);
        self.activity_changed(cx);
        self.docs_changed(cx);
    }

    /// Take the connection as the client has it, for where its event may have been missed.
    pub(crate) fn follow_connection(&mut self, cx: &mut Context<Self>) {
        self.connection_is(self.client.connection(), cx);
    }

    /// The connection is `state` now. Nothing happens if that was known.
    pub(crate) fn connection_is(&mut self, state: ConnectionState, cx: &mut Context<Self>) {
        if state == self.connection {
            return;
        }
        self.mind_a_short_drop(&state, cx);
        self.connection = state.clone();
        self.cut_off &= state != ConnectionState::Online;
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
        self.docs_changed(cx);
    }

    /// Fetch what may have changed while nothing was heard.
    fn came_online(&mut self, cx: &mut Context<Self>) {
        #[cfg(test)]
        tests::came_online(cx);
        self.crash_reports_online(cx);
        self.stickers_changed(None, cx);
        self.docs_connected(cx);
        self.load_saved_ids(cx);
        self.profile_images.retry_pictures();
        self.look_banners.retry();
        self.channel_members.readers_may_differ();
        self.panels.readers_may_differ();
        self.ahead.changed(None);
        // Settings opened before this knew what the server offers.
        if let Some(settings) = self.settings_panel() {
            settings.update(cx, |s, cx| s.connected(cx));
        }
        self.tell_run_panel(cx, |r, cx| r.connected(cx));
        if let Some(search) = self.search_overlay() {
            search.update(cx, |s, cx| s.connected(cx));
        }
        self.look_again(cx);
        if let Some(channel) = self.channel {
            self.load_channel_widgets(channel, cx);
            self.look_again_at_links(channel);
        }
        self.panels_after_reconnect(cx);
        self.channel_people_changed(cx);
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use gpui::{App, Global, TestAppContext};

    use super::*;
    use yapp_client_core::ClientEvent;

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
        let handle = crate::job::Jobs::on(rt.handle());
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

    /// What the banner says, and your bar's words when it isn't your status.
    fn says(o: &mut shell_fixture::Opened<'_>) -> Option<&'static str> {
        o.shell(|s, _, _| crate::offline_banner::text(false, s.shown_connection()))
    }

    #[gpui::test]
    fn a_connection_thats_soon_back_was_never_shown_as_gone(cx: &mut TestAppContext) {
        let mut o = shell_fixture::open(cx, vec![], vec![]);
        let offline = |ms| ConnectionState::Offline { retry_in_ms: ms };
        o.shell(|s, _, cx| s.connection_is(ConnectionState::Online, cx));
        o.shell(|s, _, cx| s.connection_is(offline(300), cx));
        assert_eq!(says(&mut o), None);
        o.shell(|s, _, _| assert_eq!(*s.shown_connection(), ConnectionState::Online));
        o.shell(|s, _, cx| s.connection_is(ConnectionState::Online, cx));
        o.cx.executor().advance_clock(SHORT_DROP);
        o.cx.run_until_parked();
        assert_eq!(says(&mut o), None);

        // The next one has its own moment, and trying again meanwhile doesn't lengthen it.
        o.shell(|s, _, cx| s.connection_is(offline(300), cx));
        o.cx.executor().advance_clock(SHORT_DROP / 2);
        o.shell(|s, _, cx| s.connection_is(offline(700), cx));
        assert_eq!(says(&mut o), None);
        o.cx.executor().advance_clock(SHORT_DROP / 2);
        o.cx.run_until_parked();
        assert!(says(&mut o).is_some_and(|s| s.contains("Can't reach the server")));
        o.shell(|s, _, _| assert_eq!(*s.shown_connection(), offline(700)));
    }

    #[gpui::test]
    fn a_renewed_connection_fetches_again_and_shows_nothing(cx: &mut TestAppContext) {
        let mut o = shell_fixture::open(cx, vec![], vec![]);
        o.shell(|s, _, cx| s.connection_is(ConnectionState::Online, cx));
        o.shell(|s, _, cx| s.on_event(Some(ClientEvent::Renewed), cx));
        assert_eq!(o.shell(|_, _, cx| times_online(cx)), 2);
        o.shell(|s, _, _| assert_eq!(s.connection, ConnectionState::Online));
    }
}
