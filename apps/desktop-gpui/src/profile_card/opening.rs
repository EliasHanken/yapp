//! The shell's side of profile cards: open one for a person from what was pressed,
//! fetch their profile and the workspaces you share, draw it over the window, run its
//! buttons, and close it with the keys going back where they were. An app's card opens,
//! floats and closes the same way, in its place (`app`).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, Div, Entity, FocusHandle,
    Focusable as _, InteractiveElement as _, IntoElement, MouseDownEvent, Pixels, Point,
    SharedString, Stateful, Styled as _, Subscription, Window, canvas, point, px,
};
use yapp_client_core::profile_extras::device_utc_offset;
use yapp_client_core::{ClientError, ConnectionState};
use yapp_domain::{ChannelId, ChannelMedium, Power, ProfileImageId, UserId, WorkspaceId};
use yapp_protocol::http::{ProfileDto, UserDto};

use super::model::{self, CardAction, Opener};
use super::{BANNER_ROOM, CardContent, Own, PICTURE, Room, StatusFailed, StatusLine};
use crate::avatar::{Banner, BannerFile};
use crate::calls::offers_call;
use crate::docs::text_editor::{Edited, PressedName, TextEditor};
use crate::double_click::On;
use crate::popover::{ClosingPress, may_click, pressed_at};
use crate::remote::Known;
use crate::room_row::join_word;
use crate::shell::Shell;
use crate::sidebar::Sits;
use crate::status_sentence::{EndTimer, next_minute};
use crate::theme::Theme;
use crate::ui::menu::{self, UnderButton};
use crate::ui::steady::Steady;

mod app;
mod asking;
#[cfg(test)]
mod at_once_tests;
mod roles;
#[cfg(test)]
mod tests;

/// The card that's open, if one is, and the press that closed the last one.
#[derive(Default)]
pub(crate) struct ProfileCards {
    open: Option<OpenCard>,
    closed_by: ClosingPress<UserId>,
    /// Where the open card's More is.
    more: UnderButton,
    /// Redraws the card when the sentence on it ends.
    sentence_ends: EndTimer,
    /// Redraws the card when the minute turns on the time where they are.
    minute_turns: EndTimer,
    /// Your status, on your card whenever that's open: words you haven't set are still there
    /// when you open it again, until the app closes.
    status: Option<(Entity<StatusLine>, Subscription)>,
    /// What's being asked about people.
    asks: asking::Asks,
    /// The top left of the sidebar's foot, for your card that rises above it.
    foot: Rc<Cell<Point<Pixels>>>,
}

