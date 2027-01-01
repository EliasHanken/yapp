//! For you (`inbox.v1`, docs/plans/2026-12-22-activity-inbox.md, slice 4, and
//! docs/plans/2026-12-29-for-you.md, slice 3; Activity in the code, as it was called first):
//! everything that needs you, in one list you empty. It's in your place. A row at the top of
//! the sidebar says how much is new and opens the page ([`page`]) in the main area; what's listed, and that it
//! holds still while you look, is [`board`]'s; the words are [`words`]'.
//!
//! The shell does what the page asks: it opens rows, finishes them (client-core does the
//! same on your other devices) and puts them back. A conversation opens beside the list
//! ([`beside`]), and a page in its place: Back returns to the same place in the list.
//! Choosing a channel yourself puts it away.
//!
//! On a server without it none of it shows, and "Your mentions" stays where it was.

mod answering;
mod beside;
mod board;
mod page;
#[cfg(test)]
mod shell_tests;
#[cfg(test)]
pub(crate) mod tests;
mod words;

pub(crate) use page::{
    ActivityEvent, ActivityPage, BottomRow, LIST_CONTEXT, NextRow, OpenRow, PLACE_BESIDE_FROM,
    PreviousRow, TopRow,
};

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, Focusable as _, IntoElement as _,
    ParentElement as _, Styled as _, Subscription, Window, div,
};
use yapp_client_core::cache::DirectView;
use yapp_client_core::{Inbox, InboxAbout, InboxKey, InboxPlaceKind, InboxRow, InboxUndo};
use yapp_domain::{ChannelId, MessageId, WorkspaceId};
use yapp_protocol::http::MessageDto;
use yapp_protocol::inbox::InboxKind;

use crate::docs::DocsPage;
use crate::escape::topmost;
use crate::keys;
use crate::search::{Reply, Target};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::way_back::{back_button, out_of};

const DOCS_OFFLINE: &str = "Docs open once you're connected. Try again then.";

/// Said of a row whose channel or conversation went.
const NOT_THERE: &str = "You're no longer where that is.";

/// What the list is called, everywhere.
pub(crate) const FOR_YOU: &str = "For you";

/// Where For you stands in the shell.
#[derive(Default)]
pub(crate) struct Activity {
    open: Option<OpenActivity>,
    /// How many rows are new, for the sidebar.
    pub(crate) number: u32,
    /// What the number has of the rest; none until the list is here.
    counts: Option<Counts>,
    /// The messages listed, by where they are: a channel whose set changed counts its
    /// mentions of you again.
    listed: HashSet<(ChannelId, MessageId)>,
}

impl Activity {
    /// As if it counted so many things that aren't messages, and nothing else.
    #[cfg(test)]
    pub(crate) fn pretend_number(&mut self, number: u32) {
        self.number = number;
        self.counts = Some(Counts {
            messages: HashMap::new(),
            others: number,
            leaves_some: false,
        });
    }

    /// Whether the list is here, with every message that mentions you or replies to you.
    pub(crate) fn has_list(&self) -> bool {
        self.counts.is_some()
    }

    /// How many new messages in `channel` mention you or reply to you, as far as the list says.
    pub(crate) fn for_you_in(&self, channel: ChannelId) -> u32 {
        let messages = self.counts.as_ref().map(|c| &c.messages);
        (messages.and_then(|m| m.get(&channel))).map_or(0, |n| *n)
    }
}

/// What the number says already, for telling what it doesn't.
struct Counts {
    /// How many messages of each channel it counts because they mention you or reply to you.
    messages: HashMap<ChannelId, u32>,
    /// What it counts besides those and the conversations.
    others: u32,
    /// Something is new in the list without being counted: sent silently, or in a thread
    /// somebody else began.
    leaves_some: bool,
}

