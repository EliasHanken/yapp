//! The shell's side of the person menu (#144): a right-click on a message's author (name
//! or picture, in the channel or a thread), a one-to-one conversation in the sidebar,
//! someone in a voice list or on a call's stage, or a friend on the Friends page opens it at the pointer; the Menu key or ⇧F10 on the conversation's
//! sidebar row opens it under the row. It's the shared `ui::menu::ContextMenu`, as the
//! People page's and a channel's are. Authors and faces in a call have the keys too
//! (`by_keyboard`). It runs the everyday actions; Block asks first,
//! as the conversation's Block button does, and so does Remove friend
//! (`crate::friends::FriendAction`).

use gpui::{AnyElement, ClipboardItem, Context, MouseDownEvent, Pixels, Point, Window};
use yapp_domain::{ChannelId, UserId, WorkspaceId};
use yapp_protocol::http::UserDto;

use super::{
    PersonAction, Places, Talk, card_more_actions, everyday_actions, mention_text, person_menu,
    with_aside, with_channel, with_text,
};
use crate::calls::offers_call;
use crate::composer::ComposeTarget;
use crate::person_volume::volume_actions;
use crate::pop_out::Target;
use crate::profile_card::Opener;
use crate::sections::Part;
use crate::share_volume;
use crate::shell::Shell;
use crate::stage::{TileAction, TileId};
use crate::ui::menu::{Edge, MenuEvent};
use crate::voice_host::{VoiceAction, voice_actions};

/// What a person's menu hangs from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuPlace {
    /// Nothing: from a message's author or a call's face, it floats over the window.
    Window,
    /// The sidebar row of the one-to-one conversation with them.
    Conversation(ChannelId),
    /// Their row among the people in a voice room, in the sidebar.
    VoiceList(UserId),
    /// Their face in the box of your call.
    CallBox(UserId),
    /// The author's name on a message, or where it would be.
    Author(ComposeTarget, i64),
    /// The author's name at the top of the open thread.
    ThreadAuthor,
    /// Their tile on a call's stage, or what's large of theirs.
    Stage(UserId),
    /// Their small face beside the call's buttons, there while their camera is large too.
    SmallFace(UserId),
    /// The line in the side bar that they share a sound (`listen_together.rs`).
    Listening(UserId),
}

impl MenuPlace {
    /// What draws the row it hangs from, if it hangs from one.
    fn part(self) -> Option<Part> {
        match self {
            MenuPlace::Window => None,
            MenuPlace::Conversation(_)
            | MenuPlace::VoiceList(_)
            | MenuPlace::CallBox(_)
            | MenuPlace::Listening(_) => Some(Part::Sidebar),
            MenuPlace::Author(pane, _) => Some(Part::of(pane)),
            MenuPlace::ThreadAuthor => Some(Part::Side),
            MenuPlace::Stage(_) | MenuPlace::SmallFace(_) => Some(Part::Shell),
        }
    }
}

/// Whose menu is open, and where.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PersonMenuTarget {
    pub user: UserDto,
    pub place: MenuPlace,
    /// Opened from their profile card's More: it offers what the card has no button for.
    pub from_card: bool,
    /// Opened over their name in a page's text: it has the text's own menu in it.
    pub over_text: bool,
    /// The voice room to join them in, if there was one as the menu opened: joining opens
    /// your microphone, so it never turns up under the pointer later.
    pub join: Option<ChannelId>,
    /// Where they may be moderated: the open channel's workspace, for a message's author.
    pub workspace: Option<WorkspaceId>,
}

impl PersonMenuTarget {
    fn new(user: UserDto, place: MenuPlace) -> Self {
        PersonMenuTarget {
            user,
            place,
            from_card: false,
            over_text: false,
            join: None,
            workspace: None,
        }
    }
}

impl Shell {
    /// A right-click on `user`: open their menu at the pointer.
    pub(crate) fn open_person_menu(
        &mut self,
        user: UserDto,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.person_right_clicked(user, MenuPlace::Window, press, window, cx);
    }

    /// A right-click on `user`, who wrote a message in the open channel.
    pub(crate) fn author_right_clicked(
        &mut self,
        user: UserDto,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.author_target(user, MenuPlace::Window, cx);
        self.person_menu.right_clicked(target, press, window, cx);
        cx.notify();
    }

