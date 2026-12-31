//! Doing it: move, disconnect, mute for everyone, each said in a toast (a `Status` for
//! screen readers).

use std::rc::Rc;

use gpui::{Context, Window};
use yapp_client_core::{ClientError, VoicePowers};
use yapp_domain::{ChannelId, ChannelMedium, ChannelUse, UserId, WorkspaceId};
use yapp_protocol::http::UserDto;

use super::{
    CantTake, Guest, RoomFor, cant_take, moved_line, mute_length, send_out, sent_out_line,
};
use crate::blocking::shown_name;
use crate::confirm::{Confirmation, asks};
use crate::errors;
use crate::member_roles::LevelHere;
use crate::shell::Shell;
use crate::ui::toast::OnUndo;

impl Shell {
    /// What you may do with `user` in the voice room they're in; `None` if that's
    /// nothing, they're in none you can see, or how high they stand isn't known yet.
    pub(crate) fn guest(&self, user: UserId) -> Option<Guest> {
        if user == self.client.user_id() {
            return None;
        }
        let seat = self.client.voice_channel_of(user);
        let bot = seat.is_none() && self.bots_that_play().contains(&user);
        let room = match bot {
            true => self.client.voice_here(),
            false => seat,
        }?;
        let workspace = self.workspace_of(room)?;
        let LevelHere::Known(level) = self.member_roles.level_here(workspace, user) else {
            return None;
        };
        let mut powers = self.client.voice_powers(workspace, level);
        if bot {
            (powers.move_to, powers.mute) = (false, false);
        }
        let seat = self.client.voice_in(room);
        let muted = seat.iter().any(|s| s.user_id == user && s.muted_by_staff);
        (powers != VoicePowers::default()).then_some(Guest {
            user,
            room,
            powers,
            muted,
            bot,
        })
    }

    /// The bots that play in your call and that you may send out of it, also those you blocked:
    /// everyone else still hears them.
    pub(crate) fn bots_to_send_out(&self) -> Vec<UserId> {
        let mut bots = self.bots_that_play();
        bots.retain(|bot| {
            let guest = self.guest(*bot);
            guest.is_some_and(|guest| guest.bot && guest.powers.disconnect)
        });
        bots
    }

    /// The @username of `bot`, if another that plays has the same name, or one that looks the
    /// same in a row.
    pub(crate) fn username_to_tell(&self, bot: UserId) -> Option<String> {
        let row = |user| send_out(&self.name_in_call(user)).to_lowercase();
        let (own, mut others) = (row(bot), self.bots_that_play().into_iter());
        if !others.any(|other| other != bot && row(other) == own) {
            return None;
        }
        let username = self.person_in_call(bot).username;
        (!username.is_empty()).then(|| format!("@{username}"))
    }

    /// `room`'s name.
    pub(crate) fn room_name(&self, room: ChannelId) -> String {
        match self.call_name(room) {
            name if name.is_empty() => "another room".into(),
            name => name,
        }
    }

    /// The voice rooms of the workspace `from` is in, as places to move `user` to.
    pub(crate) fn rooms_for(&self, user: UserId, from: ChannelId) -> Vec<RoomFor> {
        let workspace = (self.workspaces.iter()).find(|w| w.channels.iter().any(|c| c.id == from));
        let rooms = workspace.into_iter().flat_map(|w| &w.channels);
        rooms
            .filter(|ch| ch.medium == ChannelMedium::Voice)
            .map(|ch| {
                let inside = self.client.voice_in(ch.id).len();
                let sees = self.may_see_room(ch.id, ch.kind, user);
                let cant = cant_take(ch.id, from, inside, sees);
                RoomFor {
                    channel: ch.id,
                    name: ch.name.clone(),
                    cant: cant.or_else(|| self.not_you(ch.id, user)),
                }
            })
            .collect()
    }

    /// Whether `user` is you, and `room` is for others to join. Of someone else only the
    /// server knows.
    fn not_you(&self, room: ChannelId, user: UserId) -> Option<CantTake> {
        let closed = user == self.client.user_id() && !self.client.may_use(room, ChannelUse::Join);
        closed.then_some(CantTake::NotYou)
    }

