//! When the channel you're in goes: a temporary room that ended, a private channel you
//! were taken out of, one someone keeps you out of, a workspace you left. The page says so
//! in its place, with what you hadn't sent there to copy ([`crate::unsent`]), and there's
//! no message box until you choose a channel: opening another one by itself would send your
//! next Enter there. Of a channel you weren't looking at, or that something covers, a
//! notice says it, if you were in its call, hadn't sent something there or are kept out.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, ClipboardItem, Context, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, px,
};
use time::OffsetDateTime;
use yapp_client_core::cache::WorkspaceView;
use yapp_domain::{ChannelId, ChannelKind, ChannelUse};

use crate::icons::Icon;
use crate::keeping_out::{told, told_briefly};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::secondary_button;
use crate::ui::empty_state::drawn_empty_state;
use crate::ui::scrollbar::Scrolls as _;
use crate::unsent;
use crate::voice::prose_name;

/// How long after a call ended its channel going still explains it: the server takes
/// everyone out first and tells of the channel right after.
const CALL_JUST_ENDED: Duration = Duration::from_secs(10);

/// How long the notice stays when it says what you hadn't sent: there's more to read, and
/// it's nowhere else.
pub(crate) const UNSENT_SHOWN_FOR: Duration = Duration::from_secs(12);

/// What went, as far as this app can tell.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Went {
    /// A room everyone in the workspace could see: it ended.
    Room,
    /// A private room: it ended, or you were taken out of it. The server's list is the
    /// same for both.
    PrivateRoom,
    Channel(String),
    /// Someone keeps you out of it (`crate::keeping_out`).
    KeptOut(String),
    Workspace(String),
    Conversation,
}

impl Went {
    /// What became of `channel`, listed in `before` and no longer in `now`.
    fn of(
        channel: ChannelId,
        was_room: bool,
        kept_out: bool,
        before: &[WorkspaceView],
        now: &[WorkspaceView],
    ) -> Went {
        let listed = before.iter().find_map(|w| {
            let channel = w.channels.iter().find(|c| c.id == channel)?;
            Some((w, channel))
        });
        match listed {
            None => Went::Conversation,
            Some((w, _)) if !now.iter().any(|n| n.id == w.id) => Went::Workspace(w.name.clone()),
            Some((_, c)) if kept_out => Went::KeptOut(prose_name(c)),
            Some((_, c)) if !was_room => Went::Channel(c.name.clone()),
            Some((_, c)) if c.kind == ChannelKind::Private => Went::PrivateRoom,
            Some(_) => Went::Room,
        }
    }

    /// What the page says: a line, and more under it if there is more. `kept_out` is how
    /// it stands with the channel now.
    fn words(&self, kept_out: KeptOutNow) -> (String, Option<String>) {
        match self {
            Went::Room => ("The room ended, and its messages were deleted".into(), None),
            Went::PrivateRoom if kept_out == KeptOutNow::Back => again("this private room"),
            Went::PrivateRoom => (
                "You're no longer in this private room".into(),
                Some("It ended and its messages were deleted, or you were taken out of it.".into()),
            ),
            Went::Channel(name) if kept_out == KeptOutNow::Back => again(&format!("#{name}")),
            Went::Channel(name) => (format!("You're no longer in #{name}"), None),
            Went::KeptOut(place) => match kept_out {
                KeptOutNow::Still(until) => {
                    let (title, detail) = told(place, until);
                    (title, Some(detail))
                }
                KeptOutNow::Back => (
                    format!("You can read {place} again"),
                    Some(BACK_IN_THE_LIST.into()),
                ),
                KeptOutNow::Gone => (format!("You're no longer in {place}"), None),
            },
            Went::Workspace(name) if kept_out == KeptOutNow::Back => again(name),
            Went::Workspace(name) => (format!("You're no longer in {name}"), None),
            Went::Conversation => ("This conversation isn't there any more".into(), None),
        }
    }
}

const BACK_IN_THE_LIST: &str = "It's back in the list of channels.";

