//! Who's in your call beside you, as a row of small faces in its box (`call_box.rs`). They
//! light as people speak, over the sidebar (`lit_faces.rs`), with a sign for who is muted and
//! for who shows their camera or a screen. A press opens a person's menu, as on their tile.
//! The row is one Tab stop, and the arrows go along it. You aren't in it: you're right under
//! it (`profile_bar.rs`).

mod lasted;
#[cfg(test)]
mod tests;

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, px,
};
use yapp_domain::{ChannelId, Power, UserId};
use yapp_protocol::http::VoiceStateDto;

use crate::call_box::bar_ground;
use crate::icons::{Icon, icon};
use crate::lit_faces::Face;
use crate::person_menu::MenuPlace;
use crate::popover::pressed_at;
use crate::shell::Shell;
use crate::sidebar::Sits;
use crate::small_moves::making_room;
use crate::stage::Again;
use crate::theme::Theme;
use crate::ui::avatar::AvatarSize;
use crate::ui::button::secondary_button;
use crate::ui::cut;
use crate::ui::menu::{ShowMenu, UnderButton};
use crate::ui::toolbar::Toolbar;
use crate::ui::tooltip::{Tips as _, Tooltip};
use crate::voice::{mute_mark, speaking_ring};

use self::lasted::InIt;

const FACE: f32 = AvatarSize::List.px();
/// Around a face, for its ring.
const AROUND: f32 = 3.0;
/// How much of the row each takes.
const PLACE: f32 = FACE + 2.0 * AROUND;
/// The places there are in the box.
const PLACES: usize = 6;
/// A sign on a face, and the disc it's on with what cuts that out of the picture.
const SIGN: f32 = 8.0;
const DISC: f32 = 14.0;

/// What the keys can be on in the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Spot {
    Person(UserId),
    /// The number of those who don't fit.
    More,
}

/// What the box keeps of your call.
#[derive(Default)]
pub(crate) struct CallFaces {
    keys: Toolbar<Spot>,
    /// Who has the last place while not all fit: the last of the others who spoke.
    last: Option<UserId>,
    /// What the keys were on as it was last drawn, and whose face the pointer is on.
    keys_on: Option<Spot>,
    pointed: Option<UserId>,
    in_it: Option<InIt>,
}

/// Those of `people` who have a place, and those who are only counted. When not all fit, who
/// shares comes first, so that isn't missed, and `last` has the last place.
fn placed(
    mut people: Vec<VoiceStateDto>,
    last: Option<UserId>,
) -> (Vec<VoiceStateDto>, Vec<VoiceStateDto>) {
    if people.len() <= PLACES {
        return (people, Vec::new());
    }
    people.sort_by_key(|p| !p.shares_a_screen() && p.terminal.is_none());
    // The number has a place too.
    let mut counted = people.split_off(PLACES - 1);
    let waits = counted.iter_mut().find(|p| Some(p.user_id) == last);
    if let (Some(waits), Some(place)) = (waits, people.last_mut()) {
        std::mem::swap(waits, place);
    }
    (people, counted)
}

/// The sign for what `state`'s person shows: one, and a screen before a camera.
fn shows_sign(state: &VoiceStateDto) -> Option<Icon> {
    if state.shares_a_screen() {
        Some(Icon::Share)
    } else if state.terminal.is_some() {
        Some(Icon::Terminal)
    } else {
        state.camera.then_some(Icon::Camera)
    }
}

impl Shell {
    /// Everyone in your call but you, those with a place first.
    fn faces_in_call(&self) -> (Vec<VoiceStateDto>, Vec<VoiceStateDto>) {
        let me = self.client.user_id();
        let call = self.client.my_voice_channel();
        let people = call.map(|call| self.client.voice_in(call));
        let others = people.unwrap_or_default().into_iter();
        let others = others.filter(|p| p.user_id != me).collect();
        placed(others, self.call_faces.last)
    }