    /// Have what [`Self::rooms_for`] says ready: whose the private rooms beside `from`
    /// are.
    pub(crate) fn prepare_rooms(&mut self, from: ChannelId, cx: &mut Context<Self>) {
        let workspace = (self.workspaces.iter()).find(|w| w.channels.iter().any(|c| c.id == from));
        let private: Vec<ChannelId> = workspace
            .into_iter()
            .flat_map(|w| &w.channels)
            .filter(|ch| ch.medium == ChannelMedium::Voice)
            .filter(|ch| ch.kind != yapp_domain::ChannelKind::Public && ch.id != from)
            .map(|ch| ch.id)
            .collect();
        self.load_room_members(private, cx);
    }

    /// Who the people in voice are to you decides what you may do with them: fetch the
    /// roles of those in voice in the open workspace, if you may do anything there.
    pub(crate) fn load_roles_in_voice(&mut self, cx: &mut Context<Self>) {
        // The bots that play in your call, wherever that is.
        let bots = self.bots_that_play();
        let call = self.client.voice_here();
        if let Some(there) = call.and_then(|call| self.workspace_of(call))
            && !bots.is_empty()
            && self.client.voice_powers(there, None) != VoicePowers::default()
        {
            self.load_roles_of(there, &bots, cx);
        }
        let Some(workspace) = self.workspaces.get(self.ws_ix) else {
            return;
        };
        let me = self.client.user_id();
        let there: Vec<UserId> = (workspace.channels.iter())
            .filter(|ch| ch.medium == ChannelMedium::Voice)
            .flat_map(|ch| self.client.voice_in(ch.id))
            .map(|seat| seat.user_id)
            .filter(|user| *user != me)
            .collect();
        // Someone who isn't a member any more is the least of people to act on.
        let any = self.client.voice_powers(workspace.id, None) != VoicePowers::default();
        if any {
            self.load_roles_of(workspace.id, &there, cx);
        }
    }

    /// Move `user` from the voice room `from` to `to`.
    pub(crate) fn move_person(
        &mut self,
        user: &UserDto,
        from: ChannelId,
        to: ChannelId,
        cx: &mut Context<Self>,
    ) {
        let (client, id) = (self.client.clone(), user.id);
        let (name, room) = (shown_name(user).to_owned(), self.room_name(to));
        let what = format!("{name} wasn't moved");
        let job = async move { client.move_in_voice(id, from, to).await };
        self.host_job(job, what, cx, move |this, outcome, cx| {
            this.show_toast(moved_line(&name, &room, outcome), None, cx);
        });
    }