/// The page's words once you're in `place` again.
fn again(place: &str) -> (String, Option<String>) {
    let title = format!("You're in {place} again");
    (title, Some(BACK_IN_THE_LIST.into()))
}

/// How it stands with a channel that went, while the page is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeptOutNow {
    Still(Option<OffsetDateTime>),
    /// It's listed again.
    Back,
    /// It isn't, for another reason.
    Gone,
}

/// The page in the place of a channel that went while you were in it.
pub(crate) struct ChannelGone {
    channel: ChannelId,
    went: Went,
    call_ended: bool,
    /// What you wrote in it and hadn't sent.
    unsent: String,
    copied: bool,
    /// The keyboard is still where it was, in a message box that isn't there.
    keyboard_left: bool,
}

/// The call you're in on this device, and the last one that ended without you leaving it.
#[derive(Debug, Default)]
pub(crate) struct LastCall {
    here: Option<ChannelId>,
    leaving: Option<ChannelId>,
    ended: Option<(ChannelId, Instant)>,
}

impl LastCall {
    /// You're in `here`'s call now, or in none.
    pub(crate) fn observe(&mut self, here: Option<ChannelId>, now: Instant) {
        if self.here == here {
            return;
        }
        if let Some(was) = std::mem::replace(&mut self.here, here)
            && self.leaving.take() != Some(was)
        {
            self.ended = Some((was, now));
        }
    }

    /// You're leaving the call yourself.
    pub(crate) fn leaving(&mut self) {
        self.leaving = self.here;
    }

    /// Whether you're leaving the call you were last seen in.
    pub(crate) fn is_leaving(&self) -> bool {
        self.leaving.is_some() && self.leaving == self.here
    }

    /// The channel whose call ended without you leaving it, just now or as its channel
    /// goes, if it's one that `went`.
    fn cut_off(&self, went: impl Fn(ChannelId) -> bool, now: Instant) -> Option<ChannelId> {
        let just = self
            .ended
            .filter(|(_, at)| now.duration_since(*at) < CALL_JUST_ENDED)
            .map(|(channel, _)| channel);
        self.here.into_iter().chain(just).find(|c| went(*c))
    }

    /// The channel whose call just ended without you leaving it, if that's because you
    /// may not join it any more; once.
    fn shut_out(
        &mut self,
        may_join: impl Fn(ChannelId) -> bool,
        now: Instant,
    ) -> Option<ChannelId> {
        let just = |(_, at): &(ChannelId, Instant)| now.duration_since(*at) < CALL_JUST_ENDED;
        let (channel, _) = self.ended.filter(just)?;
        if self.here.is_some() || may_join(channel) {
            return None;
        }
        self.ended = None;
        Some(channel)
    }
}

impl Shell {
    /// The lists were read again, and were `before`: if the open channel isn't in them
    /// any more, show that it went; say so too of one whose call you were in, or where you
    /// hadn't sent something.
    pub(crate) fn notice_gone(
        &mut self,
        before: &[WorkspaceView],
        known: impl Fn(ChannelId) -> bool,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        self.last_call.observe(self.client.voice_here(), now);
        let cut_off = self.last_call.cut_off(|c| !known(c), now);
        let open = self.channel.filter(|c| !known(*c));
        let edit = open.and_then(|c| Some((c, self.put_writing_away(c, cx)?)));
        let mut left = self.take_left_behind(before, edit, &known, cx);
        // What covers it may lead straight to another channel, so then a notice says it too.
        let covered = self.covered();
        let on_page = open.filter(|_| !covered);
        let kept_out = |c: ChannelId| self.client.kept_out(c);
        let kept: Vec<_> = (before.iter().flat_map(|w| &w.channels))
            .filter(|c| !known(c.id) && Some(c.id) != on_page)
            .filter_map(|c| Some((c.id, prose_name(c), kept_out(c.id)?.until)))
            .collect();
        if let Some(channel) = open {
            let was_room = self.client.was_room(channel);
            let kept_out = kept_out(channel).is_some();
            let here = left.iter().find(|l| l.channel == channel);
            let gone = ChannelGone {
                channel,
                went: Went::of(channel, was_room, kept_out, before, &self.workspaces),
                call_ended: cut_off == Some(channel),
                unsent: here.map(|l| l.text.clone()).unwrap_or_default(),
                copied: false,
                keyboard_left: true,
            };
            if !covered {
                left.retain(|l| l.channel != channel);
            }
            self.leave_place(cx);
            self.text_selection = None;
            self.found = None;
            self.forum = None;
            self.list = None;
            self.channel = None;
            self.gone = Some(gone);
        }
        let mut channels = before.iter().flat_map(|w| &w.channels);
        let call = channels.find(|c| cut_off == Some(c.id) && (covered || open != cut_off));
        let call_kept = kept.iter().any(|(c, ..)| cut_off == Some(*c));
        let places: Vec<_> = (kept.into_iter())
            .map(|(_, place, until)| (place, until))
            .collect();
        let why =
            told_briefly(&places, call_kept).or_else(|| call.map(|c| unsent::call_ended(&c.name)));
        if let Some(text) = unsent::notice(why, &left) {
            let longer = (!left.is_empty()).then_some(UNSENT_SHOWN_FOR);
            self.show_toast_for(text, None, longer, cx);
        }
    }

