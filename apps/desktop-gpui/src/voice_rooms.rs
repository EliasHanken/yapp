//! In which voice rooms an app's bot may play sound (`bots.voice.v1`), for those who manage the
//! workspace's apps: a switch for each room, all off until someone turns one on. It's a page
//! inside Apps on the page that runs the workspace ([`crate::running`]), and Details leads there
//! too.
//!
//! A switch shows what was asked for at once, and goes back with the reason if the server says
//! no. A private room the bot isn't in asks first whether to let it in, and says what else that
//! gives it. How it looks is in `view`, what it says in [`words`].
//!
//! It says no more of a ban than you may know, and nothing can be changed while you're timed
//! out.

use std::collections::{BTreeMap, HashMap};

use gpui::{App, Context, EventEmitter, FocusHandle, Focusable, Window};
use time::OffsetDateTime;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, ChannelUse, Power, UserId, WorkspaceId};
use yapp_protocol::apps::InstallationDto;
use yapp_protocol::bot_voice::{AppVoiceRoomDto, AppVoiceRoomsResponse, CantPlay};
use yapp_protocol::http::UserDto;

use crate::errors;
use crate::job::Jobs;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::keys_to::{self, KeysTo};

#[cfg(test)]
mod tests;
mod view;
mod words;

/// The scope of an app that plays sound.
const SPEAKS: &str = "voice:speak";

/// Whether an app with `scopes` may ask to play sound at all.
pub(crate) fn speaks(scopes: &[String]) -> bool {
    scopes.iter().any(|scope| scope == SPEAKS)
}

/// What the page for the app `name` is called, and what leads there.
pub(crate) fn title(name: &str) -> String {
    format!("Voice rooms for {name}")
}

/// A voice room, and how it stands there with the app.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Room {
    id: ChannelId,
    name: String,
    private: bool,
    /// Only some roles may join.
    limited: bool,
    /// Someone said yes, as far as the server told.
    allowed: bool,
    /// What keeps the bot from playing there, if something does and you may know it.
    kept: Option<CantPlay>,
    /// Whoever may see bans is told what that is, and you aren't.
    others_see_why: bool,
    /// You could take the bot out again: you manage channels, or it's your temporary room.
    you_take_out: bool,
}

impl Room {
    /// Whether the bot only has to be let in: it's private, and the bot isn't in it.
    fn is_without_it(&self) -> bool {
        self.kept == Some(CantPlay::Private)
    }
}

/// What the server says, fetched together.
struct Here {
    app: InstallationDto,
    rooms: Vec<Room>,
    /// Whoever holds its token, if they aren't in the workspace any more.
    holder_gone: Option<UserDto>,
}

/// The page asks for a new token for this app, whose old one is with somebody who's gone.
pub(crate) struct WantsNewToken(pub InstallationDto);

impl EventEmitter<WantsNewToken> for VoiceRooms {}

/// Where the keys go when what had them is gone.
#[derive(Clone, Copy)]
enum Place {
    Switch(ChannelId),
    /// The first button of the question.
    LetIn,
}

pub(crate) struct VoiceRooms {
    theme: Theme,
    rt: Jobs,
    client: ClientHandle,
    workspace: WorkspaceId,
    bot: UserId,
    /// What the app is called.
    name: String,
    here: Remote<Here>,
    /// The switches pressed and not answered yet, and how each is to stand in the end.
    wanted: BTreeMap<ChannelId, bool>,
    /// The private room it's asked about whether to let the bot in.
    asking: Option<ChannelId>,
    /// The server is letting it into that one.
    letting_in: bool,
    /// Why the last thing didn't work.
    problem: Option<String>,
    /// Counts fetches, so an older answer never replaces a newer one.
    reloads: u64,
    focus: FocusHandle,
    switches: HashMap<ChannelId, FocusHandle>,
    let_in_button: FocusHandle,
    keys_to: Option<KeysTo<Place>>,
}

impl VoiceRooms {
    /// The rooms in `workspace` for the app `name`, whose bot is `bot`, asked for at once.
    pub(crate) fn new(
        (rt, client, theme): (Jobs, ClientHandle, Theme),
        workspace: WorkspaceId,
        (bot, name): (UserId, String),
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = VoiceRooms {
            theme,
            rt,
            client,
            workspace,
            bot,
            name,
            here: Remote::Loading,
            wanted: BTreeMap::new(),
            asking: None,
            letting_in: false,
            problem: None,
            reloads: 0,
            focus: cx.focus_handle(),
            switches: HashMap::new(),
            let_in_button: cx.focus_handle().tab_stop(true),
            keys_to: None,
        };
        page.reload(cx);
        page
    }

    pub(crate) fn bot(&self) -> UserId {
        self.bot
    }

    pub(crate) fn title(&self) -> String {
        title(&self.name)
    }