    /// Before each draw: which places the keys can go to, and since when you're in it.
    pub(crate) fn settle_call_faces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (people, counted) = self.faces_in_call();
        let more = self.client.voice_here().is_some() && !counted.is_empty();
        let more = more.then_some(Spot::More);
        let spots = people.iter().map(|p| Spot::Person(p.user_id));
        let spots = spots.chain(more).collect();
        self.call_faces.keys.shows(spots, Spot::More, window, cx);
        self.call_faces.keys_on = self.call_faces.keys.on(window);
        // A face that's gone doesn't say that the pointer left it.
        let away = self.sidebar_is() == Sits::Away;
        let there = |user: &UserId| !away && people.iter().any(|p| p.user_id == *user);
        self.call_faces.pointed = self.call_faces.pointed.filter(there);
        self.follow_time_in_call(cx);
        self.tell_time_by(window);
    }

    /// Whether the pointer or the keys are on `user`'s face, or its menu is open.
    fn on_face(&self, user: UserId) -> bool {
        let faces = &self.call_faces;
        let menu = self.person_menu.target();
        faces.pointed == Some(user)
            || faces.keys_on == Some(Spot::Person(user))
            || menu.is_some_and(|menu| menu.place == MenuPlace::CallBox(user))
    }

    /// Someone who's only counted speaks: they get the last place, unless who has it is
    /// speaking too, or you're on their face. The others stay where they are, and the sidebar is
    /// drawn once for it.
    pub(crate) fn make_place_for_speaker(&mut self, cx: &mut Context<Self>) {
        let (people, counted) = self.faces_in_call();
        let speaks = |p: &VoiceStateDto| self.speaking_level(p.user_id, cx).is_some();
        let keeps = |p: &VoiceStateDto| speaks(p) || self.on_face(p.user_id);
        if counted.is_empty() || people.last().is_some_and(keeps) {
            return;
        }
        let speaker = counted.iter().find(|p| speaks(p)).map(|p| p.user_id);
        if speaker.is_some() {
            self.call_faces.last = speaker;
            self.sections.sidebar.update(cx, |_, cx| cx.notify());
        }
    }

    /// Who's in the call in `call` with you, or that it's only you.
    pub(crate) fn render_call_faces(
        &mut self,
        call: ChannelId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (people, counted) = self.faces_in_call();
        // The last one doesn't go like the others: the row they'd go from is this now.
        if people.is_empty() {
            return self.render_only_you(call, cx);
        }
        let mut faces: Vec<(UserId, AnyElement)> = (people.iter())
            .map(|state| (state.user_id, self.render_call_face(state, cx)))
            .collect();
        if counted.is_empty() {
            faces.extend(self.faces_that_go(cx));
            // The order of the list they come in, so whoever goes does so from their place.
            faces.sort_by_key(|(user, _)| *user);
        }
        let more = (!counted.is_empty()).then(|| self.render_more_in_call(&counted, cx));
        let row = div()
            .id("call-faces")
            .debug_selector(|| "call-faces".into())
            .role(Role::List)
            .aria_label("With you in the call")
            .px(px(5.0))
            .py(px(2.0))
            .flex()
            .items_center()
            .children(faces.into_iter().map(|(_, face)| face))
            .children(more);
        let row = Toolbar::row(row, |this: &mut Self| &mut this.call_faces.keys, cx);
        Some(row.into_any_element())
    }

    /// Those who left just now, on their way out of the row.
    fn faces_that_go(&mut self, cx: &mut Context<Self>) -> Vec<(UserId, AnyElement)> {
        let gone = self.stepped_in.just_left().into_iter();
        gone.map(|user| {
            let picture = self.render_avatar(&self.person_in_call(user), FACE, cx);
            let face = div().m(px(AROUND)).child(picture);
            (user, making_room(face, user, PLACE, false))
        })
        .collect()
    }

    fn render_call_face(&mut self, state: &VoiceStateDto, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let user = state.user_id;
        let person = self.person_in_call(user);
        let says = SharedString::from(self.describe_in_voice(&person.display_name, state, false));
        let place = MenuPlace::CallBox(user);
        let [for_click, for_press, for_keys] = [person.clone(), person.clone(), person];
        let under = UnderButton::default();
        let picture = self.call_face(state, cx);
        let picture = self.lit_faces.note(Face::InBox(user), picture);
        let face = div()
            .id(SharedString::from(format!("in-call-{user}")))
            .debug_selector(move || format!("in-call-{user}"))
            .role(Role::ListItem)
            .aria_label(says.clone())
            .tip(Tooltip::builder(says, t));
        let face = (self.call_faces.keys)
            .button(Spot::Person(user), face)
            .relative()
            .flex_none()
            .child(under.watch())
            // The border is part of what's around it.
            .p(px(AROUND - 1.0))
            .border_1()
            .border_color(gpui::transparent_black())
            .rounded(px(t.radius.md))
            .cursor_pointer()
            .hover(|s| s.bg(t.colors.hover))
            .focus_visible(|s| s.border_color(t.colors.focus_ring))
            .on_hover(cx.listener(move |this, over: &bool, _, _| {
                let pointed = &mut this.call_faces.pointed;
                match over {
                    true => *pointed = Some(user),
                    false => *pointed = pointed.filter(|on| *on != user),
                }
            }))
            .on_click(
                cx.listener(move |this, click, window, cx| match pressed_at(click) {
                    pressed @ Some(_) => {
                        let (person, at) = (for_click.clone(), under.at());
                        this.person_clicked(person, place, at, pressed, window, cx)
                    }
                    None => this.person_keyed(for_click.clone(), place, window, cx),
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    this.person_right_clicked(for_press.clone(), place, press, window, cx)
                }),
            )
            .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                this.person_keyed(for_keys.clone(), place, window, cx)
            }))
            .child(picture)
            .children(self.render_person_menu(place, cx));
        match self.stepped_in.has(user) {
            true => making_room(face, user, PLACE, true),
            false => face.into_any_element(),
        }
    }

    /// Their picture as it is in the row.
    fn call_face(&mut self, state: &VoiceStateDto, cx: &mut Context<Self>) -> AnyElement {
        let picture = self.render_avatar(&self.person_in_call(state.user_id), FACE, cx);
        with_signs(picture, state, &self.theme)
    }

    /// `user`'s face in the row, lit, while they speak.
    pub(crate) fn render_lit_call_face(
        &mut self,
        user: UserId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let level = self.speaking_level(user, cx)?;
        let people = self.client.voice_in(self.client.my_voice_channel()?);
        let state = people.iter().find(|p| p.user_id == user)?;
        let picture = self.render_avatar(&self.person_in_call(user), FACE, cx);
        let lit = speaking_ring(picture, FACE, Some(level), self.voice_ring(user));
        let lit = div().size_full().child(with_signs(lit, state, &self.theme));
        Some(
            lit.debug_selector(|| "lit-in-box".to_owned())
                .into_any_element(),
        )
    }

    /// How many don't fit. A press goes to the call, where all of them are, if that's on this
    /// device.
    fn render_more_in_call(&self, counted: &[VoiceStateDto], cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let names = counted.iter().map(|p| self.person_in_call(p.user_id));
        let names: Vec<String> = names.map(|person| person.display_name).collect();
        let names = crate::room_row::all_of(&names);
        let says = SharedString::from(format!("{} more: {names}", counted.len()));
        let more = div()
            .id("more-in-call")
            .debug_selector(|| "more-in-call".into())
            .tip(Tooltip::builder(names, t))
            .flex_none()
            .m(px(AROUND))
            .h(px(FACE))
            .min_w(px(FACE))
            .px(px(3.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(crate::avatar::corner(FACE)))
            .border_1()
            .border_color(gpui::transparent_black())
            .bg(c.hover)
            .text_size(px(t.size.caption))
            .text_color(c.soft)
            .child(format!("+{}", counted.len()));
        if self.client.voice_here().is_none() {
            return more.role(Role::Label).aria_value(says).into_any_element();
        }
        (self.call_faces.keys)
            .button(Spot::More, more)
            .role(Role::Button)
            .aria_label(says)
            .cursor_pointer()
            .hover(|s| s.text_color(c.text))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .on_click(cx.listener(|this, _, window, cx| this.back_to_call(window, cx)))
            .into_any_element()
    }

    /// That nobody else came yet, with a way to get someone if you have one. Not while that
    /// isn't known, nor beside the line that you're about to leave.
    fn render_only_you(&self, call: ChannelId, cx: &mut Context<Self>) -> Option<AnyElement> {
        let known = self.client.voice_complete() && !self.client.voice_in(call).is_empty();
        if !known || self.client.leaving_alone().is_some() {
            return None;
        }
        let t = self.theme;
        let words = div()
            .id("only-you")
            .debug_selector(|| "only-you".into())
            .role(Role::Label)
            .aria_value("Only you")
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(px(t.size.small))
            .text_color(t.colors.muted)
            .child("Only you");
        Some(
            div()
                .min_h(px(PLACE))
                .pl(px(8.0))
                .pr(px(5.0))
                .py(px(2.0))
                .flex()
                .items_center()
                .gap(Theme::space(1))
                .child(words)
                .children(self.render_get_someone(call, cx))
                .into_any_element(),
        )
    }

    /// Invite people to the room's community, or ring whom you called once more.
    fn render_get_someone(&self, call: ChannelId, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        if let Some(ix) = self.community_of_call(call) {
            let may = self.workspaces[ix].standing.may(Power::ManageInvites);
            return may.then(|| {
                low(secondary_button("call-invite", "Invite someone", &t), &t)
                    .debug_selector(|| "call-invite".into())
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.invite_people(ix, window, cx)),
                    )
                    .into_any_element()
            });
        }
        let direct = self.directs.iter().find(|d| d.id == call)?;
        let again = |user: UserId| self.may_ring_again(user) == Some(Again::Now);
        let person = direct.others.iter().find(|p| again(p.id))?.clone();
        Some(
            low(secondary_button("call-ring-again", "Ring again", &t), &t)
                .on_click(cx.listener(move |this, _, _, cx| this.ring_again(&person, cx)))
                .into_any_element(),
        )
    }

    /// Which of your communities the call in `call` is in.
    pub(crate) fn community_of_call(&self, call: ChannelId) -> Option<usize> {
        let community = self.workspace_of(call)?;
        self.workspaces.iter().position(|w| w.id == community)
    }
}

