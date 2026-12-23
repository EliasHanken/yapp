//! The shell's side of profile cards: open one for a person from what was pressed,
//! fetch their profile and the workspaces you share, draw it over the window, run its
//! buttons, and close it with the keys going back where they were. An app's card opens,
//! floats and closes the same way, in its place (`app`).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, Div, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, MouseDownEvent, Pixels, Point, SharedString, Stateful,
    Styled as _, Subscription, Task, Window, canvas, px,
};
use yapp_client_core::profile_extras::device_utc_offset;
use yapp_client_core::{ClientError, ConnectionState};
use yapp_domain::{ChannelId, ChannelMedium};
use yapp_protocol::http::{ProfileDto, UserDto};

use super::model::{self, CardAction, Opener, Reopen};
use super::{BANNER_ROOM, CardContent, Fetched, Own, PICTURE, Room, StatusFailed, StatusLine};
use crate::avatar::BannerFile;
use crate::room_row::join_word;
use crate::shell::Shell;
use crate::status_sentence::{EndTimer, next_minute};
use crate::theme::Theme;
use crate::ui::menu;
use crate::ui::steady::Steady;

mod app;
mod roles;
#[cfg(test)]
mod tests;

/// The card that's open, if one is, and the rule for the button that opened it.
#[derive(Default)]
pub(crate) struct ProfileCards {
    open: Option<OpenCard>,
    reopen: Reopen<yapp_domain::UserId>,
    /// Redraws the card when the sentence on it ends.
    sentence_ends: EndTimer,
    /// Redraws the card when the minute turns on the time where they are.
    minute_turns: EndTimer,
    /// Your status, on your card whenever that's open: words you haven't set are still there
    /// when you open it again, until the app closes.
    status: Option<(Entity<StatusLine>, Subscription)>,
    /// Where your bar is, for the card that rises above it.
    bar: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl ProfileCards {
    pub(crate) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Put in your bar, it tells where the bar is, its hairline included.
    pub(crate) fn watch_bar(&self) -> impl IntoElement + use<> {
        let bar = self.bar.clone();
        canvas(move |at, _, _| bar.set(Some(at)), |_, _, _, _| {})
            .absolute()
            .inset(px(-1.0))
    }

    /// Take the open card away, and stop waiting to redraw it.
    fn take(&mut self) -> Option<OpenCard> {
        self.sentence_ends = EndTimer::default();
        self.minute_turns = EndTimer::default();
        self.open.take()
    }

    /// Draw what outlives the card in `theme` from now on.
    pub(crate) fn set_theme(&self, theme: Theme, cx: &mut App) {
        if let Some((status, _)) = &self.status {
            status.update(cx, |status, cx| status.set_theme(theme, cx));
        }
    }
}

/// An open card: whose, where, and what's been fetched for it.
pub(crate) struct OpenCard {
    user: UserDto,
    opener: Opener,
    at: Point<Pixels>,
    profile: Fetched<ProfileDto>,
    /// The latest ask for it: an answer to an earlier one is dropped.
    asking: Option<Task<()>>,
    /// The room Join leads to, and since when it shows.
    join: (Option<ChannelId>, Steady),
    /// None on your own card.
    in_common: Option<Fetched<Vec<String>>>,
    /// Whether the workspaces you share are named.
    in_common_open: bool,
    focus: FocusHandle,
    /// What had the keys before the card took them.
    return_focus: Option<FocusHandle>,
    /// Which of their roles is being explained, by its place in the line.
    explained: Option<usize>,
    /// The switches for their roles, while you're setting them here.
    setting_roles: Option<gpui::Entity<crate::person_roles::PersonRoles>>,
    /// Your status, on your own card.
    status: Option<Entity<StatusLine>>,
    /// An app's card, for its bot `user`, in place of the profile card.
    app: Option<Box<yapp_protocol::apps::WorkspaceAppDto>>,
}

impl OpenCard {
    /// The look of a Join that leads to `room`; one to another room has just turned up.
    fn join_to(&mut self, room: Option<ChannelId>) -> Steady {
        if self.join.0 != room {
            self.join.0 = room;
            self.join.1.gone();
        }
        self.join.1.clone()
    }
}

/// Where a click happened: the press for the mouse, the pressed element's corner for
/// the keyboard. `None` from the keyboard as the press, for [`Reopen`].
fn click_point(click: &ClickEvent) -> (Point<Pixels>, Option<Point<Pixels>>) {
    match click {
        ClickEvent::Mouse(e) => (e.down.position, Some(e.down.position)),
        ClickEvent::Touch(e) => (e.position, Some(e.position)),
        ClickEvent::Keyboard(e) => (e.bounds.origin, None),
    }
}

/// Where a menu a click asks for opens: at the press, or under the pressed button from
/// the keyboard.
pub(crate) fn menu_point(click: &ClickEvent) -> Point<Pixels> {
    match click {
        ClickEvent::Mouse(e) => e.down.position,
        ClickEvent::Touch(e) => e.position,
        ClickEvent::Keyboard(e) => e.bounds.bottom_left(),
    }
}

impl Shell {
    /// `user`'s card, from a click on something `opener` names; a second click on it
    /// closes the card.
    pub(crate) fn toggle_profile_card(
        &mut self,
        user: UserDto,
        opener: Opener,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(at) = self.should_open_card(user.id, click, window, cx) {
            self.open_profile_card(user, opener, at, window, cx);
        }
    }