    pub(crate) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Ask the server again. What's here stays meanwhile.
    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        self.reloads += 1;
        let this_reload = self.reloads;
        let (client, workspace, bot) = (self.client.clone(), self.workspace, self.bot);
        let job = self.rt.spawn(async move {
            let installed = client.installations(workspace).await?;
            let app = installed.into_iter().find(|i| i.bot.id == bot);
            let app = app.ok_or(ClientError::NotFound)?;
            let said = client.app_voice_rooms(app.id).await?;
            Ok::<_, ClientError>((app, said))
        });
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            let answer = answer.unwrap_or_else(|e| Err(ClientError::Server(e.to_string())));
            let _ = this.update(cx, |this, cx| {
                if this_reload == this.reloads {
                    this.came(answer, cx);
                }
            });
        })
        .detach();
    }

    fn came(
        &mut self,
        answer: Result<(InstallationDto, AppVoiceRoomsResponse), ClientError>,
        cx: &mut Context<Self>,
    ) {
        match answer {
            Ok((app, said)) => {
                let rooms = self.known(&said.rooms);
                for room in &rooms {
                    let keys = self.switches.entry(room.id);
                    keys.or_insert_with(|| cx.focus_handle().tab_stop(true));
                }
                self.name.clone_from(&app.bot.display_name);
                self.here = Remote::Loaded(Here {
                    app,
                    rooms,
                    holder_gone: said.token_holder_gone,
                });
                self.wake_when_you_may(cx);
            }
            Err(e) => {
                let why = why(&e);
                if self.here.loaded().is_some() {
                    // What's on the page stays, and says that it may be old.
                    self.problem.get_or_insert(why);
                } else {
                    self.here = Remote::Failed(why);
                }
            }
        }
        cx.notify();
    }

    /// `rooms` with their names, in the order the workspace has them. One this app doesn't
    /// know yet has no name to show, and is there the next time it's asked.
    fn known(&self, rooms: &[AppVoiceRoomDto]) -> Vec<Room> {
        let all = self.client.workspaces().unwrap_or_default();
        let Some(here) = all.into_iter().find(|w| w.id == self.workspace) else {
            return Vec::new();
        };
        let (me, my_id) = (here.standing, self.client.user_id());
        // Either ban may be what keeps it out, and the server doesn't say which.
        let sees_bans = me.may(Power::BanFromChannel) && me.may(Power::BanMember);
        let kept = |room: &AppVoiceRoomDto| match room.why_not {
            _ if room.bot_can_enter => None,
            Some(CantPlay::KeptOut) if !sees_bans => Some(CantPlay::Unknown),
            why => Some(why.unwrap_or(CantPlay::Unknown)),
        };
        let voice = (here.channels.into_iter()).filter(|c| c.medium == ChannelMedium::Voice);
        voice
            .filter_map(|channel| {
                let room = rooms.iter().find(|r| r.channel_id == channel.id)?;
                let access = self.client.access_in(channel.id);
                let maker = self.client.room(channel.id).and_then(|r| r.made_by);
                let kept = kept(room);
                Some(Room {
                    id: channel.id,
                    name: channel.name,
                    private: channel.kind != ChannelKind::Public,
                    limited: access.limits.iter().any(|l| l.what == ChannelUse::Join),
                    allowed: room.allowed,
                    kept,
                    others_see_why: kept == Some(CantPlay::Unknown) && !sees_bans,
                    you_take_out: me.may(Power::ManageChannels) || maker == Some(my_id),
                })
            })
            .collect()
    }

    /// Until when you're timed out here: you see the page, and the server takes no change.
    fn timed_out(&self) -> Option<OffsetDateTime> {
        self.client.timed_out_until(self.workspace)
    }

    /// Draw it again once your time-out is over.
    fn wake_when_you_may(&self, cx: &mut Context<Self>) {
        let Some(until) = self.timed_out() else {
            return;
        };
        let rest = (until - OffsetDateTime::now_utc()).try_into();
        let over = (cx.background_executor()).timer(rest.unwrap_or_default());
        cx.spawn(async move |this, cx| {
            over.await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// Ask the page around for a new token, where whoever holds this one is gone.
    fn want_new_token(&mut self, cx: &mut Context<Self>) {
        if let Some(here) = self.here.loaded() {
            cx.emit(WantsNewToken(here.app.clone()));
        }
    }

    fn try_again(&mut self, cx: &mut Context<Self>) {
        self.here = Remote::Loading;
        self.reload(cx);
        cx.notify();
    }

    fn room(&self, id: ChannelId) -> Option<&Room> {
        let here = self.here.loaded()?;
        here.rooms.iter().find(|room| room.id == id)
    }

    fn room_mut(&mut self, id: ChannelId) -> Option<&mut Room> {
        let Remote::Loaded(here) = &mut self.here else {
            return None;
        };
        here.rooms.iter_mut().find(|room| room.id == id)
    }

    /// How `room`'s switch stands: as last pressed, until the server answered.
    fn is_on(&self, room: &Room) -> bool {
        let wanted = self.wanted.get(&room.id).copied();
        wanted.unwrap_or(room.allowed)
    }

    // ---- turning a room on and off -------------------------------------------------------

    /// Its switch was pressed.
    fn press(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        if self.timed_out().is_some() {
            return cx.notify();
        }
        let Some(room) = self.room(id) else {
            return;
        };
        let on = !self.is_on(room);
        let asks = on && room.is_without_it();
        self.problem = None;
        match asks {
            true => self.ask(id, cx),
            false => self.want(id, on, cx),
        }
    }

    /// Have `id` on or off. Pressed again before the server answered, it's asked once more
    /// after that, if it still differs.
    fn want(&mut self, id: ChannelId, on: bool, cx: &mut Context<Self>) {
        if self.wanted.insert(id, on).is_none() {
            self.send(id, on, cx);
        }
        cx.notify();
    }

    fn send(&mut self, id: ChannelId, on: bool, cx: &mut Context<Self>) {
        let Some(here) = self.here.loaded() else {
            return;
        };
        let (client, installation) = (self.client.clone(), here.app.id);
        let job = (self.rt).spawn(async move { client.let_app_play(installation, id, on).await });
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            let answer = answer.unwrap_or_else(|e| Err(ClientError::Server(e.to_string())));
            let _ = this.update(cx, |this, cx| this.answered(id, on, answer, cx));
        })
        .detach();
    }

    fn answered(
        &mut self,
        id: ChannelId,
        on: bool,
        answer: Result<(), ClientError>,
        cx: &mut Context<Self>,
    ) {
        let wanted = self.wanted.get(&id).copied();
        match answer {
            Ok(()) => {
                if let Some(room) = self.room_mut(id) {
                    room.allowed = on;
                }
                if let Some(now) = wanted.filter(|now| *now != on) {
                    return self.send(id, now, cx);
                }
            }
            Err(e) => {
                // It may have been done all the same, so the last press still has to go out.
                if let Some(now) = wanted.filter(|now| *now != on) {
                    return self.send(id, now, cx);
                }
                let room = self.room(id).map(|room| room.name.clone());
                let room = room.unwrap_or_else(|| "the room".to_owned());
                let lost = matches!(e, ClientError::Network(_) | ClientError::Server(_));
                let why = why(&e);
                self.problem = Some(match (on, lost) {
                    (true, true) => words::maybe_on(&self.name, &room, &why),
                    _ => words::not_turned(&self.name, &room, on, &why),
                });
            }
        }
        self.wanted.remove(&id);
        // Also when it failed: the answer may have got lost after the change was made. An
        // answer on its way may be from before it.
        self.reload(cx);
        cx.notify();
    }

    // ---- letting it into a private room ----------------------------------------------------

    fn ask(&mut self, id: ChannelId, cx: &mut Context<Self>) {
        if self.letting_in {
            return;
        }
        self.problem = None;
        self.asking = Some(id);
        self.keys_to = Some(KeysTo::place(Place::LetIn).if_there());
        cx.notify();
    }

    fn not_now(&mut self, cx: &mut Context<Self>) {
        if self.letting_in {
            return;
        }
        if let Some(id) = self.asking.take() {
            self.keys_to = Some(KeysTo::place(Place::Switch(id)).if_there());
        }
        cx.notify();
    }

    /// Let the bot into the room that's asked about, and turn that on.
    fn let_it_in(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.asking.filter(|_| !self.letting_in) else {
            return;
        };
        self.letting_in = true;
        self.problem = None;
        let (client, bot) = (self.client.clone(), self.bot);
        let job = (self.rt).spawn(async move { client.add_channel_member(id, bot).await });
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            let answer = answer.unwrap_or_else(|e| Err(ClientError::Server(e.to_string())));
            let _ = this.update(cx, |this, cx| this.is_let_in(id, answer, cx));
        })
        .detach();
        cx.notify();
    }

    fn is_let_in(
        &mut self,
        id: ChannelId,
        answer: Result<(), ClientError>,
        cx: &mut Context<Self>,
    ) {
        self.letting_in = false;
        let Some(room) = self.room_mut(id) else {
            // It's gone meanwhile, and the question with it.
            self.asking = None;
            return cx.notify();
        };
        match answer {
            Ok(()) => {
                // Something else may keep it out too: the server says so when it's asked again.
                room.kept = None;
                let allowed = room.allowed;
                self.asking = None;
                self.keys_to = Some(KeysTo::place(Place::Switch(id)).if_there());
                match allowed {
                    true => self.reload(cx),
                    false => self.want(id, true, cx),
                }
            }
            Err(e) => {
                let room = room.name.clone();
                self.problem = Some(words::not_let_in(&self.name, &room, &why(&e)));
                self.reload(cx);
            }
        }
        cx.notify();
    }

    /// The keys to where they belong since the page changed.
    fn hand_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(to) = self.keys_to.take() else {
            return;
        };
        let find = |place| match place {
            Place::Switch(id) => self.switches.get(&id).cloned(),
            Place::LetIn => Some(self.let_in_button.clone()),
        };
        keys_to::hand(to, &self.focus, find, window, cx);
    }
}

impl Focusable for VoiceRooms {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Why the server said no, as a sentence.
fn why(e: &ClientError) -> String {
    match e {
        ClientError::NotFound => {
            "The room or the app is gone, or you can't see it any more.".into()
        }
        other => errors::sentence(&errors::user_message(other, "the server")),
    }
}
