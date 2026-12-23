//! Keeping the peace in the window (beta slice 5b): a workspace's lockdown banner, with
//! Lift lockdown for those who may; the quiet suggestion to lock down when joins spike;
//! what a timed-out person sees in place of the composer; and slow mode's countdown
//! under it. Each is read from the client while rendering; [`Shell::keep_peace_ticking`]
//! redraws while a countdown runs or a time-out is due to end.

use std::time::Duration;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Role, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use time::OffsetDateTime;
use yapp_domain::{Power, WorkspaceId};

use crate::confirm::{Confirmation, asks};
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button;

/// The lockdown banner's name for assistive technology.
pub const LOCKDOWN_REGION: &str = "Lockdown";

/// What the lockdown banner says; the reason given, if any, after it.
pub fn lockdown_text(reason: &str) -> String {
    let says = "This workspace is locked down by its moderators: invites are paused, people \
                who just joined can only read, and every channel is in slow mode.";
    match reason.trim() {
        "" => says.to_owned(),
        why => format!("{says} “{why}”"),
    }
}

/// The quiet suggestion to lock down, for those who may.
pub fn suggestion_text(joins: u32) -> String {
    format!(
        "{joins} people joined in the last 10 minutes, far more than usual. A lockdown may help."
    )
}

/// In place of the composer while you're timed out, until `until` (a local clock time).
pub fn timed_out_text(until: &str) -> String {
    format!("You're timed out until {until} by the moderators. You can still read.")
}

/// Slow mode's countdown under the composer: "You can send again in 12 s".
pub fn slow_wait_text(left: Duration) -> String {
    let secs = left.as_secs() + u64::from(left.subsec_nanos() > 0);
    match secs {
        0..60 => format!("Slow mode. You can send again in {secs} s"),
        _ => format!(
            "Slow mode. You can send again in {}",
            crate::errors::wait_clock(left)
        ),
    }
}

/// A banner across the page: a labelled region with what it says, and its actions.
pub fn banner(
    id: &'static str,
    name: &'static str,
    says: String,
    actions: Vec<Stateful<gpui::Div>>,
    t: &Theme,
) -> AnyElement {
    let c = t.colors;
    div()
        .id(id)
        .role(Role::Region)
        .aria_label(name)
        .flex()
        .items_center()
        .gap(Theme::space(2))
        .px(Theme::space(4))
        .py(Theme::space(2))
        .bg(c.sidebar)
        .border_b_1()
        .border_color(c.line)
        .text_size(px(t.size.small))
        .child(icon(Icon::Limited, 14.0, c.warning))
        .child(div().flex_1().min_w_0().child(says))
        .children(actions)
        .into_any_element()
}

impl Shell {
    /// The open channel's workspace, and where you stand there; none in a conversation.
    fn peace_workspace(&self) -> Option<(WorkspaceId, String, yapp_domain::Standing)> {
        let channel = self.channel?;
        self.workspaces
            .iter()
            .find(|w| w.channels.iter().any(|c| c.id == channel))
            .map(|w| (w.id, w.name.clone(), w.standing))
    }

