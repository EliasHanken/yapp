//! Where Listen is: on the tile of whoever shares a sound, and in the side bar, wherever you
//! are in the app. Both say who listens, or before you do, that the others will see it.

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    div, prelude::FluentBuilder as _, px,
};
use yapp_domain::UserId;
use yapp_protocol::http::UserDto;

use super::{LISTEN, SHOWS_SHORT, STOP, Sharer, YOUR_NAME_SHOWS};
use crate::form;
use crate::icons::{Icon, icon};
use crate::only_sound;
use crate::person_menu::MenuPlace;
use crate::popover::pressed_at;
use crate::shell::Shell;
use crate::stage::{TileId, TileSize};
use crate::theme::Theme;
use crate::ui::button::{danger_button, secondary_button};
use crate::ui::icon_button::IconButton;
use crate::ui::menu::ShowMenu;
use crate::ui::pill;
use crate::ui::tooltip::Tooltip;
use crate::voice::CallBox;
use crate::watchers::render_while_it_has_keys;

/// The place of the button on a line in the side bar.
const IN_THE_SIDE_BAR: &str = "line";
/// How many of those who share have a line in the side bar; the rest are in the list.
const LINES: usize = 2;
/// Over the top of a tile: how far from its edge, how high the line with Listen is and the
/// one with who listens, and what is around both.
const STRIP_TOP: f32 = 4.0;
const STRIP_LINE: f32 = 24.0;
const WHO_LINE: f32 = 18.0;
const STRIP_EDGE: f32 = 2.0;
/// A tile this high has room for who listens, too, clear of a face in a camera's picture.
const ROOM_FOR_WHO: f32 = 240.0;

/// How high what is over the top of a tile of `size` is.
fn strip_height(size: TileSize) -> f32 {
    let who = match size.height >= ROOM_FOR_WHO {
        true => WHO_LINE,
        false => 0.0,
    };
    STRIP_LINE + who + 2.0 * STRIP_EDGE
}

/// How far a face moves down for that.
pub(crate) fn strip_room(size: TileSize) -> f32 {
    STRIP_TOP + strip_height(size) + STRIP_EDGE
}

/// A small button in `t`'s caption size.
fn small(button: Stateful<gpui::Div>, t: &Theme) -> Stateful<gpui::Div> {
    button
        .flex_none()
        .px(px(9.0))
        .py(px(2.0))
        .text_size(px(t.size.caption))
}

