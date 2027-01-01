//! Message requests (DM safety, part 2; docs/plans/2026-12-20-dm-safety.md): a
//! conversation from someone you don't talk to yet waits here while you ask first. The
//! sidebar shows **Requests** under Direct messages while any wait; it opens the
//! requests page ([`page`]) in the main area, where each one can be read before you
//! accept, ignore or block. Friend requests waiting on you (Friends slice 4) share the
//! row, its count and the page, in their own section ([`friend_rows`]): one place for
//! people who want in. Nothing here shows on a server with neither.
//!
//! The channel you were in stays chosen underneath while the page is open (its draft
//! and place are kept), but isn't read, marked read or counted as on screen.

mod friend_rows;
mod keys;
mod page;
mod sent_rows;

pub(crate) use keys::{KEY_CONTEXT, Next, Open, Previous, READING};
pub(crate) use page::{RequestsEvent, RequestsPage};

use gpui::{
    App, AppContext as _, Context, Div, Entity, FocusHandle, InteractiveElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Window,
};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::dm_requests::DmRequestDto;
use yapp_protocol::http::UserDto;

use crate::blocking::shown_name;
use crate::icons::{Icon, icon};
use crate::settings::SettingsTab;
use crate::settings::find::Found;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::pill;
use crate::ui::row::{Row, named};

/// The people in `request` besides you.
pub(crate) fn others(request: &DmRequestDto, me: UserId) -> Vec<&UserDto> {
    request.members.iter().filter(|u| u.id != me).collect()
}

/// The request's people as one name ("Mira", "Mira, Tom and Ida").
pub(crate) fn names(request: &DmRequestDto, me: UserId) -> String {
    and_list(others(request, me).into_iter().map(shown_name).collect())
}