    /// A right-click on `user`, in the sidebar if `place` says so.
    pub(crate) fn person_right_clicked(
        &mut self,
        user: UserDto,
        place: MenuPlace,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.look_again_for_menu(user.id, cx);
        let target = self.menu_of(user, place);
        self.person_menu.right_clicked(target, press, window, cx);
        cx.notify();
    }

    /// A right-click on `user` somewhere that isn't a sidebar row (a friend on the
    /// Friends page): their menu at `at`, over the window.
    pub(crate) fn open_person_menu_at(
        &mut self,
        user: UserDto,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.look_again_for_menu(user.id, cx);
        let target = self.menu_of(user, MenuPlace::Window);
        self.person_menu.open_at(target, at, window, cx);
        cx.notify();
    }

    /// The same over their name in a page's text.
    pub(crate) fn open_person_menu_over_text(
        &mut self,
        user: UserDto,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.look_again_for_menu(user.id, cx);
        let target = PersonMenuTarget {
            over_text: true,
            ..self.menu_of(user, MenuPlace::Window)
        };
        self.person_menu.open_at(target, at, window, cx);
        cx.notify();
    }

    /// What opens the menu of `user` at `place` was clicked, a row or a ⋯ button: their menu
    /// at `at`, or none if it was open. `pressed_at`: where the mouse went down.
    pub(crate) fn person_clicked(
        &mut self,
        user: UserDto,
        place: MenuPlace,
        at: Point<Pixels>,
        pressed_at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.look_again_for_menu(user.id, cx);
        let target = self.menu_of(user, place);
        (self.person_menu).button_clicked_at(target, at, pressed_at, window, cx);
        cx.notify();
    }

    /// The ⋯ button on `user`'s row at `place`: their menu, from the row, or none if it was open.
    pub(crate) fn person_more(
        &mut self,
        user: UserDto,
        place: MenuPlace,
        click: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.look_again_for_menu(user.id, cx);
        let target = self.menu_of(user, place);
        self.person_menu.button_clicked(target, click, window, cx);
        cx.notify();
    }

    /// `user`'s profile card's More button: their menu there, over the window.
    pub(crate) fn open_card_more(
        &mut self,
        user: UserDto,
        at: Point<Pixels>,
        pressed_at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.look_again_for_menu(user.id, cx);
        let target = PersonMenuTarget {
            from_card: true,
            ..PersonMenuTarget::new(user, MenuPlace::Window)
        };
        (self.person_menu).button_clicked_at(target, at, pressed_at, window, cx);
        cx.notify();
    }

    /// The Menu key or ⇧F10 on `user`'s row in the sidebar.
    pub(crate) fn person_keyed(
        &mut self,
        user: UserDto,
        place: MenuPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.look_again_for_menu(user.id, cx);
        let target = self.menu_of(user, place);
        self.person_menu.keyed(target, window, cx);
        cx.notify();
    }

    /// `user`'s menu opens: how high they stand now decides what's in it.
    fn look_again_for_menu(&mut self, user: UserId, cx: &mut Context<Self>) {
        if let Some(workspace) = self.where_level_counts(user) {
            self.look_again_at(workspace, user, cx);
        }
        self.look_who_is_kept_out(cx);
    }

    /// The workspace where how high `user` stands decides what their menu offers: that of
    /// the voice room they're in, or else of the open channel, if you may keep people out.
    pub(crate) fn where_level_counts(&self, user: UserId) -> Option<WorkspaceId> {
        let room = self.client.voice_channel_of(user);
        let here = || self.channel.filter(|c| self.sees_kept_out(*c));
        self.workspace_of(room.or_else(here)?)
    }

    /// Whether Mention has somewhere to put the name: a channel or conversation is open
    /// and its composer is shown (not covered by the Friends or Requests page).
    fn can_mention(&self) -> bool {
        !self.fixture
            && !self.chat_put_away()
            && self.channel.is_some()
            && self
                .one_to_one()
                .is_none_or(|other| !self.client.is_blocked(other.id))
    }

