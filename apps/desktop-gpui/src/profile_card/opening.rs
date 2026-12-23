//! The shell's side of profile cards: open one for a person from what was pressed,
//! fetch their profile and the workspaces you share, draw it over the window, run its
//! buttons, and close it with the keys going back where they were. An app's card opens,
//! floats and closes the same way, in its place (`app`).

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FocusHandle, InteractiveElement as _,
    IntoElement as _, MouseDownEvent, Pixels, Point, SharedString, Stateful, Window,
};
use yapp_domain::{ChannelId, ChannelMedium};
use yapp_protocol::http::{ProfileDto, UserDto};

use super::model::{self, CardAction, Opener, Reopen};
use super::{CardContent, Fetched, PICTURE};
use crate::shell::Shell;
use crate::status_sentence::{EndTimer, next_minute};
use crate::ui::menu;

mod app;
mod roles;

/// The card that's open, if one is, and the rule for the button that opened it.
#[derive(Default)]
pub(crate) struct ProfileCards {
    open: Option<OpenCard>,
    reopen: Reopen<yapp_domain::UserId>,
    /// Redraws the card when the sentence on it ends.
    sentence_ends: EndTimer,
    /// Redraws the card when the minute on its local-time chip turns.
    minute_turns: EndTimer,
}

impl ProfileCards {
    pub(crate) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Take the open card away, and stop waiting to redraw it.
    fn take(&mut self) -> Option<OpenCard> {
        self.sentence_ends = EndTimer::default();
        self.minute_turns = EndTimer::default();
        self.open.take()
    }
}

/// An open card: whose, where, and what's been fetched for it.
pub(crate) struct OpenCard {
    user: UserDto,
    opener: Opener,
    at: Point<Pixels>,
    profile: Fetched<ProfileDto>,
    /// None on your own card.
    in_common: Option<Fetched<Vec<String>>>,
    /// Whether the workspaces-in-common chip is open, naming them.
    in_common_open: bool,
    focus: FocusHandle,
    /// What had the keys before the card took them.
    return_focus: Option<FocusHandle>,
    /// Which of their roles is being explained, by its place in the line.
    explained: Option<usize>,
    /// The switches for their roles, while you're setting them here.
    setting_roles: Option<gpui::Entity<crate::person_roles::PersonRoles>>,
    /// An app's card, for its bot `user`, in place of the profile card.
    app: Option<Box<yapp_protocol::apps::WorkspaceAppDto>>,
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
        self.profile_card.open = Some(OpenCard {
            opener,
            at,
            profile: Fetched::Loading,
            in_common: (!yours).then_some(Fetched::Loading),
            in_common_open: false,
            focus,
            return_focus,
            user: user.clone(),
            explained: None,
            setting_roles: None,
            app: None,
        });
        self.fetch_profile(user.clone(), cx);
        if !yours {
            self.fetch_in_common(user, cx);
        }
        if let Some(ws) = self.workspaces.get(self.ws_ix).map(|w| w.id) {
            self.look_again_at(ws, shown, cx);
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
        self.status_menu.close();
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
        let job = self.rt.spawn(async move { client.profile(user.id).await });
        cx.spawn(async move |this, cx| {
            let fetched = match job.await {
                Ok(Ok(profile)) => Fetched::Ready(profile),
                Ok(Err(e)) => Fetched::Failed(e.to_string()),
                Err(e) => Fetched::Failed(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(card) = this.card_of(&user) {
                    card.profile = fetched;
                    cx.notify();
                }
            });
        })
        .detach();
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
                if let Some(card) = this.card_of(&user) {
                    card.in_common = Some(fetched);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The open card, if it's `user`'s (an answer for a card since closed is dropped).
    fn card_of(&mut self, user: &UserDto) -> Option<&mut OpenCard> {
        self.profile_card
            .open
            .as_mut()
            .filter(|c| c.user.id == user.id)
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
                (this.profile_card.reopen).closed_by_press(press.position, card.user.id);
                // The keys go to the composer now, before the press reaches what it's on
                // (this runs first, as the press is captured): that takes them if it can.
                if card.focus.is_focused(window) {
                    this.focus_composer(window, cx);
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
        let (explained, setting_roles) = (card.explained, card.setting_roles.clone());
        let picture = latest.avatar.and_then(|id| {
            self.profile_images
                .picture(id, PICTURE, &self.client, &self.rt, cx, |s| {
                    &mut s.profile_images
                })
        });
        let banner = banner_id.and_then(|id| {
            self.profile_images
                .get(id, &self.client, &self.rt, cx, |s| &mut s.profile_images)
        });
        let can_call = self.can_call();
        let room = self.voice_room_of(latest.id);
        // Their room opens from the card unless you're in it already.
        let joinable = room
            .as_ref()
            .is_some_and(|(id, _)| self.client.my_voice_channel() != Some(*id));
        let now = time::OffsetDateTime::now_utc();
        let sentence = self.client.status_text_of(latest.id);
        let extras = model::extras(
            self.client.server_has_profile_extras(),
            &super::shown_name(&latest),
            fetched.as_ref(),
            sentence.as_ref(),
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
        let me = self.client.user_id();
        let official = self.is_official(&latest, cx);
        let roles = (self.workspaces.get(self.ws_ix))
            .map(|w| self.member_roles.roles_of(w.id, latest.id).to_vec())
            .unwrap_or_default();
        let sets_roles = self.settable_on_card(latest.id).is_some();
        let content = CardContent {
            official,
            extras,
            friend,
            status: self.client.status_of(latest.id),
            actions: model::actions(me, latest.id, can_call, joinable, friend),
            now: model::now_line(room.as_ref().map(|(_, name)| name.as_str())),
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
            CardAction::Message => self.open_conversation_with(user.id, cx),
            CardAction::JoinVoice => {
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
        !self.fixture && self.connection == yapp_client_core::ConnectionState::Online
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