impl Shell {
    /// Listen to what `sharer` shares, or stop: the same words and hint everywhere. `place`
    /// tells it from the same button elsewhere. Where there was no room to say `said`, that
    /// others will see it, it opens their menu, which does.
    fn render_listen(
        &self,
        place: &'static str,
        sharer: &Sharer,
        said: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let t = self.theme;
        let (user, heard) = (sharer.user, sharer.heard);
        let words = match (heard, place) {
            // Beside whose sound it is, which needs the room.
            (true, IN_THE_SIDE_BAR) => "Stop",
            (true, _) => STOP,
            (false, _) => LISTEN,
        };
        let id = SharedString::from(format!("{place}-listen-{user}"));
        small(secondary_button(id.clone(), words, &t), &t)
            .debug_selector(move || id.to_string())
            .aria_label(SharedString::from(match heard {
                true => format!("Stop listening to {}", sharer.sound_told()),
                false => format!("Listen to {}", sharer.sound_told()),
            }))
            .when(!heard, |d| {
                d.aria_description(YOUR_NAME_SHOWS)
                    .tooltip(Tooltip::with_keys(
                        YOUR_NAME_SHOWS,
                        Some(crate::keys::LISTEN.shown()),
                        t,
                    ))
            })
            .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                cx.stop_propagation();
                if heard || said {
                    return this.hear_sound_of(user, !heard, cx);
                }
                let (person, place) = (this.person_in_call(user), MenuPlace::Stage(user));
                match pressed_at(click) {
                    pressed @ Some(at) => {
                        this.person_clicked(person, place, at, pressed, window, cx)
                    }
                    None => this.person_keyed(person, place, window, cx),
                }
            }))
    }

    /// In the side bar while you're in the call: who shares a sound, with Listen, and what you
    /// hear, with how loud. Yours is on the line at the top of the app.
    pub(crate) fn render_sharers(
        &self,
        call_box: CallBox,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = self.theme;
        let mut sharers = self.sharers();
        if sharers.is_empty() {
            return None;
        }
        // What you hear is never among the rest.
        sharers.sort_by_key(|sharer| !sharer.heard);
        let more = sharers.len().saturating_sub(LINES);
        let lines: Vec<AnyElement> = (sharers.iter().take(LINES))
            .map(|sharer| self.render_sharer(sharer, call_box, cx))
            .collect();
        let more = (more > 0).then(|| {
            let words = format!("{more} more…");
            div().px(px(8.0)).child(
                form::link("more-sharers", words, t.colors.accent_text, &t)
                    .on_click(cx.listener(|this, _, window, cx| this.open_sharers(window, cx))),
            )
        });
        Some(
            div()
                .debug_selector(|| "sharers".into())
                .flex()
                .flex_col()
                .gap(px(4.0))
                .py(px(4.0))
                .children(lines)
                .children(more)
                .into_any_element(),
        )
    }

    fn render_sharer(
        &self,
        sharer: &Sharer,
        call_box: CallBox,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let user = sharer.user;
        let mut person = self.person_in_call(user);
        // One this device doesn't know yet is a bot all the same.
        person.bot |= sharer.bot;
        let place = MenuPlace::Listening(user);
        // A bot's name is beside its badge, and what it plays under them: there's no room for
        // all of it on one line.
        let words = match (sharer.bot, sharer.heard) {
            (true, _) => sharer.name.clone(),
            (false, true) => sharer.sound(),
            (false, false) => sharer.line(),
        };
        let plays = sharer.bot.then(|| {
            div()
                .debug_selector(move || format!("sharer-plays-{user}"))
                .truncate()
                .text_color(c.text)
                .child(sharer.plays_line())
        });
        let who = self.heard_by(user).unwrap_or_default();
        let who = match (sharer.heard, who.names.is_empty()) {
            (true, _) => who.words(None),
            (false, true) => SHOWS_SHORT.to_owned(),
            (false, false) => format!("{SHOWS_SHORT}. {}", who.words(None)),
        };
        let volume = sharer
            .heard
            .then(|| self.render_line_volume(user, &person, place, cx));
        let [for_press, for_keys] = [person.clone(), person];
        div()
            .id(SharedString::from(format!("sharer-{user}")))
            .debug_selector(move || format!("sharer-{user}"))
            .role(Role::Group)
            .aria_label(SharedString::from(match sharer.bot {
                true => sharer.said(),
                false => sharer.line(),
            }))
            .relative()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    cx.stop_propagation();
                    this.person_right_clicked(for_press.clone(), place, press, window, cx)
                }),
            )
            .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                this.person_keyed(for_keys.clone(), place, window, cx)
            }))
            .px(px(8.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .text_size(px(t.size.caption))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(icon(Icon::Sounds, 13.0, c.accent_text))
                    .child(
                        div()
                            .id(SharedString::from(format!("sharer-says-{user}")))
                            // Read out once, as it begins.
                            .role(Role::Status)
                            .aria_label(SharedString::from(sharer.said()))
                            .debug_selector(move || format!("sharer-says-{user}"))
                            // A bot's badge is beside its name, which gives way to it.
                            .map(|d| match sharer.bot {
                                true => d.flex_initial(),
                                false => d.flex_1(),
                            })
                            .min_w_0()
                            .truncate()
                            .text_color(c.text)
                            .child(words),
                    )
                    .when(sharer.bot, |d| {
                        let badge = pill::bot_tag(false, &t);
                        let badge = badge.debug_selector(move || format!("sharer-bot-{user}"));
                        d.child(badge).child(div().flex_1())
                    })
                    .children(volume)
                    .child(self.render_listen(IN_THE_SIDE_BAR, sharer, true, cx)),
            )
            .children(plays)
            .child(
                div()
                    .debug_selector(move || format!("sharer-who-{user}"))
                    .text_color(c.muted)
                    .child(who),
            )
            .when(self.uses_box(call_box), |d| {
                d.children(self.render_person_menu(place, cx))
            })
            .into_any_element()
    }

    /// How loud it is for you, on the line in the side bar: opens their menu, where that's
    /// set.
    fn render_line_volume(
        &self,
        user: UserId,
        person: &UserDto,
        place: MenuPlace,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let volume = self.client.share_volume(user);
        let person = person.clone();
        let glyph = crate::share_volume::glyph(volume);
        IconButton::new("listening-volume", glyph, "How loud it is for you")
            .hint(format!("{} % for you", volume.percent()))
            .build(&self.theme)
            .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                match pressed_at(click) {
                    pressed @ Some(at) => {
                        this.person_clicked(person.clone(), place, at, pressed, window, cx)
                    }
                    None => this.person_keyed(person.clone(), place, window, cx),
                }
            }))
            .into_any_element()
    }

    /// What there is on `user`'s tile of a sound they share: over the top, if it has room,
    /// what it is, and Listen; and in words while the keys are on it.
    pub(crate) fn render_sound_on_tile(
        &self,
        user: UserId,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let strip = (size.roomy()).then(|| self.render_sound_strip(user, size, cx));
        let words = self.sound_by_keys(user);
        let words = words.map(|words| {
            let keys = self.stage_look.keys_of(TileId::Person(user));
            render_while_it_has_keys(words, keys, size, &self.theme)
        });
        strip.flatten().into_iter().chain(words).collect()
    }

    /// That others will see it, while you could listen, and who does.
    fn sound_by_keys(&self, user: UserId) -> Option<String> {
        let by = self.heard_by(user)?.words(None);
        let mut sharers = self.sharers().into_iter();
        Some(match sharers.any(|s| s.user == user && !s.heard) {
            true => format!("{YOUR_NAME_SHOWS} {by}"),
            false => by,
        })
    }

    /// Whose sound it is, and Listen; on your own, the end of it.
    fn render_sound_strip(
        &self,
        user: UserId,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let sounds = self.client.only_sounds();
        let from = sounds.into_iter().find(|sound| sound.user_id == user)?.from;
        let yours = user == self.client.user_id();
        let says = size.height >= ROOM_FOR_WHO;
        let reached = self.stage_look.is_stop(TileId::Person(user));
        let sharer = self.sharers().into_iter().find(|s| s.user == user);
        let button = match (&sharer, yours) {
            (Some(sharer), _) => Some(self.render_listen("tile", sharer, says, cx)),
            (None, true) => Some(
                small(danger_button("tile-stop-sound", "Stop sharing", &t), &t)
                    .debug_selector(|| "tile-stop-sound".into())
                    .aria_label(only_sound::STOP)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.stop_only_sound(cx)
                    })),
            ),
            // Someone you blocked.
            (None, false) => None,
        };
        let heard = sharer.as_ref().is_some_and(|sharer| sharer.heard);
        let who = self.heard_by(user).unwrap_or_default();
        // Before you listen, that you'll be seen comes first.
        let who = match (&sharer, heard) {
            (Some(_), false) => SHOWS_SHORT.to_owned(),
            _ => who.words(None),
        };
        let who = says.then(|| {
            div()
                .h(px(WHO_LINE))
                .max_w_full()
                .truncate()
                .text_color(c.muted)
                .child(who)
        });
        let name = from.unwrap_or_else(|| "A program's sound".to_owned());
        let strip = div()
            .debug_selector(move || format!("sound-of-{user}"))
            .absolute()
            .top(px(STRIP_TOP))
            .h(px(strip_height(size)))
            .left(Theme::space(2))
            .right(Theme::space(2))
            .flex()
            .justify_center()
            .child(
                div()
                    .max_w_full()
                    .min_w_0()
                    // Pressed, not dragged.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .items_center()
                    .px(px(8.0))
                    .py(px(STRIP_EDGE))
                    .rounded(px(t.radius.sm))
                    .bg(c.bg.opacity(0.9))
                    .text_size(px(t.size.caption))
                    .text_color(c.text)
                    .child(
                        div()
                            .h(px(STRIP_LINE))
                            .max_w_full()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(icon(Icon::Sounds, 13.0, c.accent_text))
                            .child(div().min_w_0().truncate().child(name))
                            .children(button.map(|button| button.py(px(1.0)).tab_stop(reached))),
                    )
                    .children(who),
            );
        Some(strip.into_any_element())
    }
}