    /// End `user`'s place in the voice room `room`, once you've said yes.
    pub(crate) fn ask_to_disconnect(
        &mut self,
        user: &UserDto,
        room: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (id, name, place) = (user.id, shown_name(user).to_owned(), self.room_name(room));
        let ask = asks::disconnect_from_voice(&name, &place);
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            let client = this.client.clone();
            let (name, place) = (name.clone(), place.clone());
            let job = async move {
                match client.disconnect_from_voice(id, room).await {
                    Ok(()) => Ok(true),
                    Err(ClientError::NotFound) => Ok(false),
                    Err(e) => Err(e),
                }
            };
            let what = format!("{name} wasn't disconnected");
            this.host_job(job, what, cx, move |this, done, cx| {
                let line = match done {
                    true => format!("Disconnected {name} from {place}"),
                    false => format!("{name} had already left {place}"),
                };
                this.show_toast(line, None, cx);
            });
        });
        self.ask(confirmation, window, cx);
    }

    /// You chose to send `bot` out of your call. If you may no longer, or it has left since the
    /// menu opened, that's said.
    pub(crate) fn chose_to_send_out(
        &mut self,
        bot: &UserDto,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let guest = self.guest(bot.id).filter(|guest| guest.powers.disconnect);
        if let Some(guest) = guest {
            return self.ask_to_send_out(bot, guest.room, window, cx);
        }
        let name = shown_name(bot);
        let line = match self.client.voice_here() {
            Some(call) if !self.bots_that_play().contains(&bot.id) => {
                sent_out_line(name, &self.room_name(call), false)
            }
            _ => format!("You can't send {name} out of the call any more"),
        };
        self.show_toast(line, None, cx);
    }

    /// Send the bot `user` out of `room`, where it plays, once you've said yes.
    fn ask_to_send_out(
        &mut self,
        user: &UserDto,
        room: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (id, name, place) = (user.id, shown_name(user).to_owned(), self.room_name(room));
        let username = self.username_to_tell(id);
        let ask = asks::send_bot_out(&name, username.as_deref(), &place);
        // What tells it from the other is also what the toast says.
        let name = username.unwrap_or(name);
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            let client = this.client.clone();
            let (name, place) = (name.clone(), place.clone());
            let job = async move {
                match client.disconnect_from_voice(id, room).await {
                    Ok(()) => Ok(true),
                    Err(ClientError::NotFound) => Ok(false),
                    Err(e) => Err(e),
                }
            };
            let what = format!("{name} wasn't sent out");
            this.host_job(job, what, cx, move |this, done, cx| {
                this.show_toast(sent_out_line(&name, &place, done), None, cx);
            });
        });
        self.ask(confirmation, window, cx);
    }

    /// Mute `user` for everyone in `workspace`'s voice rooms for `minutes`; a toast
    /// offers Undo.
    pub(crate) fn mute_for_everyone(
        &mut self,
        user: &UserDto,
        workspace: WorkspaceId,
        minutes: u32,
        cx: &mut Context<Self>,
    ) {
        let (client, id) = (self.client.clone(), user.id);
        let person = user.clone();
        let job = async move { client.mute_in_voice(workspace, id, minutes).await };
        let what = format!("{} wasn't muted", shown_name(user));
        self.host_job(job, what, cx, move |this, (), cx| {
            let length = mute_length(minutes);
            let text = format!("Muted {} for everyone for {length}", shown_name(&person));
            let undo: OnUndo<Self> =
                Rc::new(move |this, _, cx| this.unmute_for_everyone(&person, workspace, cx));
            this.show_toast(text, Some(undo), cx);
        });
    }

    /// End a mute for everyone early: `user` may unmute themselves again.
    pub(crate) fn unmute_for_everyone(
        &mut self,
        user: &UserDto,
        workspace: WorkspaceId,
        cx: &mut Context<Self>,
    ) {
        let (client, id) = (self.client.clone(), user.id);
        let name = shown_name(user).to_owned();
        let what = format!("{name} is still muted");
        let job = async move { client.unmute_in_voice(workspace, id).await };
        self.host_job(job, what, cx, move |this, (), cx| {
            this.show_toast(format!("{name} can unmute again"), None, cx);
        });
    }

    /// Run `job` on the client's runtime, then `done` with its answer; `what` heads a
    /// failure.
    pub(crate) fn host_job<T: Send + 'static>(
        &mut self,
        job: impl Future<Output = Result<T, ClientError>> + Send + 'static,
        what: String,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let job = self.rt.spawn(job);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let why = match result {
                    Ok(Ok(answer)) => return done(this, answer, cx),
                    Ok(Err(e)) => errors::user_message(&e, "the server"),
                    Err(e) => e.to_string(),
                };
                this.show_toast(format!("{what}. {why}"), None, cx);
            });
        })
        .detach();
    }

    /// Say why `room` can't take whoever was dropped on it.
    pub(super) fn say_cant_take(
        &mut self,
        name: &str,
        room: ChannelId,
        cant: CantTake,
        cx: &mut Context<Self>,
    ) {
        let place = self.room_name(room);
        let line = match cant {
            // Let go where they were: nothing to say.
            CantTake::AlreadyHere => return,
            CantTake::Full => format!("{place} is full"),
            CantTake::NotAMember => format!("{name} can't join {place}"),
            CantTake::NotYou => format!("Only some roles may join {place}"),
        };
        self.show_toast(line, None, cx);
    }
}