    /// Where to open the card of `user` (a person, or an app's bot) that `click` asks
    /// for; `None` when the click closes the card it opened instead.
    fn should_open_card(
        &mut self,
        user: yapp_domain::UserId,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Point<Pixels>> {
        let (at, pressed) = click_point(click);
        if !self.profile_card.reopen.should_open(pressed, user) {
            return None;
        }
        // From the keyboard, pressing it again closes the card it opened.
        let same = self.profile_card.open.as_ref().map(|c| c.user.id) == Some(user);
        if same {
            self.close_profile_card(window, cx);
            return None;
        }
        Some(at)
    }

    /// The card of whoever a mention (`@alice`) names, below the point it was pressed
    /// at. Someone this device doesn't know gets no card.
    pub(crate) fn open_mention_card(
        &mut self,
        mention: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(user) = self.client.known_user_named(model::mentioned(mention)) else {
            log::info!("no card for {mention}: not known on this device");
            return;
        };
        self.open_profile_card(user, Opener::Mention, at, window, cx);
    }

    /// For [`SelectableText::on_mention`](crate::selectable_text::SelectableText::on_mention): a pressed mention opens that person's card.
    pub(crate) fn mention_opens_card(
        &self,
        cx: &mut Context<Self>,
    ) -> impl Fn(SharedString, Point<Pixels>, &mut Window, &mut App) + 'static {
        let shell = cx.entity().downgrade();
        move |mention, at, window, cx| {
            let _ = shell.update(cx, |this, cx| {
                this.open_mention_card(&mention, at, window, cx)
            });
        }
    }

    pub(crate) fn open_profile_card(
        &mut self,
        user: UserDto,
        opener: Opener,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (focus, return_focus) = self.take_keys_for_card(window, cx);
        let (shown, yours) = (user.id, user.id == self.client.user_id());
        let status = yours.then(|| self.status_for_card(window, cx));
        self.profile_card.open = Some(OpenCard {
            opener,
            at,
            profile: Fetched::Loading,
            asking: None,
            join: Default::default(),
            in_common: (!yours).then_some(Fetched::Loading),
            in_common_open: false,
            focus,
            return_focus,
            user: user.clone(),
            explained: None,
            setting_roles: None,
            status,
            app: None,
        });
        let now = cx.background_executor().now();
        self.profile_images.retry_banners(now);
        self.fetch_profile(user.clone(), cx);
        if !yours {
            self.fetch_in_common(user, cx);
        }
        if let Some(ws) = self.workspaces.get(self.ws_ix).map(|w| w.id) {
            self.look_again_at(ws, shown, cx);
        }
        cx.notify();
    }

