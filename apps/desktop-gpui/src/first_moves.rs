//! What an empty channel or conversation shows in place of its messages: a line on what
//! goes there, and the one or two things to do about it. Which ones is plain data
//! ([`moves`]): only what you may do there, and gone with the first message.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use yapp_client_core::SendOptions;
use yapp_client_core::cache::Timeline;
use yapp_domain::{ChannelKind, ChannelMedium, Power, Seq};

use crate::first_day::{Follows, ways};
use crate::icons::Icon;
use crate::running::RunPage;
use crate::settings::SettingsTab;
use crate::settings::find::Found;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::secondary_button;
use crate::ui::empty_state::{empty_state, low_empty_state, moves_row};
use crate::ui::waiting::shapes::{self, coming};
use crate::voice;
use crate::workspace_icon::picture_of;

#[cfg(test)]
mod tests;

/// What "Say hello" sends.
const HELLO: &str = "👋";

/// The empty place on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// A channel everyone in the workspace can read.
    Channel,
    PrivateChannel,
    /// What's written beside a voice room's call.
    VoiceRoom,
    Conversation,
    /// It has messages, which aren't on this device yet.
    Arriving,
    /// A workspace in which you can see no channel.
    NoChannels,
    /// Nothing is open.
    Nothing,
}

/// Something to do about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Move {
    InvitePeople,
    /// To the private channel.
    AddPeople,
    SayHello,
    /// To your profile, which has none.
    AddPicture,
    /// To the workspace's icon.
    AddIconPicture,
    NewChannel,
}

/// What decides which moves are yours.
#[derive(Debug, Clone, Copy)]
struct Facts {
    place: Place,
    /// You're an owner or admin here.
    manages: bool,
    /// Nothing keeps you from writing here (rules to agree to, a time-out, a block).
    may_write: bool,
    has_picture: bool,
    /// It's the first channel of a workspace whose icon you may change and has no picture.
    may_add_icon: bool,
}

/// The moves to offer, the likeliest first: two at most.
fn moves(f: &Facts) -> Vec<Move> {
    use Move::*;
    let hello = f.may_write.then_some(SayHello);
    let picture = (!f.has_picture).then_some(AddPicture);
    let offered = match (f.place, f.manages) {
        (Place::Channel, true) if f.may_add_icon => [Some(InvitePeople), Some(AddIconPicture)],
        (Place::Channel, true) => [Some(InvitePeople), hello],
        (Place::PrivateChannel, true) => [Some(AddPeople), hello],
        (Place::Channel | Place::PrivateChannel, false) => [hello, picture],
        (Place::VoiceRoom | Place::Conversation, _) => [hello, None],
        (Place::NoChannels, true) => [Some(NewChannel), None],
        (Place::NoChannels, false) | (Place::Arriving | Place::Nothing, _) => [None, None],
    };
    offered.into_iter().flatten().collect()
}

impl Move {
    fn label(self) -> &'static str {
        match self {
            Move::InvitePeople => "Invite people",
            Move::AddPeople => "Add people",
            Move::SayHello => "Say hello",
            Move::AddPicture => "Add your picture",
            Move::AddIconPicture => "Add a picture",
            Move::NewChannel => "New channel",
        }
    }
}