    fn person_menu_chose(
        &mut self,
        event: MenuEvent<PersonAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        if let MenuEvent::Opened(action) = event {
            let user = self.person_menu.target().map(|target| target.user.id);
            if action == PersonAction::Voice(VoiceAction::MoveTo)
                && let Some(guest) = user.and_then(|user| self.guest(user))
            {
                self.prepare_rooms(guest.room, cx);
            }
            return;
        }
        // Where their tile can go opened beside it.
        if let MenuEvent::Chose(PersonAction::Tile(TileAction::Moves(_) | TileAction::Reactions)) =
            event
        {
            return;
        }
        // It stays, to throw some more.
        if let MenuEvent::Chose(PersonAction::Tile(tile @ TileAction::Throw(_))) = event
            && let Some(target) = self.person_menu.target()
        {
            let id = TileId::Person(target.user.id);
            return self.tile_does(id, tile, window, cx);
        }
        // Set in place: the menu stays, to go on until it sounds right.
        if let MenuEvent::Chose(PersonAction::Volume(volume)) = event
            && let Some(target) = self.person_menu.target()
        {
            self.client.set_person_volume(target.user.id, volume);
            return;
        }
        if let MenuEvent::Chose(PersonAction::ShareVolume(volume)) = event
            && let Some(target) = self.person_menu.target()
        {
            self.client.set_share_volume(target.user.id, volume);
            return;
        }
        // Where the menu was, for the card View profile opens beside it.
        let at = self.person_menu.point();
        let target = self.person_menu.close(window, cx);
        let (MenuEvent::Chose(action), Some(target)) = (event, target) else {
            return;
        };
        let PersonMenuTarget {
            user,
            place,
            workspace,
            ..
        } = target;
        match action {
            PersonAction::Pin(pin) => {
                if let MenuPlace::Conversation(channel) = place {
                    self.pin_conversation(channel, pin, cx)
                }
            }
            PersonAction::ViewProfile => {
                let at = at.unwrap_or_default();
                self.open_profile_card(user, Opener::Author, at, window, cx)
            }
            PersonAction::Message => self.leave_settings_then(window, cx, move |this, _, cx| {
                this.open_conversation_with(user.id, cx)
            }),
            PersonAction::Call => self.call_person(&user, cx),
            PersonAction::RingAgain(_) => self.ring_again(&user, cx),
            PersonAction::Tile(tile) => self.tile_does(TileId::Person(user.id), tile, window, cx),
            PersonAction::PopOut => self.pop_out(Target::Person(user.id), cx),
            PersonAction::PutBack => self.put_tile_back(Target::Person(user.id), cx),
            PersonAction::GoToTile => self.go_to_tile(Target::Person(user.id), cx),
            PersonAction::Join(room) => self.join_voice(room, cx),
            PersonAction::Wave(_) => self.wave_at(user.id, cx),
            PersonAction::Aside(aside) => self.aside_chose(aside, user.id, cx),
            PersonAction::Mention => {
                self.leave_settings_then(window, cx, move |this, window, cx| {
                    this.mention(&user, window, cx)
                })
            }
            PersonAction::CopyUsername => {
                cx.write_to_clipboard(ClipboardItem::new_string(user.username))
            }
            PersonAction::TheText => {
                if let Some(page) = self.docs_in_sight().cloned() {
                    page.update(cx, |p, cx| p.show_text_behind_name(window, cx));
                }
            }
            PersonAction::Friend(friend) => self.friend_action(friend, user, window, cx),
            PersonAction::Block => self.ask_to_block(&user, window, cx),
            PersonAction::Unblock => self.toggle_block(user.id, cx),
            PersonAction::MuteSounds => self.hear_sounds_of(user.id, false, cx),
            PersonAction::UnmuteSounds => self.hear_sounds_of(user.id, true, cx),
            PersonAction::Voice(action) => self.voice_chose(action, &user, window, cx),
            PersonAction::KeepOut => {
                if let Some((channel, name)) = self.keeps_out_of(user.id, place) {
                    self.ask_to_keep_out(user, channel, name, window, cx);
                }
            }
            PersonAction::LetBackIn => {
                if let Some((channel, name, _)) = self.kept_out_of(user.id, place) {
                    self.let_back_into(user, channel, name, cx);
                }
            }
            PersonAction::KeepOutFor => {
                if let Some((channel, name, term)) = self.kept_out_of(user.id, place) {
                    self.ask_how_long(user, channel, name, term, window, cx);
                }
            }
            PersonAction::MuteForMe(mute) => {
                let volume = self.client.person_volume(user.id).muted(mute);
                self.client.set_person_volume(user.id, volume);
            }
            PersonAction::Listen(on) => self.hear_sound_of(user.id, on, cx),
            PersonAction::AnotherSound => self.open_sound_picker(window, cx),
            PersonAction::StopSound => self.stop_only_sound(cx),
            PersonAction::QuieterShares(on) => self.client.set_quieter_shares(on),
            // Handled above.
            PersonAction::Volume(_) | PersonAction::ShareVolume(_) => {}
            PersonAction::SetRole(_)
            | PersonAction::TimeOut
            | PersonAction::Remove
            | PersonAction::Ban => {
                if let Some(workspace) = workspace {
                    self.moderate(action, user, workspace, window, cx)
                }
            }
            // Only the People page offers these.
            PersonAction::Report | PersonAction::Roles => {}
        }
    }