    /// The lists were read again: a channel that went and is there again opens again, where
    /// you were. Not while its page holds what you hadn't sent, nor one you were kept out of:
    /// then the page says that it's back.
    pub(crate) fn reopen_if_back(
        &mut self,
        known: impl Fn(ChannelId) -> bool,
        cx: &mut Context<Self>,
    ) {
        let back = self.gone.as_ref().filter(|gone| {
            known(gone.channel) && gone.unsent.is_empty() && !matches!(gone.went, Went::KeptOut(_))
        });
        if let Some(channel) = back.map(|gone| gone.channel) {
            self.show_channel(channel, cx);
        }
    }

    /// The call or the lists changed: if you were taken out of a call because only others
    /// may join it now, say so. The one's news may come before the other's.
    pub(crate) fn tell_if_shut_out(&mut self, cx: &mut Context<Self>) {
        // What a role tried out may join isn't what you may.
        if self.client.is_trying_out() {
            return;
        }
        let may_join = |c| self.client.may_use(c, ChannelUse::Join);
        let Some(channel) = self.last_call.shut_out(may_join, Instant::now()) else {
            return;
        };
        let line = format!(
            "You were taken out of {}: only some roles may join it now.",
            self.room_name(channel)
        );
        self.notify_disconnected(channel, line.clone(), cx);
        self.show_toast(line, None, cx);
    }

    /// Whether a page or a dialog is over the channel.
    fn covered(&self) -> bool {
        self.has_modal() || self.confirming.is_some() || self.page_open()
    }

    /// You ended the room `channel` yourself, so there's no doubt about what became of it.
    pub(crate) fn surely_ended(&mut self, channel: ChannelId) {
        if let Some(gone) = self.gone.as_mut().filter(|g| g.channel == channel) {
            gone.went = Went::Room;
        }
    }

    /// The page for a channel that went, until you choose another.
    pub(crate) fn render_gone(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // A dialog over it keeps the keyboard; after it, it's taken out of the message box.
        let covered = self.covered();
        let channel = self.gone.as_ref()?.channel;
        let kept_out = match self.client.kept_out(channel) {
            Some(kept) => KeptOutNow::Still(kept.until),
            None if self.workspace_of(channel).is_some() => KeptOutNow::Back,
            None => KeptOutNow::Gone,
        };
        let gone = self.gone.as_mut()?;
        // Beside For you the list has the keys, or gets them now.
        if !covered && std::mem::take(&mut gone.keyboard_left) && !self.keys_to_the_list(window, cx)
        {
            window.focus(&self.focus, cx);
        }
        let gone = self.gone.as_mut()?;
        let t = self.theme;
        let (title, detail) = gone.went.words(kept_out);
        let call = (gone.call_ended).then(|| "Your call there ended too.".to_owned());
        let hint = [detail, call].into_iter().flatten().collect::<Vec<_>>();
        let hint = (!hint.is_empty()).then(|| hint.join(" "));
        let said = match &hint {
            Some(hint) => format!("{title}. {hint}"),
            None => title.clone(),
        };
        let page = drawn_empty_state(Icon::Channel, title, hint.map(SharedString::from), &t)
            .id("channel-gone")
            .role(Role::Status)
            .aria_label(said);
        let unsent = (!gone.unsent.is_empty()).then(|| unsent_text(gone, &t, cx));
        Some(page.children(unsent).into_any_element())
    }
}