impl Shell {
    /// In place of the messages, while there are none.
    pub(crate) fn render_no_messages(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let place = self.empty_place();
        if let (Place::Arriving, Some(channel)) = (place, self.channel)
            && self.is_hearing()
        {
            let id = SharedString::from(format!("messages-of-{channel}"));
            let many = self.newest_told().get();
            let many = usize::try_from(many).unwrap_or(usize::MAX);
            let shape = move |t: &Theme| shapes::messages(many, t);
            return coming(id, "Loading messages…", shape, &self.theme).into_any_element();
        }
        let (glyph, title, hint) = self.words_for(place);
        let facts = Facts {
            place,
            manages: self
                .workspaces
                .get(self.ws_ix)
                .is_some_and(|w| w.standing.may(Power::ManageChannels)),
            may_write: self.composer_note(cx).is_none(),
            has_picture: self.client.user().avatar.is_some(),
            may_add_icon: self.may_add_icon(),
        };
        // A fixture has no server to do any of it with.
        let offered = match self.fixture {
            true => Vec::new(),
            false => moves(&facts),
        };
        let theme = self.theme;
        let buttons = offered.into_iter().map(|m| {
            secondary_button(m.label(), m.label(), &theme)
                .debug_selector(move || format!("move-{}", m.label()))
                .on_click(cx.listener(move |this, _, window, cx| this.make_move(m, window, cx)))
        });
        let buttons = moves_row(buttons);
        let new_here = self.render_new_here(cx);
        let words = match self.call_stage_in_view() {
            false => empty_state(glyph, title.clone(), Some(hint.clone().into()), &theme),
            true => low_empty_state(title.clone(), Some(hint.clone().into()), &theme),
        };
        // What there's no room for is scrolled to: the composer under it keeps its place.
        let area = div()
            .id("no-messages")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .debug_selector(|| "no-messages".into())
            .role(Role::Status)
            .aria_label(title);
        let page = words
            .flex_basis(gpui::auto())
            .flex_shrink_0()
            .children(buttons)
            .children(new_here);
        Follows { area, page, theme }.into_any_element()
    }