    /// Something was chosen to do with `user` in the voice room they're in; if they've
    /// left it, or you may no longer, there's nothing to do.
    fn voice_chose(
        &mut self,
        action: VoiceAction,
        user: &UserDto,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if action == VoiceAction::SendOut {
            return self.chose_to_send_out(user, window, cx);
        }
        let Some(room) = self.guest(user.id).map(|guest| guest.room) else {
            return;
        };
        let Some(workspace) = self.workspace_of(room) else {
            return;
        };
        match action {
            VoiceAction::Room(to) => self.move_person(user, room, to, cx),
            VoiceAction::Disconnect => self.ask_to_disconnect(user, room, window, cx),
            VoiceAction::MuteFor(minutes) => self.mute_for_everyone(user, workspace, minutes, cx),
            VoiceAction::Unmute => self.unmute_for_everyone(user, workspace, cx),
            // They have submenus, or it's done above.
            VoiceAction::MoveTo | VoiceAction::Mute | VoiceAction::SendOut => {}
        }
    }

    /// Muting the sounds of someone in your call, or unmuting them wherever they are.
    fn sounds_action(&self, user: UserId) -> Option<PersonAction> {
        let client = &self.client;
        if user == client.user_id() || !client.server_has_soundboard() {
            return None;
        }
        if client.soundboard_prefs().muted.contains(&user) {
            return Some(PersonAction::UnmuteSounds);
        }
        let here = client.voice_here();
        let with_you = here.is_some() && client.voice_channel_of(user) == here;
        // Muted for you, nothing of them is heard anyway.
        let heard = !client.person_volume(user).is_silent();
        (with_you && heard).then_some(PersonAction::MuteSounds)
    }

    fn hear_sounds_of(&mut self, user: UserId, hear: bool, cx: &mut Context<Self>) {
        if let Err(e) = self.client.hear_sounds_of(user, hear) {
            self.show_toast(crate::errors::user_message(&e, "this device"), None, cx);
        }
    }

    /// Put `@username` at the caret of the composer you're writing in, and the caret
    /// there.
    fn mention(&mut self, user: &UserDto, window: &mut Window, cx: &mut Context<Self>) {
        let target = match self.composer(self.writing_in()) {
            Some(_) => self.writing_in(),
            None => crate::composer::ComposeTarget::Channel,
        };
        let Some(composer) = self.composer(target) else {
            return;
        };
        composer.input.update(cx, |input, cx| {
            let before = &input.text()[..input.selection().start];
            let text = mention_text(before, &user.username);
            input.insert(&text, cx);
        });
        self.focus_composer_of(target, window, cx);
    }