    /// Under the header while the open channel's workspace is locked down, for everyone;
    /// else the suggestion to lock it down, for those who may.
    pub(crate) fn render_peace_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (ws, _, standing) = self.peace_workspace()?;
        let t = self.theme;
        let may = standing.may(Power::Lockdown);
        if let Some(lockdown) = self.client.lockdown(ws) {
            let lift = may.then(|| {
                button::secondary_button("lift-lockdown", "Lift lockdown", &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.lift_lockdown(ws, cx)))
            });
            return Some(banner(
                "lockdown-banner",
                LOCKDOWN_REGION,
                lockdown_text(&lockdown.reason),
                lift.into_iter().collect(),
                &t,
            ));
        }
        let (at, joins) = self.lockdown_suggested?;
        if at != ws || !may {
            return None;
        }
        Some(banner(
            "lockdown-suggestion",
            "Lockdown suggested",
            suggestion_text(joins),
            vec![
                button::secondary_button("suggested-lock-down", "Lock down", &t).on_click(
                    cx.listener(move |this, _, window, cx| this.ask_to_lock_down(ws, window, cx)),
                ),
                button::ghost_button("suggestion-dismiss", "Dismiss", &t).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.lockdown_suggested = None;
                        cx.notify();
                    },
                )),
            ],
            &t,
        ))
    }

    /// Lock `ws` down once you've said yes.
    pub(crate) fn ask_to_lock_down(
        &mut self,
        ws: WorkspaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self
            .workspaces
            .iter()
            .find(|w| w.id == ws)
            .map_or_else(String::new, |w| w.name.clone());
        let confirmation =
            Confirmation::new(asks::lock_down(&name), cx, move |this: &mut Self, _, cx| {
                this.lockdown_suggested = None;
                let client = this.client.clone();
                this.peace_job(async move { client.start_lockdown(ws, "").await }, cx);
            });
        self.ask(confirmation, window, cx);
    }

    fn lift_lockdown(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.peace_job(async move { client.lift_lockdown(ws).await }, cx);
    }

    /// Run a lockdown change; a failure shows under the composer.
    fn peace_job(
        &mut self,
        job: impl Future<Output = Result<(), yapp_client_core::ClientError>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let job = self.rt.spawn(job);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => this.show_failure(None, &e, cx),
                    Err(e) => this.show_problem(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Joins to `ws` are spiking: suggest a lockdown (shown while it's open).
    pub(crate) fn lockdown_suggested_in(&mut self, ws: WorkspaceId, joins: u32) {
        self.lockdown_suggested = Some((ws, joins));
    }

    /// Until when you're timed out where the open channel is.
    fn timed_out_here(&self) -> Option<OffsetDateTime> {
        self.client.timed_out_in(self.channel?)
    }

    /// Whether you may post where you are, and so change what you wrote there: you aren't
    /// timed out, and it isn't only for roles you don't have.
    pub(crate) fn may_change_words(&self) -> bool {
        self.channel.is_some_and(|here| self.client.may_post(here))
    }

    /// Whether the open channel's composer and its thread's are there, and not a line that
    /// says why you can't write ([`Self::composer_note`]).
    pub(crate) fn may_write_here(&self) -> bool {
        self.render_blocked_note().is_none() && !self.rules_wait_here() && self.may_change_words()
    }

    /// In place of the composer while you're timed out where it writes.
    pub(crate) fn render_timed_out_note(&self) -> Option<AnyElement> {
        let until = self.timed_out_here()?;
        let ms = until.unix_timestamp() * 1000;
        let clock = crate::message_list::time_label(ms, &jiff::tz::TimeZone::system());
        let says = timed_out_text(&clock);
        Some(self.composer_line("timed-out-note", says))
    }

    /// In place of the composer where only some roles post, and none of yours.
    pub(crate) fn render_only_others_post_note(&self) -> Option<AnyElement> {
        let access = self.client.access_in(self.channel?);
        let says = crate::channel_access::words::only_others_post(&access)?;
        Some(self.composer_line("only-others-post-note", says))
    }

    /// A quiet line where the composer would be.
    fn composer_line(&self, id: &'static str, says: String) -> AnyElement {
        let t = self.theme;
        div()
            .id(id)
            .role(Role::Status)
            .aria_label(says.clone())
            .flex_none()
            .px(Theme::space(4))
            .py(Theme::space(3))
            .border_t_1()
            .border_color(t.colors.line)
            .text_size(px(t.size.small))
            .text_color(t.colors.muted)
            .child(says)
            .into_any_element()
    }

    /// How long until you may send in `channel` again under slow mode.
    pub(crate) fn slow_wait(&self, channel: yapp_domain::ChannelId) -> Option<Duration> {
        self.client.slow_mode_wait(channel)
    }

    /// Slow mode's countdown under the channel's composer, while it runs.
    pub(crate) fn render_slow_wait(&self) -> Option<AnyElement> {
        let left = self.slow_wait(self.channel?)?;
        let says = slow_wait_text(left);
        let t = self.theme;
        let c = t.colors;
        Some(
            div()
                .id("slow-mode-wait")
                .role(Role::Status)
                .aria_label(says.clone())
                .flex()
                .items_center()
                .gap(Theme::space(1))
                .child(icon(Icon::Limited, 12.0, c.warning))
                .child(div().font_weight(FontWeight::MEDIUM).child(says))
                .into_any_element(),
        )
    }

    /// When what's drawn for keeping the peace next changes by itself: slow mode's next
    /// second, or a time-out's end (checked at least each minute).
    fn peace_next_change(&self) -> Option<Duration> {
        let channel = self.channel?;
        if let Some(left) = self.slow_wait(channel) {
            let sub = Duration::from_nanos(u64::from(left.subsec_nanos()));
            return Some(if sub.is_zero() {
                Duration::from_secs(1)
            } else {
                sub
            });
        }
        let until = self.timed_out_here()?;
        let left = (until - OffsetDateTime::now_utc()).max(time::Duration::ZERO);
        Some(
            Duration::try_from(left)
                .map_or(Duration::from_secs(60), |d| d.min(Duration::from_secs(60))),
        )
    }

    /// Keep redrawing while a countdown runs or a time-out is due to end; started from
    /// rendering, it stops by itself once nothing is left to count.
    pub(crate) fn keep_peace_ticking(&mut self, cx: &mut Context<Self>) {
        if self.peace_ticker.is_some() || self.peace_next_change().is_none() {
            return;
        }
        self.peace_ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                let next = this.update(cx, |s, _| s.peace_next_change());
                let Ok(Some(next)) = next else { break };
                cx.background_executor()
                    .timer(next.max(Duration::from_millis(50)))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |s, _| s.peace_ticker = None);
        }));
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, Render, TestAppContext, Window};

    use yapp_domain::{ChannelUse, Role};
    use yapp_protocol::channel_access::{ChannelAccessDto, LimitDto};
    use yapp_protocol::http::UserDto;

    use super::*;
    use crate::a11y_tree;
    use crate::composer::ComposeTarget;
    use crate::shell_fixture::{Opened, message, open, person, workspace};

    #[test]
    fn the_composer_counts_down_in_text() {
        let s = Duration::from_secs;
        assert_eq!(
            slow_wait_text(s(12)),
            "Slow mode. You can send again in 12 s"
        );
        assert_eq!(
            slow_wait_text(Duration::from_millis(11_200)),
            "Slow mode. You can send again in 12 s",
            "rounded up: never 0 s while there's time left"
        );
        assert_eq!(
            slow_wait_text(Duration::from_millis(400)),
            "Slow mode. You can send again in 1 s"
        );
        assert_eq!(
            slow_wait_text(s(300)),
            "Slow mode. You can send again in 5:00"
        );
    }

    #[test]
    fn a_time_out_says_until_when_and_that_reading_still_works() {
        let says = timed_out_text("14:05");
        assert!(says.contains("until 14:05"), "{says}");
        assert!(says.contains("still read"), "{says}");
    }

    #[test]
    fn the_lockdown_banner_says_what_it_does_and_why() {
        let bare = lockdown_text("");
        assert!(bare.contains("invites are paused"), "{bare}");
        assert!(bare.contains("slow mode"), "{bare}");
        assert!(lockdown_text("  raid  ").ends_with("“raid”"));
    }

    struct Main;

    impl Render for Main {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            div().child(banner(
                "lockdown-banner",
                LOCKDOWN_REGION,
                lockdown_text(""),
                vec![button::secondary_button(
                    "lift-lockdown",
                    "Lift lockdown",
                    &t,
                )],
                &t,
            ))
        }
    }

    /// The shell in a channel with your own message in it, and its thread open beside it.
    fn with_your_message(cx: &mut TestAppContext) -> Opened<'_> {
        let here = workspace("Acme", Role::Member, &["general"]);
        let (id, channel) = (here.id, here.channels[0].id);
        let mut o = open(cx, vec![here], Vec::new());
        let you = o.shell(|s, _, _| s.client.user_id());
        let you = UserDto {
            id: you,
            ..person("You")
        };
        let mine = message(channel, 1, &you, "mine");
        let cache = o.cache.clone();
        let kept = o.rt.block_on(cache.apply_messages(vec![mine]));
        kept.expect("the message kept");
        o.shell(|s, window, cx| {
            assert_eq!(s.workspaces[0].id, id);
            s.client.pretend_server_has_threads(true);
            s.select_channel(channel, cx);
            let row = s
                .list
                .as_mut()
                .and_then(|l| l.row(0))
                .expect("your message");
            s.open_thread(&row, window, cx);
        });
        o
    }

    /// Whether `row_actions` offers an edit, how many files each composer has after one was
    /// dropped on it, and the lines in place of the two composers.
    fn what_you_may(o: &mut Opened<'_>) -> (bool, [usize; 2], Vec<String>) {
        let file = tempfile::NamedTempFile::new().expect("a file");
        let edit = o.shell(|s, _, _| {
            let row = s
                .list
                .as_mut()
                .and_then(|l| l.row(0))
                .expect("your message");
            s.row_actions_for(ComposeTarget::Channel, &row).edit
        });
        let files = [ComposeTarget::Channel, ComposeTarget::Thread].map(|at| {
            let path = file.path().to_owned();
            o.shell(|s, _, cx| {
                s.add_files(at, [path], cx);
                let composer = s.composer_mut(at).expect("a composer");
                composer.model().attachments().len()
            })
        });
        let tree = a11y_tree::tree(o.cx);
        let lines = tree.with_role("Status").into_iter();
        let lines = lines.filter_map(|n| n.label.clone());
        let lines = lines.filter(|l| l.contains("post here") || l.contains("timed out"));
        (edit, files, lines.collect())
    }

    #[gpui::test]
    fn where_you_may_write_you_edit_and_attach(cx: &mut TestAppContext) {
        let mut o = with_your_message(cx);
        assert_eq!(what_you_may(&mut o), (true, [1, 1], Vec::new()));
    }

    /// Nothing is offered that the server would refuse, and a file dropped there doesn't wait
    /// in a composer nobody sees.
    #[gpui::test]
    fn where_only_others_post_you_neither_edit_nor_attach(cx: &mut TestAppContext) {
        let mut o = with_your_message(cx);
        o.shell(|s, _, cx| {
            let (here, channel) = (s.workspaces[0].id, s.channel.expect("a channel"));
            let post = LimitDto {
                what: ChannelUse::Post,
                roles: Vec::new(),
                you_may: false,
            };
            let access = ChannelAccessDto {
                opened_by: Vec::new(),
                limits: vec![post],
            };
            s.client.pretend_access(here, channel, access);
            cx.notify();
        });
        let (edit, files, lines) = what_you_may(&mut o);
        assert_eq!((edit, files), (false, [0, 0]));
        assert_eq!(lines.len(), 2, "in the channel and the thread: {lines:?}");
    }

    #[gpui::test]
    fn timed_out_you_neither_edit_nor_attach(cx: &mut TestAppContext) {
        let mut o = with_your_message(cx);
        o.shell(|s, _, cx| {
            let (here, channel) = (s.workspaces[0].id, s.channel.expect("a channel"));
            s.client.pretend_timed_out(here, channel);
            cx.notify();
        });
        let (edit, files, lines) = what_you_may(&mut o);
        assert_eq!((edit, files), (false, [0, 0]));
        assert_eq!(lines.len(), 2, "in the channel and the thread: {lines:?}");
    }

    #[gpui::test]
    fn the_lockdown_banner_is_a_labelled_region(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Main);
        let tree = a11y_tree::tree(cx);
        let region = tree.labelled(LOCKDOWN_REGION);
        assert_eq!(region.role, "Region");
        let inside = tree.children_of(region);
        assert!(
            inside
                .iter()
                .any(|n| n.role == "Button" && n.label.as_deref() == Some("Lift lockdown")),
            "Lift lockdown is in the region: {inside:#?}"
        );
    }
}