impl Counts {
    fn of(inbox: &Inbox) -> Counts {
        let mut messages = HashMap::new();
        let mut others = 0;
        for row in &inbox.new {
            match &row.about {
                InboxAbout::Message(item)
                    if row.count > 0
                        && item.message.seq.is_some()
                        && matches!(item.kind, InboxKind::Mention | InboxKind::Reply) =>
                {
                    *messages.entry(item.message.channel_id).or_default() += 1;
                }
                // Counted by its messages.
                InboxAbout::Conversation { .. } => {}
                // Said in the group too, whose messages count.
                InboxAbout::Thread {
                    in_channel: true, ..
                } if in_conversation(row) => {}
                _ => others += row.count,
            }
        }
        let mut new = inbox.new.iter().chain(&inbox.also_new);
        Counts {
            messages,
            others,
            leaves_some: new.any(|row| row.count == 0),
        }
    }
}

/// Whether `row` is in a conversation, not in a community's channel.
fn in_conversation(row: &InboxRow) -> bool {
    let kind = row.place.as_ref().map(|place| &place.kind);
    matches!(kind, Some(InboxPlaceKind::Conversation(_)))
}

/// The For you page, and the shell's ear on it.
struct OpenActivity {
    page: Entity<ActivityPage>,
    stand: Stand,
    /// The list has the keys, or had them before what's open over it.
    has_keys: bool,
    _sub: Subscription,
}

/// Where the page is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stand {
    /// In the main area, alone.
    Here,
    /// Beside the channel this row opened, or behind it where only one fits.
    Beside(InboxKey),
    /// Put aside while you look at what you opened from it.
    Aside,
}

/// What the toast says once `rows` are finished.
fn finished_words(rows: &[InboxRow]) -> String {
    let [row] = rows else {
        return format!("Done with {}", rows.len());
    };
    match row.about {
        InboxAbout::Reminder { .. } | InboxAbout::Event { .. } => "Reminder cleared",
        InboxAbout::Conversation { .. } | InboxAbout::Thread { .. } => "Marked read",
        InboxAbout::Reports { .. } => "Hidden until a new report comes",
        _ => "Done",
    }
    .to_owned()
}

/// The messages `inbox` lists, by where they are.
fn listed_messages(inbox: &Inbox) -> HashSet<(ChannelId, MessageId)> {
    (inbox.rows())
        .filter_map(|row| match &row.about {
            InboxAbout::Message(item) => Some(&item.message),
            InboxAbout::Reminder { reminder, .. } => Some(&reminder.message),
            InboxAbout::Event { item, .. } => item.as_deref().map(|i| &i.message),
            _ => None,
        })
        .map(|m| (m.channel_id, m.id))
        .collect()
}

impl Shell {
    /// Whether the page has the main area, with nothing beside it.
    pub(crate) fn activity_open(&self) -> bool {
        (self.activity.open.as_ref()).is_some_and(|open| open.stand == Stand::Here)
    }

    /// Whether you're in For you still: at the list, or at what you opened beside it.
    pub(crate) fn in_for_you(&self) -> bool {
        (self.activity.open.as_ref()).is_some_and(|open| open.stand != Stand::Aside)
    }

    /// Whether Back leads to the page.
    fn activity_waits(&self) -> bool {
        (self.activity.open.as_ref()).is_some_and(|open| open.stand != Stand::Here)
    }

    /// The page, while it has the main area.
    pub(crate) fn activity_page(&self) -> Option<&Entity<ActivityPage>> {
        (self.activity.open.as_ref())
            .filter(|open| open.stand == Stand::Here)
            .map(|open| &open.page)
    }

    /// The same, also while the list is beside what you opened from it.
    pub(crate) fn activity_list(&self) -> Option<&Entity<ActivityPage>> {
        self.activity.open.as_ref().map(|open| &open.page)
    }

    /// The number on Home: the messages that wait in your conversations, one by one, and what
    /// else For you counts: mentions, replies, requests and what's due. Without For you it's
    /// those messages and the requests.
    pub(crate) fn waiting_for_you(&self) -> u32 {
        let waits = || self.directs.iter().filter(|d| self.waits_in(d));
        let messages: u32 = waits().map(|d| d.waiting).sum();
        let others = match &self.activity.counts {
            Some(counts) => {
                // A mention in one of those is among its messages.
                let counted: HashSet<ChannelId> = waits().map(|d| d.id).collect();
                let named = counts.messages.iter();
                let named = named.filter(|(channel, _)| !counted.contains(channel));
                counts.others + named.map(|(_, n)| n).sum::<u32>()
            }
            // On its way. Anything said now would jump as it comes.
            None if self.client.server_has_inbox() => return self.activity.number,
            None => {
                let requests = self.requests_waiting() + self.friend_requests_waiting();
                u32::try_from(requests).unwrap_or(u32::MAX)
            }
        };
        messages.saturating_add(others)
    }