    /// In the first channel of a community that's yours: how to talk there, and how to find your
    /// way. Not under a call's stage, where there's little height.
    fn render_new_here(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let community = self.workspaces.get(self.ws_ix)?;
        let first = community.channels.first().map(|first| first.id);
        let yours = community.standing.role() == yapp_domain::Role::Owner && first == self.channel;
        if !yours || self.fixture || self.call_stage_in_view() {
            return None;
        }
        let t = self.theme;
        let talk = ways::talk(&self.client, community.id, &ways::rooms_of(community));
        let talk = talk.map(|talk| {
            let room = talk.room();
            let go = cx.listener(move |this, _, window, cx| match room {
                Some(room) => this.select_channel(room, cx),
                None => this.start_room(false, window, cx),
            });
            talk.line(talk.button(&t).on_click(go), &t)
        });
        let search = ways::search_button(&t)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_search(window, cx)));
        let lines = div()
            .id("new-here")
            .role(Role::List)
            .aria_label("New to YAPP?")
            .w_full()
            .max_w(px(560.0))
            .mt(Theme::space(4))
            .children(talk)
            .child(ways::find_your_way(search, &t));
        Some(lines.into_any_element())
    }

    fn may_add_icon(&self) -> bool {
        let Some(workspace) = self.workspaces.get(self.ws_ix) else {
            return false;
        };
        self.client.server_has_looks()
            && workspace.standing.may(Power::ChangeLook)
            && workspace.channels.first().map(|first| first.id) == self.channel
            && picture_of(&self.client.look(workspace.id)).is_none()
    }

    fn empty_place(&self) -> Place {
        if self.channel.is_none() {
            let none = self.channels_in_workspace().is_empty() && !self.workspaces.is_empty();
            return if none {
                Place::NoChannels
            } else {
                Place::Nothing
            };
        }
        if let Some(ch) = self.current_channel() {
            return match (ch.medium, ch.kind) {
                _ if ch.contiguous_seq < ch.latest_seq => Place::Arriving,
                (ChannelMedium::Voice, _) => Place::VoiceRoom,
                (_, ChannelKind::Private) => Place::PrivateChannel,
                _ => Place::Channel,
            };
        }
        match self.newest_told() > Seq::ZERO {
            true => Place::Arriving,
            false => Place::Conversation,
        }
    }

    /// The newest message the server told of in the open chat, which has no more than that.
    fn newest_told(&self) -> Seq {
        let channel = self.current_channel().map(|ch| ch.latest_seq);
        let direct = || self.directs.iter().find(|d| Some(d.id) == self.channel);
        channel
            .or_else(|| direct().map(|d| d.latest_seq))
            .unwrap_or(Seq::ZERO)
    }

    /// Its icon, title and line.
    fn words_for(&self, place: Place) -> (Icon, String, String) {
        let workspace = self.workspaces.get(self.ws_ix);
        let workspace = workspace.map_or("", |w| &w.name);
        let name = self.current_channel().map(voice::prose_name);
        let name = name.unwrap_or_else(|| self.current_title());
        let (glyph, title, hint) = match place {
            Place::Channel => (
                Icon::Channel,
                format!("This is {name}"),
                format!("Everyone in {workspace} can read and write here."),
            ),
            Place::PrivateChannel => (
                Icon::PrivateChannel,
                format!("This is {name}"),
                "Only people added to it can read and write here.".to_owned(),
            ),
            Place::VoiceRoom => (
                Icon::Voice,
                format!("Nothing written in {name} yet"),
                "Links and notes for the call go here.".to_owned(),
            ),
            Place::Conversation => (
                Icon::NewMessage,
                format!("This is the start of your conversation with {name}"),
                "Nobody else is in it.".to_owned(),
            ),
            Place::Arriving => (
                Icon::Pending,
                "No messages to show yet".to_owned(),
                "They come once you're back online.".to_owned(),
            ),
            Place::NoChannels => (
                Icon::Channel,
                "No channels yet".to_owned(),
                match self.workspaces.get(self.ws_ix) {
                    Some(w) if w.standing.may(Power::ManageChannels) => {
                        "People write to each other in channels.".to_owned()
                    }
                    _ => format!("An owner or admin of {workspace} can make one."),
                },
            ),
            Place::Nothing => (
                Icon::Channel,
                "No channel selected".to_owned(),
                "Pick one on the left.".to_owned(),
            ),
        };
        (glyph, title, hint)
    }

    fn make_move(&mut self, chosen: Move, window: &mut Window, cx: &mut Context<Self>) {
        match (chosen, self.channel) {
            (Move::InvitePeople | Move::AddPeople, Some(channel)) => {
                self.open_members_for(channel, true, window, cx)
            }
            (Move::SayHello, Some(_)) => self.say_hello(window, cx),
            (Move::AddPicture, _) => {
                let card = Found::on(SettingsTab::Profile, "Your card");
                self.open_setting(card, window, cx)
            }
            (Move::AddIconPicture, _) => {
                if let Some(run) = self.open_run(self.ws_ix, RunPage::Look, window, cx) {
                    run.update(cx, |run, cx| run.add_icon_picture(window, cx));
                }
            }
            (Move::NewChannel, _) => self.new_channel(window, cx),
            (Move::InvitePeople | Move::AddPeople | Move::SayHello, None) => {}
        }
    }

    /// Send a wave to the open channel, as its first message: with Undo, as anything you
    /// send, and leaving what you've begun to write alone.
    fn say_hello(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else {
            return;
        };
        // One at a time, until it's among the messages and the button is gone.
        let said = self.list.as_ref().is_some_and(|l| l.len() > 0);
        if said || !self.saying_hello.insert(channel) {
            return;
        }
        // The button goes with the first message, and the keys with it.
        self.focus_composer(window, cx);
        let options = SendOptions {
            hold: self.client.undo_send().hold(),
            ..SendOptions::default()
        };
        let client = self.client.clone();
        let sent = async move { client.send_with(channel, HELLO, Vec::new(), options).await };
        let job = self.rt.spawn(sent);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.saying_hello.remove(&channel);
                match result {
                    Ok(Ok(queued)) => {
                        if this.channel == Some(channel) {
                            this.refresh_list();
                        }
                        if let Some(until) = queued.undo_until {
                            let timeline = Timeline::Channel(channel);
                            this.offer_undo_send(timeline, queued.message, until, None, cx);
                        }
                    }
                    Ok(Err(e)) => this.show_failure(Some("Not queued"), &e, cx),
                    Err(e) => this.show_problem(format!("Not queued: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