/// `button`, no higher than a face, so the box stays as it is when someone comes.
fn low(button: Stateful<Div>, t: &Theme) -> Stateful<Div> {
    button
        .flex_none()
        .h(px(PLACE - 4.0))
        .px(px(10.0))
        .py_0()
        .text_size(px(t.size.small))
}

/// `picture` with the signs for what `state`'s person does: one in the corner, and what they
/// show above it when they're muted too.
fn with_signs(picture: AnyElement, state: &VoiceStateDto, t: &Theme) -> AnyElement {
    let (c, ground) = (t.colors, bar_ground(t));
    let muted = mute_mark(state).map(|glyph| (glyph, c.danger_strong, c.on_danger));
    let shows = shows_sign(state).map(|glyph| (glyph, c.accent_strong, c.on_strong));
    let signs = muted.into_iter().chain(shows).enumerate();
    let signs = signs.map(|(nth, (glyph, fill, ink))| {
        let disc = div()
            .absolute()
            .right(px(-4.0))
            .size(px(DISC))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border(px(1.5))
            .border_color(ground)
            .bg(fill)
            .child(icon(glyph, SIGN, ink));
        let disc = cut::from(disc, ground, 1.5);
        match nth {
            0 => disc.bottom(px(-4.0)),
            _ => disc.top(px(-4.0)),
        }
    });
    div()
        .relative()
        .size(px(FACE))
        .child(picture)
        .children(signs)
        .into_any_element()
}