    /// Whether `direct` has new messages that were to reach you: not in one you muted, only
    /// silent ones, or only from people you blocked.
    pub(crate) fn waits_in(&self, direct: &DirectView) -> bool {
        direct.waiting > 0 && !direct.muted
    }

    /// Whether something is new in the list without being in the number; none while there's no
    /// list to go by.
    pub(crate) fn list_leaves_some(&self) -> Option<bool> {
        self.activity.counts.as_ref().map(|c| c.leaves_some)
    }

    /// Put the For you page away.
    pub(crate) fn close_activity(&mut self) {
        self.activity.open = None;
    }

    /// The list changed, or whether this server has one: the sidebar's number, the red
    /// counts of the channels it's about, and the open page.
    pub(crate) fn activity_changed(&mut self, cx: &mut Context<Self>) {
        if !self.client.server_has_inbox() {
            self.activity = Activity::default();
            return;
        }
        let Some(inbox) = self.client.inbox_if_ready() else {
            return;
        };
        self.activity.number = inbox.number();
        let counts = Counts::of(&inbox);
        let counted_before = self.activity.counts.take().map(|c| c.messages);
        let counted_before = counted_before.unwrap_or_default();
        let listed = listed_messages(&inbox);
        let before = std::mem::replace(&mut self.activity.listed, listed);
        let mut changed: HashSet<ChannelId> = (before.symmetric_difference(&self.activity.listed))
            .map(|(channel, _)| *channel)
            .collect();
        // A reply you've read is listed still, and no longer counted.
        let channels = counted_before.keys().chain(counts.messages.keys());
        changed.extend(channels.filter(|c| counted_before.get(c) != counts.messages.get(c)));
        self.activity.counts = Some(counts);
        for channel in changed {
            self.refresh_unread(channel);
        }
        self.see_doc_mentions(cx);
        if let Some(open) = &self.activity.open {
            let watched = self.window_active || open.stand != Stand::Here;
            open.page.update(cx, |p, cx| p.refresh(watched, cx));
        }
    }

    /// The server refused to finish `rows` (or, not `done`, to put them back): they
    /// are as it has them again.
    pub(crate) fn activity_refused(
        &mut self,
        rows: &[InboxKey],
        done: bool,
        cx: &mut Context<Self>,
    ) {
        self.activity_changed(cx);
        let words = match (done, rows.len()) {
            (true, 1) => "The server didn't take that as done, so it's back in For you.",
            (true, _) => "The server didn't take those as done, so they're back in For you.",
            (false, 1) => "The server didn't put that back in For you.",
            (false, _) => "The server didn't put those back in For you.",
        };
        if done {
            self.put_back_in_activity(rows, cx);
        }
        self.show_toast(words, None, cx);
    }