    /// Your status, for your card about to open.
    fn status_for_card(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<StatusLine> {
        let status = match &self.profile_card.status {
            Some((status, _)) => status.clone(),
            None => {
                let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
                let status = cx.new(|cx| StatusLine::new(rt, client, theme, window, cx));
                let ear = cx.subscribe(&status, |this, _, failed: &StatusFailed, cx| {
                    this.say_on_card(failed.what, &failed.why, cx)
                });
                self.profile_card.status = Some((status.clone(), ear));
                status
            }
        };
        status.update(cx, |status, cx| status.shown_again(cx));
        status
    }

    /// Say that a change made on your card didn't take, there, or under the composer once
    /// it's closed.
    pub(crate) fn say_on_card(
        &mut self,
        what: &'static str,
        why: &ClientError,
        cx: &mut Context<Self>,
    ) {
        match self.status_on_card() {
            Some(status) => status.update(cx, |status, cx| status.say(what, why, cx)),
            None => self.show_failure(Some(what), why, cx),
        }
        cx.notify();
    }

    /// Fetch the roles in the workspace on screen, for the open card, if they aren't here.
    pub(crate) fn load_card_roles(&mut self, cx: &mut Context<Self>) {
        let workspace = self.workspaces.get(self.ws_ix).map(|w| w.id);
        let user = self.profile_card.open.as_ref().map(|card| card.user.id);
        if let (Some(workspace), Some(user)) = (workspace, user) {
            self.load_roles_of(workspace, &[user], cx);
        }
    }

    /// A focus for a card about to open, given the keys, and what to give them back to.
    fn take_keys_for_card(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (FocusHandle, Option<FocusHandle>) {
        let return_focus = match self.profile_card.open.take() {
            // Opened from inside another card: the keys go back where that one found them.
            Some(card) => card.return_focus,
            None => window.focused(cx),
        };
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        (focus, return_focus)
    }

    /// Close the card and give the keys back to what had them.
    pub(crate) fn close_profile_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.profile_card.reopen.closed();
        let Some(card) = self.profile_card.take() else {
            return;
        };
        match card.return_focus {
            Some(focus) => window.focus(&focus, cx),
            None => self.focus_composer(window, cx),
        }
        cx.notify();
    }

    /// Open your card, unless it is, and begin writing your status on it.
    pub(crate) fn write_status(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let me = self.client.user();
        if self.card_of(me.id).is_none() {
            self.open_profile_card(me, Opener::ProfileBar, Point::default(), window, cx);
        }
        if let Some(status) = self.status_on_card() {
            status.update(cx, |status, cx| status.write(window, cx));
        }
    }

    /// Escape on the open card: put away what you were writing on it, or else close it.
    pub(crate) fn step_back_on_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wrote = (self.status_on_card())
            .is_some_and(|status| status.update(cx, |status, cx| status.step_back(window, cx)));
        if !wrote {
            self.close_profile_card(window, cx);
        }
    }

    /// Your status on the open card, if it's yours.
    pub(crate) fn status_on_card(&self) -> Option<Entity<StatusLine>> {
        self.profile_card.open.as_ref()?.status.clone()
    }

    /// What the open card shows changed on the server: `whose` profile, or who sees what of
    /// anyone's (`None`). Ask for it again if it's theirs, showing what's there meanwhile.
    pub(crate) fn card_may_have_changed(
        &mut self,
        whose: Option<yapp_domain::UserId>,
        cx: &mut Context<Self>,
    ) {
        let Some(card) = self.profile_card.open.as_ref() else {
            return;
        };
        if card.app.is_none() && whose.is_none_or(|user| user == card.user.id) {
            self.fetch_profile(card.user.clone(), cx);
        }
    }

    /// A question or a dialog opens over the window: the card closes, as a press beside it
    /// would have done, and keys that were in it go back to where you were.
    pub(crate) fn card_gives_way(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.profile_card.take() else {
            return;
        };
        self.profile_card.reopen.closed();
        if card.focus.contains_focused(window, cx) {
            self.focus_where_you_were(window, cx);
        }
        cx.notify();
    }

    fn fetch_profile(&mut self, user: UserDto, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let whose = user.id;
        let job = self.rt.spawn(async move { client.profile(whose).await });
        let asking = cx.spawn(async move |this, cx| {
            let answer = (job.await).unwrap_or_else(|e| Err(ClientError::Network(e.to_string())));
            let _ = this.update(cx, |this, cx| {
                if let Some(card) = this.card_of(whose) {
                    card.profile = model::answered(&card.profile, answer);
                    cx.notify();
                }
            });
        });
        if let Some(card) = self.card_of(whose) {
            card.asking = Some(asking);
        }
    }