    /// Whether what the open menu hangs from has gone: they left voice or this workspace's
    /// rooms, the conversation did, or the message was deleted or its thread closed.
    pub(crate) fn person_menu_lost_its_row(&mut self) -> bool {
        match self.person_menu.target().map(|target| target.place) {
            None | Some(MenuPlace::Window) => false,
            Some(MenuPlace::Author(pane, local_id)) => !self.names_author_of(pane, local_id),
            Some(MenuPlace::ThreadAuthor) => {
                let root = self.thread.as_ref().and_then(|t| t.root_row.as_ref());
                root.is_none_or(|root| root.deleted)
            }
            Some(MenuPlace::Stage(user) | MenuPlace::SmallFace(user)) => !self.is_on_stage(user),
            Some(MenuPlace::Listening(user)) => {
                !self.sharers().iter().any(|sharer| sharer.user == user)
            }
            Some(MenuPlace::CallBox(user)) => {
                let call = self.client.my_voice_channel();
                call.is_none() || self.client.voice_channel_of(user) != call
            }
            Some(MenuPlace::Conversation(id)) => !self.directs.iter().any(|d| d.id == id),
            Some(MenuPlace::VoiceList(user)) => {
                let room = self.client.voice_channel_of(user);
                let shown = self.workspaces.get(self.ws_ix);
                let mut rooms = shown.into_iter().flat_map(|w| &w.channels);
                !rooms.any(|c| Some(c.id) == room)
            }
        }
    }

    /// Call as `part` is about to be drawn: a menu that hangs from a row there closes after
    /// it if the row wasn't drawn (it scrolled out of sight). Not as the window is: a
    /// section that didn't change isn't drawn again, and neither is a menu in it.
    pub(crate) fn close_person_menu_unless_drawn(
        &mut self,
        part: Part,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let place = self.person_menu.target().map(|target| target.place);
        if place.and_then(MenuPlace::part) != Some(part) {
            return;
        }
        self.person_menu.to_be_drawn();
        cx.defer_in(window, |this, window, cx| {
            if this.person_menu.close_unseen(window, cx) {
                cx.notify();
            }
        });
    }

    /// Whether `pane` still has the message `local_id`, and says who wrote it: a deleted one
    /// kept for its thread doesn't.
    fn names_author_of(&mut self, pane: ComposeTarget, local_id: i64) -> bool {
        let Some(list) = self.list_of(pane) else {
            return false;
        };
        let at = list.view.position_of(local_id).ok().flatten();
        at.and_then(|ix| list.row(ix))
            .is_some_and(|row| !row.deleted)
    }

    /// The voice room `user` is in, if you may join them there, and what that says: "Join
    /// Lounge".
    fn room_to_join(&self, user: UserId) -> Option<(ChannelId, String)> {
        let (room, name) = self.voice_room_of(user)?;
        let offered = user != self.client.user_id() && self.joinable(room);
        offered.then(|| {
            let words = match self.client.my_voice_channel() {
                Some(seat) if seat == room => format!("Join {name} here"),
                Some(_) => format!("Switch to {name}"),
                None => format!("Join {name}"),
            };
            (room, words)
        })
    }

    /// `user`'s menu at `place`, with what there is as it opens.
    pub(super) fn menu_of(&self, user: UserDto, place: MenuPlace) -> PersonMenuTarget {
        PersonMenuTarget {
            join: self.room_to_join(user.id).map(|(room, _)| room),
            ..PersonMenuTarget::new(user, place)
        }
    }

    /// Whether `target`'s menu has how loud they are for you: for anyone else in voice,
    /// a room you aren't in too (you may be about to join). Their card is about more than
    /// voice, so More has it only while you share a call.
    fn offers_volume(&self, target: &PersonMenuTarget) -> bool {
        let user = target.user.id;
        let room = self.client.voice_channel_of(user);
        user != self.client.user_id()
            && room.is_some()
            && (!target.from_card || room == self.client.my_voice_channel())
    }

    /// How the connection of someone on your call's stage is, for the end of the menu
    /// their tile opens.
    fn connection_line(&self, target: &PersonMenuTarget) -> Option<String> {
        let on_a_tile = matches!(
            target.place,
            MenuPlace::Window | MenuPlace::Stage(_) | MenuPlace::SmallFace(_)
        );
        if !on_a_tile || target.from_card || target.workspace.is_some() {
            return None;
        }
        let connection = self.call_figures.stage.as_ref()?.of(target.user.id)?;
        Some(connection.in_menu())
    }