    /// Show the page in the main area: the one put aside, or a new one. It's in your place.
    pub(crate) fn open_activity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.client.server_has_inbox() {
            return;
        }
        self.enter_your_place();
        // The other pages give way.
        self.close_menus();
        self.close_requests();
        self.friends = None;
        self.close_events();
        self.close_docs(cx);
        self.close_caught_up();
        let page = match &mut self.activity.open {
            Some(open) => {
                open.stand = Stand::Here;
                open.page.clone()
            }
            None => {
                let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
                let page = cx.new(|cx| ActivityPage::new(rt, client, theme, cx));
                let sub = cx.subscribe_in(&page, window, |this, _, event, window, cx| {
                    this.activity_asks(event, window, cx)
                });
                self.activity.open = Some(OpenActivity {
                    page: page.clone(),
                    stand: Stand::Here,
                    has_keys: true,
                    _sub: sub,
                });
                page
            }
        };
        page.update(cx, |p, cx| p.opened(cx));
        window.focus(&page.focus_handle(cx), cx);
        self.look_for_doc_mentions();
        cx.notify();
    }

    /// The server says when you lose a page that mentions you. If that failed there, this is when it
    /// matters: ask.
    fn look_for_doc_mentions(&self) {
        let client = self.client.clone();
        self.rt.spawn(async move {
            if let Err(e) = client.refresh_doc_mentions().await {
                log::debug!("reading mentions in docs: {e}");
            }
        });
    }

    /// Back to where you opened this from: the list of requests, or For you, where you
    /// left it. First out of what's open over it.
    pub(crate) fn leave_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.window_covered() {
            cx.propagate();
        } else if let Some(over) = topmost(|l| self.is_open(l, cx)).filter(|l| l.is_over_the_page())
        {
            self.close(over, window, cx);
        } else if self.opened_from_the_requests(cx) || !self.activity_waits() {
            self.back_to_requests(cx);
        } else {
            self.back_to_activity(window, cx);
        }
    }

    /// Escape. From Docs, Events and the message requests it leads back to For you, if you came
    /// from there and they've nothing left to close themselves. What waits in the channel under
    /// them isn't seen, and stays as it is.
    pub(crate) fn escape_or_leave_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let docs = self.docs_page().map(|page| page.read(cx).scope());
        let events = self.events_page().map(|page| page.read(cx).scope());
        let page = docs.or(events).or_else(|| self.requests_scope(cx));
        let has_keys = page.is_some_and(|page| page.contains_focused(window, cx));
        match has_keys && self.activity_waits() && !self.window_covered() {
            true => self.leave_page(window, cx),
            false => _ = self.escape(window, cx),
        }
    }

    /// The list you put aside, in the place it was in.
    pub(crate) fn back_to_activity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_activity(window, cx);
    }

    fn activity_asks(
        &mut self,
        event: &ActivityEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ActivityEvent::Open(row) => self.open_from_activity(row, window, cx),
            ActivityEvent::Finish(rows) => self.finish_in_activity(rows.clone(), cx),
            ActivityEvent::CatchUp => self.catch_up(window, cx),
            ActivityEvent::Join(room) => self.join_voice(*room, cx),
            ActivityEvent::Answer(from, action) => {
                self.answer_from_for_you(*action, from.clone(), cx)
            }
            ActivityEvent::PersonMenu(user, at) => {
                self.open_person_menu_at(user.clone(), *at, window, cx)
            }
            ActivityEvent::Say(words) => self.show_toast(*words, None, cx),
        }
    }

    /// Open what `row` is about, with the keys where you'd answer it.
    fn open_from_activity(&mut self, row: &InboxRow, window: &mut Window, cx: &mut Context<Self>) {
        match &row.about {
            InboxAbout::Message(item) if item.event_at.is_some() => {
                // News of an event: once you've looked, you know.
                if !item.message.deleted {
                    self.open_message(row.key(), &item.message, window, cx);
                }
                self.know_of(item.message.id);
            }
            InboxAbout::Message(item) => self.open_message(row.key(), &item.message, window, cx),
            InboxAbout::Event { event, .. } => {
                let message = event.message_id;
                self.keeping_activity(cx, |this, cx| this.open_event(message, window, cx));
            }
            InboxAbout::Reminder { reminder, .. } => {
                self.open_message(row.key(), &reminder.message, window, cx)
            }
            InboxAbout::Conversation { channel, .. } => {
                self.open_channel_beside(row.key(), *channel, cx);
                if self.channel == Some(*channel) {
                    self.focus_composer(window, cx);
                }
            }
            InboxAbout::Thread { root, .. } => {
                let Some(channel) = row.place.as_ref().map(|place| place.channel) else {
                    return;
                };
                let reply = Reply::Server(*root);
                let target = Target::InThread { root: *root, reply };
                self.open_at(row.key(), channel, target, window, cx);
            }
            InboxAbout::MessageRequest { channel, .. } => {
                self.keeping_activity(cx, |this, cx| this.open_requests(window, cx));
                self.read_request(*channel, cx);
            }
            InboxAbout::FriendRequest { .. } | InboxAbout::Requests { .. } => {
                self.keeping_activity(cx, |this, cx| this.open_requests(window, cx))
            }
            InboxAbout::DocMention { mention, .. } => {
                if !self.offers_docs() {
                    // Not connected since the app started: nobody knows if they're there.
                    return self.show_toast(DOCS_OFFLINE, None, cx);
                }
                let (workspace, doc, thread) =
                    (mention.workspace_id, mention.doc_id, mention.thread);
                self.keeping_activity(cx, |this, cx| {
                    this.open_doc_at(workspace, doc, thread, window, cx)
                });
                // One in the page itself is seen once the text is there.
                let is_open = |page: &Entity<DocsPage>| page.read(cx).is_in(doc);
                if thread.is_some() && self.docs_page().is_some_and(is_open) {
                    self.client.saw_doc_mentions(doc, thread);
                }
            }
            // Over the page, which has the keys again once it's closed.
            InboxAbout::Reports { workspace, .. } => self.open_reports(*workspace, window, cx),
        }
        cx.notify();
    }

    /// You looked at what the item of `message` tells: it's done, without a word.
    fn know_of(&self, message: MessageId) {
        let client = self.client.clone();
        self.rt.spawn(async move {
            if let Err(e) = client.set_inbox_done(&[message], true).await {
                log::debug!("finishing an event's news: {e}");
            }
        });
    }

    fn open_message(
        &mut self,
        row: InboxKey,
        m: &MessageDto,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match Target::of_server(m) {
            Some(target) => self.open_at(row, m.channel_id, target, window, cx),
            None => self.open_channel_beside(row, m.channel_id, cx),
        }
    }

    /// Whether `channel` is there for you to open; if it isn't, you're told.
    fn may_open(&mut self, channel: ChannelId, cx: &mut Context<Self>) -> bool {
        let there = self.known_channels().any(|known| known == channel);
        if !there {
            self.show_toast(NOT_THERE, None, cx);
        }
        there
    }

    /// Open `channel` beside the list, to be read.
    fn open_channel_beside(&mut self, row: InboxKey, channel: ChannelId, cx: &mut Context<Self>) {
        if !self.may_open(channel, cx) {
            return;
        }
        self.open_beside(row, cx, |this, cx| this.select_channel(channel, cx));
        // Only now is it known how much room it has: an open thread may be over the messages.
        self.bring_chat_back(cx);
    }

    fn open_at(
        &mut self,
        row: InboxKey,
        channel: ChannelId,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.may_open(channel, cx) {
            return;
        }
        self.open_beside(row, cx, |this, cx| this.select_channel(channel, cx));
        // The thread takes the keys itself.
        if !target.in_thread() {
            self.focus_composer(window, cx);
        }
        self.show_target(channel, target, window, cx);
    }

    fn open_reports(
        &mut self,
        workspace: WorkspaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ws) = self.workspaces.iter().position(|w| w.id == workspace) {
            self.open_run(ws, crate::running::RunPage::Reports, window, cx);
        }
    }

    /// `go` somewhere else in the main area, keeping the page to come back to.
    pub(crate) fn keeping_activity(
        &mut self,
        cx: &mut Context<Self>,
        go: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        self.putting_activity(Stand::Aside, cx, go);
    }

    /// The same, with the page where `stand` says from then on.
    fn putting_activity(
        &mut self,
        stand: Stand,
        cx: &mut Context<Self>,
        go: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        let kept = self.activity.open.take();
        go(self, cx);
        self.activity.open = kept.map(|open| OpenActivity { stand, ..open });
        if let Some(open) = &self.activity.open {
            let beside = match stand {
                Stand::Beside(row) => Some(row),
                Stand::Here | Stand::Aside => None,
            };
            open.page.update(cx, |p, cx| {
                p.put_aside();
                p.has_beside(beside, cx);
            });
            if let Some(page) = self.docs_page() {
                page.update(cx, |p, cx| p.came_from_for_you(cx));
            }
        }
    }

    /// Finish `rows`, which have left the page already.
    fn finish_in_activity(&mut self, rows: Vec<InboxRow>, cx: &mut Context<Self>) {
        let keys: Vec<InboxKey> = rows.iter().map(InboxRow::key).collect();
        let words = finished_words(&rows);
        let client = self.client.clone();
        let asked = keys.clone();
        let job = self.rt.spawn(async move {
            if let [key] = asked[..] {
                return client.finish_inbox_row(key).await;
            }
            client.set_inbox_rows_done(&asked, true).await?;
            Ok(Some(InboxUndo::Items(asked)))
        });
        cx.spawn(async move |this, cx| {
            let finished = job.await;
            let _ = this.update(cx, |this, cx| {
                let why = match finished {
                    Ok(Ok(undo)) => {
                        if let Some(open) = &this.activity.open {
                            open.page.update(cx, |p, cx| p.finished(&keys, cx));
                        }
                        return this.say_finished(words, keys, undo, cx);
                    }
                    Ok(Err(e)) => crate::friends::why(&e, &this.client),
                    Err(e) => e.to_string(),
                };
                this.put_back_in_activity(&keys, cx);
                this.show_toast(format!("Still in For you: {why}"), None, cx);
            });
        })
        .detach();
    }

    fn say_finished(
        &mut self,
        words: String,
        keys: Vec<InboxKey>,
        undo: Option<InboxUndo>,
        cx: &mut Context<Self>,
    ) {
        let on_undo = undo.map(|undo| -> crate::ui::toast::OnUndo<Self> {
            Rc::new(move |this, _, cx| this.undo_in_activity(undo.clone(), keys.clone(), cx))
        });
        self.show_toast(words, on_undo, cx);
    }

    fn undo_in_activity(&mut self, undo: InboxUndo, keys: Vec<InboxKey>, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.undo_inbox_done(undo).await });
        cx.spawn(async move |this, cx| {
            let undone = job.await;
            let _ = this.update(cx, |this, cx| {
                let why = match undone {
                    Ok(Ok(())) => {
                        if let Some(open) = &this.activity.open {
                            open.page.update(cx, |p, cx| p.undone(&keys, cx));
                        }
                        return;
                    }
                    Ok(Err(e)) => crate::friends::why(&e, &this.client),
                    Err(e) => e.to_string(),
                };
                this.show_toast(format!("Couldn't put it back: {why}"), None, cx);
            });
        })
        .detach();
    }

    fn put_back_in_activity(&mut self, keys: &[InboxKey], cx: &mut Context<Self>) {
        if let Some(open) = &self.activity.open {
            open.page.update(cx, |p, cx| p.put_back(keys, cx));
        }
    }

    /// The way back to the list, while the page waits for you.
    pub(crate) fn render_back_to_activity(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Beside the list, what you opened has a header of its own.
        let waits = self.activity_waits() && !self.for_you_is_beside();
        waits.then(|| {
            // The key goes to the list of requests first, if you opened one there.
            let key = (!self.opened_from_the_requests(cx)).then(|| keys::BACK.here(cx));
            let back = back_button("back-to-activity", FOR_YOU, key, &self.theme);
            let go = cx.listener(|this, _, window, cx| this.back_to_activity(window, cx));
            out_of(back, FOR_YOU, go, &self.theme).into_any_element()
        })
    }

    /// The same over a page with a header of its own, unless it's in that.
    pub(crate) fn render_back_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if (self.docs_page()).is_some_and(|page| page.read(cx).leads_to_for_you()) {
            return None;
        }
        let back = self.render_back_to_activity(cx)?;
        Some(
            div()
                .flex_none()
                .px(Theme::space(4))
                .pt(Theme::space(2))
                .flex()
                .child(back)
                .into_any_element(),
        )
    }

    /// What its rows offer may have changed without the rows changing.
    pub(crate) fn redraw_activity(&self, cx: &mut Context<Self>) {
        if let Some(open) = &self.activity.open {
            open.page.update(cx, |_, cx| cx.notify());
        }
    }

    /// Redraw the page in `theme`.
    pub(crate) fn retheme_activity(&self, cx: &mut Context<Self>) {
        if let Some(open) = &self.activity.open {
            let theme = self.theme;
            open.page.update(cx, |p, cx| p.set_theme(theme, cx));
        }
    }
}