    /// Which of your workspaces they're in, asking each for its members.
    fn fetch_in_common(&mut self, user: UserDto, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let workspaces: Vec<_> = self
            .workspaces
            .iter()
            .map(|w| (w.id, w.name.clone()))
            .collect();
        let job = self.rt.spawn(async move {
            let mut found = Vec::with_capacity(workspaces.len());
            for (id, name) in workspaces {
                let members = client.members(id).await?;
                found.push((name, members.iter().any(|m| m.user.id == user.id)));
            }
            Ok::<_, yapp_client_core::ClientError>(model::in_common(found))
        });
        cx.spawn(async move |this, cx| {
            let fetched = match job.await {
                Ok(Ok(names)) => Fetched::Ready(names),
                Ok(Err(e)) => Fetched::Failed(e.to_string()),
                Err(e) => Fetched::Failed(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(card) = this.card_of(user.id) {
                    card.in_common = Some(fetched);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The open card, if it's `user`'s (an answer for a card since closed is dropped).
    fn card_of(&mut self, user: yapp_domain::UserId) -> Option<&mut OpenCard> {
        self.profile_card
            .open
            .as_mut()
            .filter(|c| c.user.id == user)
    }

    /// The open card, floating beside what opened it.
    pub(crate) fn render_profile_card(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = self.profile_card.open.as_ref()?;
        let bar = self.profile_card.bar.get().map(|bar| bar.origin);
        let (opener, at) = match card.opener {
            Opener::ProfileBar => (card.opener, bar.unwrap_or(card.at)),
            opener => (opener, card.at),
        };
        let card = match card.app.clone() {
            Some(app) => {
                let focus = card.focus.clone();
                self.app_card(*app, &focus, cx)
            }
            None => self.person_card(cx)?,
        };
        let card = card.occlude().on_mouse_down_out(cx.listener(
            |this, press: &MouseDownEvent, window, cx| {
                let Some(card) = this.profile_card.take() else {
                    return;
                };
                (this.profile_card.reopen).closed_by_press(press.position, card.user.id);
                // The keys go to the composer now, before the press reaches what it's on
                // (this runs first, as the press is captured): that takes them if it can.
                // Pressed on nothing, the window itself has taken them: back once more.
                if card.focus.contains_focused(window, cx) {
                    this.focus_composer(window, cx);
                    cx.defer_in(window, |this, window, cx| {
                        if this.focus.is_focused(window) {
                            this.focus_composer(window, cx);
                        }
                    });
                }
                cx.notify();
            },
        ));
        let (anchor, offset) = opener.placement();
        Some(menu::floating(card, anchor, offset, Some(at)).into_any_element())
    }

    /// The open person's card, with what's been fetched for it.
    fn person_card(&mut self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let card = self.profile_card.open.as_ref()?;
        let (user, focus) = (card.user.clone(), card.focus.clone());
        let (bio, banner_id, latest) = match &card.profile {
            Fetched::Ready(p) => (Fetched::Ready(p.bio.clone()), p.banner, p.user.clone()),
            Fetched::Loading => (Fetched::Loading, None, user.clone()),
            Fetched::Failed(why) => (Fetched::Failed(why.clone()), None, user.clone()),
        };
        let fetched = match &card.profile {
            Fetched::Ready(p) => Some(p.clone()),
            _ => None,
        };
        let (in_common, in_common_open) = (card.in_common.clone(), card.in_common_open);
        let status = card.status.clone();
        let (explained, setting_roles) = (card.explained, card.setting_roles.clone());
        let picture = latest.avatar.and_then(|id| {
            self.profile_images
                .picture(id, PICTURE, &self.client, &self.rt, cx, |s| {
                    &mut s.profile_images
                })
        });
        let banner = banner_id.and_then(|id| {
            let file = BannerFile::Saved(id);
            self.profile_images
                .banner(file, BANNER_ROOM, &self.client, &self.rt, cx, |s| {
                    &mut s.profile_images
                })
        });
        let can_call = self.can_call();
        let me = self.client.user_id();
        let there = self.voice_room_of(latest.id);
        let joins =
            (there.as_ref().map(|(id, _)| *id)).filter(|id| latest.id != me && self.joinable(*id));
        let room = there.map(|(id, name)| {
            let word = joins.map(|id| join_word(id, self.client.my_voice_channel()));
            Room::new(name, &self.client.voice_in(id), latest.id, me, word)
        });
        let join = self.card_of(user.id)?.join_to(joins);
        let now = time::OffsetDateTime::now_utc();
        let sentence = self.client.status_text_of(latest.id);
        let extras = model::extras(
            self.client.server_has_profile_extras(),
            &super::shown_name(&latest),
            fetched.as_ref(),
            sentence.as_ref(),
            (latest.id != me).then(|| device_utc_offset().minutes()),
            now,
        );
        // Gone when its end passes, and the clock moves on each minute.
        let ends = sentence
            .and_then(|s| s.clear_at)
            .filter(|_| extras.sentence.is_some());
        self.profile_card.sentence_ends.follow(ends, cx);
        let turns = extras.local_time.as_ref().map(|_| next_minute(now));
        self.profile_card.minute_turns.follow(turns, cx);
        let friend = self.friend_state_for(&latest);
        let official = self.is_official(&latest, cx);
        let roles = (self.workspaces.get(self.ws_ix))
            .map(|w| self.member_roles.roles_of(w.id, latest.id).to_vec())
            .unwrap_or_default();
        let sets_roles = self.settable_on_card(latest.id).is_some();
        let own = status.map(|status| Own {
            presence: self.chosen_presence(),
            connected: self.connection == ConnectionState::Online,
            status: status.read(cx).shows().then_some(status.clone()),
        });
        let content = CardContent {
            official,
            extras,
            friend,
            status: self.client.status_of(latest.id),
            actions: model::actions(me, latest.id, can_call, friend),
            room,
            join,
            own,
            call_label: model::call_label(
                self.client.my_voice_channel().is_some(),
                &super::shown_name(&latest),
            ),
            user: latest,
            picture,
            banner,
            bio,
            in_common,
            in_common_open,
            roles,
            explained,
            sets_roles,
            setting_roles,
        };
        let shell = cx.entity().downgrade();
        let on = Rc::new(
            move |action, click: &ClickEvent, window: &mut Window, cx: &mut gpui::App| {
                let _ = shell.update(cx, |this, cx| this.card_action(action, click, window, cx));
            },
        );
        Some(super::card(content, &focus, on, &self.theme))
    }

    /// The voice room `user` is in, by id and name: one of your workspaces' voice
    /// channels, while who is in voice is known.
    pub(crate) fn voice_room_of(&self, user: yapp_domain::UserId) -> Option<(ChannelId, String)> {
        if !self.client.voice_known() {
            return None;
        }
        let channel = self.client.voice_channel_of(user)?;
        self.workspaces
            .iter()
            .flat_map(|w| w.channels.iter())
            .find(|ch| ch.id == channel && ch.medium == ChannelMedium::Voice)
            .map(|ch| (ch.id, ch.name.clone()))
    }

    fn card_action(
        &mut self,
        action: CardAction,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(card) = self.profile_card.open.as_mut() else {
            return;
        };
        if action == CardAction::ShowInCommon {
            card.in_common_open = !card.in_common_open;
            cx.notify();
            return;
        }
        if let CardAction::ExplainRole(role) = action {
            card.explained = (card.explained != Some(role)).then_some(role);
            cx.notify();
            return;
        }
        let user = card.user.clone();
        if action.closes_card() {
            self.close_profile_card(window, cx);
        }
        match action {
            CardAction::EditProfile => self.toggle_settings(window, cx),
            CardAction::ShowAs(presence) => self.set_presence(presence, cx),
            CardAction::Message => self.open_conversation_with(user.id, cx),
            CardAction::JoinVoice => {
                if let Some((room, _)) = self.voice_room_of(user.id) {
                    self.join_voice(room, cx);
                }
            }
            CardAction::GoToRoom => {
                if let Some((room, _)) = self.voice_room_of(user.id) {
                    self.select_channel(room, cx);
                }
            }
            CardAction::Call => self.call_person(user.id, cx),
            CardAction::More => self.open_card_more(user, menu_point(click), window, cx),
            CardAction::Friend(friend) => self.friend_action(friend, user, window, cx),
            CardAction::SetRoles => self.toggle_roles_on_card(user.id, window, cx),
            CardAction::ShowInCommon | CardAction::ExplainRole(_) => {}
        }
    }

    /// Whether calling someone is worth offering: connected, and not the offline fixture.
    pub(crate) fn can_call(&self) -> bool {
        !self.fixture && self.connection == ConnectionState::Online
    }

    /// Open the one-to-one conversation with `user` (starting it if there is none) and
    /// start a call in it, which rings them.
    pub(crate) fn call_person(&mut self, user: yapp_domain::UserId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.open_direct(&[user]).await });
        cx.spawn(async move |this, cx| {
            let opened = job.await;
            let _ = this.update(cx, |this, cx| {
                match opened {
                    Ok(Ok(channel)) => {
                        this.reload_workspaces();
                        this.select_channel(channel, cx);
                        this.place_call(channel, cx);
                    }
                    Ok(Err(e)) => this.show_failure(None, &e, cx),
                    Err(e) => this.show_problem(format!("Couldn't start the call: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