    /// The open menu, if it hangs from `place` (a sidebar row must be `relative`).
    pub(crate) fn render_person_menu(
        &self,
        place: MenuPlace,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let target = self.person_menu.target().filter(|t| t.place == place)?;
        let user = &target.user;
        let blocked = self.client.is_blocked(user.id);
        let (me, can_mention) = (self.client.user_id(), self.can_mention());
        let friend = self.friend_state_for(user);
        let joins = self
            .room_to_join(user.id)
            .filter(|(room, _)| target.join == Some(*room));
        let talk = Talk {
            call: offers_call(&self.client, user),
            join: joins.as_ref().map(|(room, _)| *room),
            wave: self.wave_to_offer(user.id),
        };
        let mut actions = match target.from_card {
            true => card_more_actions(me, user, blocked, can_mention, friend),
            false => everyday_actions(me, user, blocked, can_mention, friend, talk),
        };
        if target.over_text {
            actions = with_text(actions);
        }
        if self.offers_volume(target) {
            let [volume, mute] = volume_actions(self.client.person_volume(user.id));
            actions.push(volume);
            // Not beside Join: you don't hear them yet, and the slider goes to nothing.
            actions.extend(talk.join.is_none().then_some(mute));
        }
        if let Some(aside) = self.aside_action(user.id) {
            actions = with_aside(actions, aside);
        }
        let volume = self.client.share_volume(user.id);
        let quieter = self.client.quieter_shares();
        let watched = self.client.watched_shares().contains(&user.id.into());
        let sharer = self.sharers().into_iter().find(|s| s.user == user.id);
        match sharer {
            Some(sharer) => {
                let hears = sharer.heard || watched;
                actions.push(PersonAction::Listen(!sharer.heard));
                if hears {
                    actions.extend(share_volume::actions(volume, quieter));
                }
            }
            None if watched => actions.extend(share_volume::actions(volume, quieter)),
            None => {}
        }
        if user.id == me && self.shares_only_sound() {
            actions.extend([PersonAction::AnotherSound, PersonAction::StopSound]);
        }
        actions.extend(self.sounds_action(user.id));
        let pop_out = self.pop_out_actions(user.id).iter().copied();
        match place {
            // Opened from the tile itself, what can be done with that comes first.
            MenuPlace::Stage(_) | MenuPlace::SmallFace(_) => {
                let tile = self.brings(TileId::Person(user.id));
                let rows = tile.into_iter().flat_map(|tile| tile.rows()).flatten();
                let tile = rows.map(PersonAction::Tile).chain(pop_out);
                let again = self.may_ring_again(user.id).map(PersonAction::RingAgain);
                actions.splice(0..0, tile.chain(again));
            }
            _ => actions.extend(pop_out),
        }
        let guest = self.guest(user.id);
        actions.extend(guest.iter().flat_map(voice_actions));
        let keeps_out = self.keeps_out_of(user.id, target.place);
        if let Some(workspace) = target.workspace {
            actions.extend(self.may_moderate(user, workspace));
        }
        if keeps_out.is_some() {
            let kept_out = self.kept_out_of(user.id, target.place).is_some();
            actions = with_channel(actions, kept_out);
        }
        if let MenuPlace::Conversation(channel) = place
            && let Some(pin) = self.offers_pin(channel)
        {
            actions.insert(0, PersonAction::Pin(pin));
        }
        let here = keeps_out.as_ref().map(|(_, name)| name.as_str());
        let rooms = guest.map(|guest| self.rooms_for(user.id, guest.room));
        let places = Places {
            here,
            join: joins.map(|(_, words)| words.into()).unwrap_or_default(),
            rooms: rooms.unwrap_or_default(),
        };
        let mut menu = person_menu(user, &actions, &places);
        if let Some(line) = self.heard_by(user.id).map(|by| by.words(None)) {
            menu = menu.separator().note(line, self.theme.colors.muted);
        }
        // The number behind the sign on their tile.
        if let Some(line) = self.connection_line(target) {
            menu = menu.separator().note(line, self.theme.colors.muted);
        }
        let edge = match place {
            MenuPlace::Author(..)
            | MenuPlace::ThreadAuthor
            | MenuPlace::Stage(_)
            | MenuPlace::SmallFace(_) => Edge::Left,
            _ => Edge::Right,
        };
        self.person_menu.render_along(
            edge,
            menu,
            |this: &mut Self| &mut this.person_menu,
            |this, event, window, cx| this.person_menu_chose(event, window, cx),
            &self.theme,
            cx,
        )
    }
}