impl ProfileCards {
    #[cfg(test)]
    pub(crate) fn whose(&self) -> Option<UserId> {
        self.open.as_ref().map(|card| card.user.id)
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Whether `user`'s card is open.
    pub(crate) fn is_of(&self, user: UserId) -> bool {
        self.open.as_ref().is_some_and(|card| card.user.id == user)
    }

    /// Whether a card is open that `opener` opened.
    pub(crate) fn opened_by(&self, opener: Opener) -> bool {
        self.open.as_ref().is_some_and(|card| card.opener == opener)
    }

    /// Put in the foot of the sidebar, it tells where that is.
    pub(crate) fn watch_foot(&self) -> impl IntoElement + use<> {
        let foot = self.foot.clone();
        let tell = move |at: Bounds<Pixels>, _: &mut Window, _: &mut App| {
            foot.set(at.origin + point(Theme::space(2), Theme::space(1)));
        };
        canvas(tell, |_, _, _, _| {}).absolute().inset_0()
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
    profile: Known<ProfileDto>,
    /// It couldn't be had anew: what shows is from before.
    not_refreshed: bool,
    /// The room Join leads to, and since when it shows.
    join: (Option<ChannelId>, Steady),
    /// The workspaces you share; none on your own card.
    in_common: Option<Known<Vec<WorkspaceId>>>,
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
    /// Beside a text you write in, which kept the keys: hears what closes it.
    by_text: Option<[Subscription; 2]>,
}

impl OpenCard {
    /// Whether what the server just said is on it.
    fn is_here(&self) -> bool {
        matches!(self.profile, Known::Here(_))
    }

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
/// the keyboard.
fn click_point(click: &ClickEvent) -> Point<Pixels> {
    match click {
        ClickEvent::Keyboard(e) => e.bounds.origin,
        ClickEvent::Mouse(e) => e.down.position,
        ClickEvent::Touch(e) => e.position,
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

    /// `user` was clicked in a list of people: their card, and at a double-click your
    /// messages with them in its place.
    pub(crate) fn listed_person_clicked(
        &mut self,
        user: UserDto,
        opener: Opener,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let first = (self.first_click).doubled_by(click, On::Person(user.id), None);
        if first.is_none() || user.id == self.client.user_id() {
            return self.toggle_profile_card(user, opener, click, window, cx);
        }
        // The second press closed the card the first click opened: that's done with.
        (self.profile_card.closed_by).closed_it(pressed_at(click), &user.id);
        self.open_conversation_with(user.id, cx);
    }

    /// Where to open the card of `user` (a person, or an app's bot) that `click` asks
    /// for; `None` when the click closes the card it opened instead.
    fn should_open_card(
        &mut self,
        user: UserId,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Point<Pixels>> {
        if (self.profile_card.closed_by).closed_it(pressed_at(click), &user) {
            return None;
        }
        // From the keyboard, pressing it again closes the card it opened.
        let same = self.profile_card.open.as_ref().map(|c| c.user.id) == Some(user);
        if same {
            self.close_profile_card(window, cx);
            return None;
        }
        Some(click_point(click))
    }

    /// The card of whoever a mention (`@alice`) names, at `at`, below it, unless this press
    /// on it just closed that card. Someone this device doesn't know gets no card.
    pub(crate) fn open_mention_card(
        &mut self,
        mention: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(user) = self.mentioned_user(mention) else {
            return;
        };
        // A mention acts as the mouse goes down on it, so that's where the pointer is.
        let pressed = Some(window.mouse_position());
        self.toggle_card_under(user, at, pressed, window, cx);
    }

    /// `user`'s card, below `at`, unless the press at `pressed` just closed it.
    pub(crate) fn toggle_card_under(
        &mut self,
        user: UserDto,
        at: Point<Pixels>,
        pressed: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !(self.profile_card.closed_by).closed_it(pressed, &user.id) {
            self.open_profile_card(user, Opener::Mention, at, window, cx);
        }
    }

    /// Your own card, from your picture or your bar, unless the press at `pressed` just
    /// closed it.
    pub(crate) fn toggle_your_card(
        &mut self,
        opener: Opener,
        pressed: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let me = self.client.user();
        if !(self.profile_card.closed_by).closed_it(pressed, &me.id) {
            self.open_your_card(opener, window, cx);
        }
    }

    fn open_your_card(&mut self, opener: Opener, window: &mut Window, cx: &mut Context<Self>) {
        let at = match opener {
            Opener::ProfileBar => self.profile_card.foot.get(),
            _ => point(px(self.theme.layout.rail_width) + Theme::space(2), px(0.0)),
        };
        self.open_profile_card(self.client.user(), opener, at, window, cx);
    }

    /// Whom `mention` (`@alice`) names, if this device knows them.
    fn mentioned_user(&self, mention: &str) -> Option<UserDto> {
        let user = self.client.known_user_named(model::mentioned(mention));
        if user.is_none() {
            log::info!("no card for {mention}: not known on this device");
        }
        user
    }

    /// The card of whoever `name` names, clicked in the `text` you write in, unless that press
    /// just closed it. The keys stay with the text: the next one goes there, and the card with
    /// it. Escape only closes the card.
    pub(crate) fn open_card_by_text(
        &mut self,
        PressedName(name, under, pressed): &PressedName,
        text: &Entity<TextEditor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(user) = self.mentioned_user(name) else {
            return;
        };
        if (self.profile_card.closed_by).closed_it(Some(*pressed), &user.id) {
            return;
        }
        self.open_profile_card(user, Opener::Mention, *under, window, cx);
        let keys = text.focus_handle(cx);
        window.focus(&keys, cx);
        let shell = cx.entity().downgrade();
        let by_key = cx.intercept_keystrokes(move |key, window, cx| {
            // In the card, or its menu, they're for that.
            if !keys.is_focused(window) {
                return;
            }
            if key.keystroke.key == "escape" {
                cx.stop_propagation();
            }
            let _ = shell.update(cx, |this, cx| this.close_profile_card(window, cx));
        });
        // Dictated, or by an input method, which may keep its keys to itself.
        let by_edit = cx.subscribe_in(text, window, |this, _, _: &Edited, window, cx| {
            this.close_profile_card(window, cx)
        });
        if let Some(card) = &mut self.profile_card.open {
            card.by_text = Some([by_key, by_edit]);
        }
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
        let just_came = self.came_with_the_press(shown, cx);
        self.profile_card.open = Some(OpenCard {
            opener,
            at,
            profile: match (just_came, self.client.remembered_profile(shown)) {
                (true, Some(profile)) => Known::Here(profile),
                (_, seen) => Known::from_seen(seen),
            },
            not_refreshed: false,
            join: Default::default(),
            in_common: (!yours).then(|| Known::from_seen(self.client.remembered_in_common(shown))),
            in_common_open: false,
            focus,
            return_focus,
            user,
            explained: None,
            setting_roles: None,
            status,
            app: None,
            by_text: None,
        });
        let now = cx.background_executor().now();
        self.profile_images.retry_banners(now);
        let here = (self.profile_card.open.as_ref()).is_some_and(|c| c.is_here());
        if !here {
            self.ask_profile(shown, false, cx);
        }
        if !yours {
            self.ask_in_common(shown, cx);
        }
        if let Some(ws) = self.workspaces.get(self.ws_ix).map(|w| w.id) {
            self.member_roles.seen_before(ws, shown, &self.client);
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
        self.profile_card.closed_by.forget();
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
            // Your bar is away with the sidebar.
            let opener = match self.sidebar_is() {
                Sits::Away => Opener::YourPicture,
                Sits::Beside | Sits::Over => Opener::ProfileBar,
            };
            self.open_your_card(opener, window, cx);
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
    pub(crate) fn card_may_have_changed(&mut self, whose: Option<UserId>, cx: &mut Context<Self>) {
        self.asked_may_be_old(whose);
        let Some(card) = self.profile_card.open.as_ref() else {
            return;
        };
        if card.app.is_none() && whose.is_none_or(|user| user == card.user.id) {
            self.ask_profile(card.user.id, true, cx);
        }
    }

    /// A question or a dialog opens over the window: the card closes, as a press beside it
    /// would have done, and keys that were in it go back to where you were.
    pub(crate) fn card_gives_way(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.profile_card.take() else {
            return;
        };
        self.profile_card.closed_by.forget();
        if card.focus.contains_focused(window, cx) {
            self.focus_where_you_were(window, cx);
        }
        cx.notify();
    }

    /// The open card, if it's `user`'s (an answer for a card since closed is dropped).
    fn card_of(&mut self, user: UserId) -> Option<&mut OpenCard> {
        self.profile_card
            .open
            .as_mut()
            .filter(|c| c.user.id == user)
    }

    /// The open card, floating beside what opened it.
    pub(crate) fn render_profile_card(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = self.profile_card.open.as_ref()?;
        let (opener, at) = (card.opener, card.at);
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
                (this.profile_card.closed_by).closed(may_click(press), card.user.id);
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
        let profile = card.profile.value().cloned();
        let bio = card.profile.map(|p| p.bio.clone());
        let latest = profile.as_ref().map_or(user.clone(), |p| p.user.clone());
        let in_common = (card.in_common.as_ref())
            .map(|known| known.map(|shared| self.names_of_workspaces(shared)));
        let in_common_open = card.in_common_open;
        let status = card.status.clone();
        let (explained, setting_roles) = (card.explained, card.setting_roles.clone());
        let picture = latest.avatar.and_then(|id| {
            self.profile_images
                .picture(id, PICTURE, &self.client, &self.rt, cx, |s| {
                    &mut s.profile_images
                })
        });
        let banner = match &profile {
            Some(profile) => profile.banner.map(|id| self.banner_for_card(id, cx)),
            None => Some(Banner::coming()),
        };
        let can_call = offers_call(&self.client, &latest);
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
            // What was seen before has them only from a server that did.
            self.client.server_has_profile_extras() || profile.is_some(),
            &super::shown_name(&latest),
            profile.as_ref(),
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
        let place = self.workspaces.get(self.ws_ix);
        let (looks, coming) = place.map_or((None, false), |w| {
            let looks = self.member_roles.looks_of(w.id, latest.id);
            (looks, self.member_roles.is_coming(w.id, latest.id))
        });
        let roles = match (looks, coming) {
            (None, true) => None,
            (looks, _) => Some(looks.unwrap_or_default().to_vec()),
        };
        let from_before = (self.profile_card.open.as_ref()).is_some_and(|c| c.not_refreshed);
        let sets_roles = self.settable_on_card(latest.id).is_some();
        let may_set_roles =
            coming && place.is_some_and(|w| w.standing.may(Power::ManageRoles)) && latest.id != me;
        let own = status.map(|status| Own {
            presence: self.chosen_presence(),
            connected: self.connection == ConnectionState::Online,
            status: status.read(cx).shows().then_some(status.clone()),
        });
        let mut actions = model::actions(me, latest.id, can_call, friend);
        let has_agents = self.can_stop_agents() && self.agents_here.has_one_of(me);
        actions.extend((latest.id == me && has_agents).then_some(CardAction::StopAgents));
        let content = CardContent {
            official,
            extras,
            friend,
            status: self.client.status_of(latest.id),
            actions,
            room,
            join,
            own,
            more: self.profile_card.more.clone(),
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
            may_set_roles,
            setting_roles,
            from_before,
        };
        let shell = cx.entity().downgrade();
        let on = Rc::new(
            move |action, click: &ClickEvent, window: &mut Window, cx: &mut gpui::App| {
                let _ = shell.update(cx, |this, cx| this.card_action(action, click, window, cx));
            },
        );
        Some(super::card(content, &focus, on, &self.theme))
    }

    fn banner_for_card(&mut self, id: ProfileImageId, cx: &mut Context<Self>) -> Banner {
        let file = BannerFile::Saved(id);
        self.profile_images
            .banner(file, BANNER_ROOM, &self.client, &self.rt, cx, |s| {
                &mut s.profile_images
            })
    }

    /// The names of `shared`, those of them you're still in.
    fn names_of_workspaces(&self, shared: &[WorkspaceId]) -> Vec<String> {
        let yours = self.workspaces.iter();
        model::in_common(yours.map(|w| (w.name.clone(), shared.contains(&w.id))))
    }

    /// The voice room `user` is in, by id and name: one of your workspaces' voice
    /// channels, while who is in voice is known.
    pub(crate) fn voice_room_of(&self, user: UserId) -> Option<(ChannelId, String)> {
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
            CardAction::StopAgents => self.stop_agents(window, cx),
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
            CardAction::Call => self.call_person(&user, cx),
            CardAction::More => {
                let at = self.profile_card.more.at();
                self.open_card_more(user, at, pressed_at(click), window, cx)
            }
            CardAction::Friend(friend) => self.friend_action(friend, user, window, cx),
            CardAction::SetRoles => self.toggle_roles_on_card(user.id, window, cx),
            CardAction::ShowInCommon | CardAction::ExplainRole(_) => {}
        }
    }
}