/// What you hadn't sent, with a button that copies it.
fn unsent_text(gone: &ChannelGone, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let c = t.colors;
    let label = if gone.copied { "Copied" } else { "Copy" };
    div()
        .mt(Theme::space(3))
        .w_full()
        .max_w(px(420.0))
        .flex()
        .flex_col()
        .items_start()
        .gap(Theme::space(2))
        .child(div().text_color(c.muted).child("You hadn't sent this:"))
        .child(
            div()
                .id("unsent-text")
                .role(Role::Group)
                .aria_label(format!("You hadn't sent this: {}", gone.unsent))
                .w_full()
                .max_h(px(200.0))
                .p(Theme::space(3))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .child(gone.unsent.clone())
                .scrolls(t),
        )
        .child(
            secondary_button("copy-unsent", label, t).on_click(cx.listener(|this, _, _, cx| {
                if let Some(gone) = &mut this.gone {
                    cx.write_to_clipboard(ClipboardItem::new_string(gone.unsent.clone()));
                    gone.copied = true;
                    cx.notify();
                }
            })),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_room_doesnt_claim_more_than_the_app_knows() {
        let (title, detail) = Went::PrivateRoom.words(KeptOutNow::Gone);
        assert_eq!(title, "You're no longer in this private room");
        assert!(detail.is_some_and(|d| d.contains("or you were taken out")));
    }

    #[test]
    fn a_call_you_may_not_join_any_more_is_told_once_it_ended() {
        let (room, start) = (ChannelId::new(), Instant::now());
        let in_it = || {
            let mut call = LastCall::default();
            call.observe(Some(room), start);
            call
        };
        let mut call = in_it();
        assert_eq!(call.shut_out(|_| false, start), None, "still there");
        call.observe(None, start);
        assert_eq!(call.shut_out(|_| true, start), None, "it ended otherwise");
        assert_eq!(call.shut_out(|_| false, start), Some(room));
        assert_eq!(call.shut_out(|_| false, start), None, "once");

        let mut call = in_it();
        call.observe(None, start);
        let later = start + CALL_JUST_ENDED;
        assert_eq!(call.shut_out(|_| false, later), None, "long ago");

        let mut call = in_it();
        call.leaving();
        call.observe(None, start);
        assert_eq!(call.shut_out(|_| false, start), None, "you left");

        let mut call = in_it();
        call.observe(Some(ChannelId::new()), start);
        assert_eq!(call.shut_out(|_| false, start), None, "you're in another");
    }

    #[test]
    fn a_call_cut_off_is_told_from_one_you_left() {
        let (room, other) = (ChannelId::new(), ChannelId::new());
        let start = Instant::now();
        let went = |c| c == room;
        let mut call = LastCall::default();
        call.observe(Some(room), start);
        assert_eq!(call.cut_off(went, start), Some(room), "not told yet");
        assert_eq!(call.cut_off(|c| c == other, start), None);
        call.observe(None, start);
        assert_eq!(call.cut_off(went, start), Some(room), "taken out first");
        assert_eq!(
            call.cut_off(went, start + CALL_JUST_ENDED),
            None,
            "long ago"
        );

        let mut call = LastCall::default();
        call.observe(Some(room), start);
        call.leaving();
        call.observe(None, start);
        assert_eq!(call.cut_off(went, start), None, "you left it");
    }
}