/// `names` joined for a sentence: "A", "A and B", "A, B and C".
pub(crate) fn and_list(names: Vec<&str>) -> String {
    match names.as_slice() {
        [] => "Nobody".to_owned(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Who wrote the request's newest message, if they're in it.
fn latest_author(request: &DmRequestDto) -> Option<&UserDto> {
    request
        .members
        .iter()
        .find(|u| u.id == request.latest.author_id)
}

/// What the newest message says, as the list shows it: "are you coming?", or what it
/// carries when it has no words ("Sent 2 files"). In a group, who wrote it goes first
/// ("Mira: are you coming?"); with one other person their name is already above it.
pub(crate) fn preview_line(request: &DmRequestDto, me: UserId) -> String {
    let latest = &request.latest;
    let what = match (latest.text.as_str(), latest.attachments) {
        ("", 0) => "Sent a message".to_owned(),
        ("", 1) => "Sent a file".to_owned(),
        ("", n) => format!("Sent {n} files"),
        (text, _) => text.to_owned(),
    };
    match latest_author(request) {
        Some(author) if others(request, me).len() > 1 => {
            format!("{}: {what}", shown_name(author))
        }
        _ => what,
    }
}

/// The sentence over a request's answers: "Mira wants to message you", or in a group
/// "Mira wants to message you, with Tom and Ida".
pub(crate) fn asking(request: &DmRequestDto, me: UserId) -> String {
    let others = others(request, me);
    let writer = latest_author(request)
        .filter(|u| u.id != me)
        .or_else(|| others.first().copied());
    let Some(writer) = writer else {
        return "Someone wants to message you".to_owned();
    };
    let with: Vec<&str> = others
        .iter()
        .filter(|u| u.id != writer.id)
        .map(|u| shown_name(u))
        .collect();
    match with.is_empty() {
        true => format!("{} wants to message you", shown_name(writer)),
        false => format!(
            "{} wants to message you, with {}",
            shown_name(writer),
            and_list(with)
        ),
    }
}

/// Who Block blocks for `request`: the one who wrote to you (the newest message's
/// author), or in a conversation with only their earlier messages, the first other.
pub(crate) fn block_target(request: &DmRequestDto, me: UserId) -> Option<&UserDto> {
    latest_author(request)
        .filter(|u| u.id != me)
        .or_else(|| others(request, me).into_iter().next())
}

/// "1 friend request", "2 message requests".
fn counted(n: usize, what: &str) -> String {
    match n {
        1 => format!("1 {what}"),
        n => format!("{n} {what}s"),
    }
}

/// What a screen reader says for the sidebar's Requests row, with `friends` friend
/// requests and `messages` message requests waiting.
pub(crate) fn requests_label(friends: usize, messages: usize) -> String {
    match (friends, messages) {
        (0, n) => format!("Message requests, {n} waiting"),
        (n, 0) => format!("Friend requests, {n} waiting"),
        (f, m) => format!(
            "Requests, {} and {} waiting",
            counted(f, "friend request"),
            counted(m, "message request")
        ),
    }
}

/// The sidebar's Requests row with how many wait (friend and message requests), or
/// nothing while none do. `open`: the requests page is showing.
pub(crate) fn requests_row(
    friends: usize,
    messages: usize,
    open: bool,
    t: &Theme,
) -> Option<Stateful<Div>> {
    let waiting = friends + messages;
    if waiting == 0 {
        return None;
    }
    let c = t.colors;
    let count = crate::unread::badge(u32::try_from(waiting).unwrap_or(u32::MAX))?;
    Some(
        Row::new("open-requests", "Requests")
            .lead(icon(
                Icon::Message,
                t.layout.icon,
                if open { c.text } else { c.muted },
            ))
            .selected(open)
            .strong(true)
            .end(pill::count(count, pill::Count::ForYou, t))
            .build(t)
            .role(Role::Button)
            .aria_label(SharedString::from(named(
                requests_label(friends, messages),
                open,
            )))
            .debug_selector(|| "open-requests".to_owned()),
    )
}

/// The requests page while it's open, and the shell's ear on it.
pub(crate) struct OpenRequests {
    pub(crate) page: Entity<RequestsPage>,
}

impl Shell {
    /// Whether the requests page has the main area.
    pub(crate) fn requests_open(&self) -> bool {
        self.requests.is_some()
    }

    /// How many message requests wait, for the sidebar (none on a server without them).
    pub(crate) fn requests_waiting(&self) -> usize {
        self.requests_waiting
    }

    /// How many friend requests wait on you, for the sidebar (none where friends
    /// aren't shown).
    pub(crate) fn friend_requests_waiting(&self) -> usize {
        match self.friends_shown {
            true => self.friend_lists.incoming.len(),
            false => 0,
        }
    }

    /// The requests changed (or may have): count them again, and tell the open page.
    pub(crate) fn requests_changed(&mut self, cx: &mut Context<Self>) {
        self.requests_waiting = match self.client.server_has_dm_requests() {
            true => self.client.dm_requests().len(),
            false => 0,
        };
        if let Some(open) = &self.requests {
            open.page.update(cx, |p, cx| p.refresh(cx));
        }
        if let Some(open) = &self.friends {
            let waiting = self.requests_waiting;
            (open.page).update(cx, |p, cx| p.set_message_requests(waiting, cx));
        }
    }

    /// Show the requests page in the main area, or bring it back to its list.
    pub(crate) fn open_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar.chose();
        cx.notify();
        if let Some(open) = &self.requests {
            open.page.update(cx, |p, cx| p.back(cx));
            return;
        }
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let page = cx.new(|cx| RequestsPage::new(rt, client, theme, cx));
        // Heard for as long as the page is there, which an answer on its way keeps it when
        // it's put away.
        cx.subscribe_in(&page, window, Self::requests_ask).detach();
        // The channel's thread waits hidden. The Friends page gives way.
        self.close_menus();
        self.friends = None;
        self.close_activity();
        self.close_events();
        self.close_docs(cx);
        self.close_caught_up();
        // The keys go to the page, as the Friends page takes them: Tab walks its answers.
        let focus = page.read(cx).focus.clone();
        window.focus(&focus, cx);
        self.requests = Some(OpenRequests { page });
        cx.notify();
    }

    /// `page` asks something of the shell, or says what came of an answer.
    fn requests_ask(
        &mut self,
        page: &Entity<RequestsPage>,
        event: &RequestsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let here = (self.requests.as_ref()).is_some_and(|open| open.page == *page);
        match event {
            RequestsEvent::Accepted(channel) if here => self.request_accepted(*channel, window, cx),
            RequestsEvent::Failed(why) if !here => self.show_toast(why.clone(), None, cx),
            // You've gone on since: it's only listed.
            RequestsEvent::Accepted(_) => self.reload_workspaces(),
            RequestsEvent::Failed(_) => {}
            RequestsEvent::Answered(from, action) => {
                let said = action.done(shown_name(from), None);
                self.friend_answered(from.id, Ok(said), cx);
            }
            RequestsEvent::AddFriend => self.add_friend(window, cx),
            RequestsEvent::Friends { tab, keys } => self.open_friends_on(*tab, *keys, window, cx),
            RequestsEvent::Confirm(confirmation) => self.ask(confirmation.clone(), window, cx),
            RequestsEvent::Report(subject) => self.open_report(subject.clone(), window, cx),
            RequestsEvent::ChooseWho => {
                let who = Found::on(SettingsTab::Privacy, "Who can message me");
                self.open_setting(who, window, cx)
            }
        }
    }

    /// Read the request `channel` on the requests page, opened for it from elsewhere.
    pub(crate) fn read_request(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if let Some(open) = &self.requests {
            open.page.update(cx, |p, cx| p.open(channel, false, cx));
        }
    }

    /// Whether a request is being read, rather than their list.
    pub(crate) fn reading_request(&self, cx: &App) -> bool {
        (self.requests.as_ref()).is_some_and(|open| open.page.read(cx).is_reading())
    }

    /// Around all of their page that can have the keys.
    pub(crate) fn requests_scope<'a>(&'a self, cx: &'a App) -> Option<&'a FocusHandle> {
        self.requests.as_ref().map(|open| &open.page.read(cx).focus)
    }

    /// Whether the one being read was opened from their list.
    pub(crate) fn opened_from_the_requests(&self, cx: &App) -> bool {
        (self.requests.as_ref()).is_some_and(|open| open.page.read(cx).opened_from_the_list())
    }

    /// From the request being read to their list, if one is.
    pub(crate) fn back_to_requests(&mut self, cx: &mut Context<Self>) {
        match &self.requests {
            Some(open) => open.page.update(cx, |p, cx| p.back(cx)),
            None => cx.propagate(),
        }
    }

    /// Put the requests page away (choosing a channel does).
    pub(crate) fn close_requests(&mut self) {
        self.requests = None;
    }

    /// You accepted `channel`: it's one of your conversations now; open it.
    fn request_accepted(
        &mut self,
        channel: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_keys = (self.requests.as_ref())
            .is_some_and(|open| open.page.read(cx).focus.contains_focused(window, cx));
        self.reload_workspaces();
        // Back to For you still goes there, if you came from it.
        self.keeping_activity(cx, |this, cx| this.select_channel(channel, cx));
        // Ready to answer, unless you're writing somewhere else by now.
        if had_keys {
            self.focus_composer(window, cx);
        }
    }

    /// Redraw the open page in `theme`.
    pub(crate) fn retheme_requests(&self, cx: &mut Context<Self>) {
        if let Some(open) = &self.requests {
            let theme = self.theme;
            open.page.update(cx, |p, cx| p.set_theme(theme, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{IntoElement, ParentElement as _, Render, TestAppContext, VisualTestContext};
    use time::OffsetDateTime;
    use yapp_domain::Seq;
    use yapp_protocol::dm_requests::DmRequestPreviewDto;

    use super::*;
    use crate::a11y_tree;

    pub(crate) fn person(name: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: name.to_lowercase(),
            display_name: name.into(),
            avatar: None,
            bot: false,
        }
    }

    /// A request to `me` from `from` (the first wrote last), saying `text`.
    pub(crate) fn request(me: &UserDto, from: &[&UserDto], text: &str) -> DmRequestDto {
        let mut members: Vec<UserDto> = from.iter().map(|u| (*u).clone()).collect();
        members.push(me.clone());
        DmRequestDto {
            id: ChannelId::new(),
            members,
            latest_seq: Seq::try_from(3).unwrap(),
            latest: DmRequestPreviewDto {
                author_id: from[0].id,
                text: text.into(),
                attachments: 0,
                sent_at: OffsetDateTime::now_utc(),
            },
        }
    }

    #[test]
    fn the_preview_says_what_or_what_they_sent_and_in_a_group_who() {
        let (me, mira) = (person("Me"), person("Mira"));
        let mut r = request(&me, &[&mira], "are you coming tonight?");
        assert_eq!(preview_line(&r, me.id), "are you coming tonight?");
        r.latest.text.clear();
        r.latest.attachments = 1;
        assert_eq!(preview_line(&r, me.id), "Sent a file");
        r.latest.attachments = 3;
        assert_eq!(preview_line(&r, me.id), "Sent 3 files");
        r.latest.attachments = 0;
        assert_eq!(preview_line(&r, me.id), "Sent a message");
        // In a group, who wrote it.
        let tom = person("Tom");
        let group = request(&me, &[&mira, &tom], "are you coming tonight?");
        assert_eq!(preview_line(&group, me.id), "Mira: are you coming tonight?");
    }

    #[test]
    fn the_bar_says_who_wants_to_message_you_and_who_else_is_there() {
        let (me, mira, tom, ida) = (person("Me"), person("Mira"), person("Tom"), person("Ida"));
        let one = request(&me, &[&mira], "hi");
        assert_eq!(asking(&one, me.id), "Mira wants to message you");
        assert_eq!(names(&one, me.id), "Mira");
        let group = request(&me, &[&mira, &tom, &ida], "hi all");
        assert_eq!(
            asking(&group, me.id),
            "Mira wants to message you, with Tom and Ida"
        );
        assert_eq!(names(&group, me.id), "Mira, Tom and Ida");
        assert_eq!(block_target(&group, me.id).map(|u| u.id), Some(mira.id));
    }

    /// Friend requests and message requests waiting.
    struct Sidebar(usize, usize);

    impl Render for Sidebar {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            gpui::div()
                .children(requests_row(self.0, self.1, false, &t).map(|r| r.on_click(|_, _, _| {})))
        }
    }

    fn sidebar(cx: &mut TestAppContext, friends: usize, messages: usize) -> &mut VisualTestContext {
        let (_, cx) = cx.add_window_view(move |_, _| Sidebar(friends, messages));
        cx
    }

    #[gpui::test]
    fn the_requests_row_shows_how_many_wait(cx: &mut TestAppContext) {
        let cx = sidebar(cx, 0, 2);
        let tree = a11y_tree::tree(cx);
        let row = tree.labelled("Message requests, 2 waiting");
        assert_eq!(row.role, "Button");
        assert!(row.accepts("Click"));
    }

    #[gpui::test]
    fn friend_requests_count_on_the_same_row(cx: &mut TestAppContext) {
        let cx = sidebar(cx, 1, 2);
        let tree = a11y_tree::tree(cx);
        tree.labelled("Requests, 1 friend request and 2 message requests waiting");
        assert_eq!(requests_label(2, 0), "Friend requests, 2 waiting");
        assert_eq!(
            requests_label(3, 1),
            "Requests, 3 friend requests and 1 message request waiting"
        );
    }

    #[gpui::test]
    fn the_requests_row_hides_while_none_wait(cx: &mut TestAppContext) {
        let cx = sidebar(cx, 0, 0);
        let tree = a11y_tree::tree(cx);
        assert!(
            !tree
                .nodes
                .iter()
                .any(|n| n.label.as_deref().is_some_and(|l| l.contains("requests"))),
            "no row"
        );
    }
}
