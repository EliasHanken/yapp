//! What your bar shows of talking aside while you're in a call: your chip, who talks aside
//! to you, and whom you can't hear.
//!
//! The chip is a button to hold: with the mouse as long as it's down, and by Enter until
//! Enter again, for whoever can't hold a key. Beside it, ✕ ends it. Its line says how it
//! stands, and while you hold, who hears you. A right-click, or the Menu key on it, has the
//! same in words, and takes people off one by one.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::TalkingAside;
use yapp_domain::UserId;
use yapp_protocol::http::VoiceStateDto;

use super::words::{self, Holding};
use crate::form;
use crate::icons::{Icon, icon};
use crate::popover;
use crate::push_to_talk::key_label;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{Menu, MenuEvent, MenuItem, ShowMenu};
use crate::voice::{CallBox, Tone, tone_color};

/// What the chip's menu does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChipAction {
    End,
    Remove(UserId),
    SetKey,
    ClearKey,
}

/// What your bar says of talking aside.
pub(crate) struct AsideInWords {
    /// Each a sentence, without its full stop.
    pub(crate) says: Vec<String>,
    /// The room doesn't hear you: a key, the mouse or Enter holds the chip.
    pub(crate) held: bool,
    /// Someone talks aside to you.
    pub(crate) to_you: bool,
    /// Someone doesn't hear someone.
    pub(crate) wrong: bool,
}

/// While the next key pressed becomes the one to hold.
pub(crate) const PRESS_A_KEY: &str = "Press a key: an F-key, Space or A to Z (Escape cancels). An F-key is \
     the sure choice: an input method can take a letter while you write.";

impl Shell {
    /// Before each draw: a closed menu gives the keys back.
    pub(crate) fn settle_aside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The settings opened over it or closed with it in them, or the box there is in short
        // now, or no longer.
        let now = self.box_in_use(window);
        if self.aside.menu.target().is_some_and(|place| *place != now) {
            self.aside.menu.dismiss();
        }
        self.aside.menu.settle(window, cx);
    }

    /// The part of your bar about talking aside, if there's anything to say.
    /// In short it's one line: your chip, or else the first there is to say.
    pub(crate) fn render_aside(
        &self,
        place: CallBox,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let call = self.aside_call()?;
        let t = self.theme;
        let c = t.colors;
        let seats = self.client.voice_in(call);
        let mut lines: Vec<AnyElement> = Vec::new();
        if let Some(yours) = self.client.talking_aside() {
            lines.push(self.render_aside_chip(place, &yours, &seats, cx));
            let (deaf, _) = self.deafened_or_not(&yours, &seats);
            let deaf = words::deafened(&deaf)
                .map(|says| status("aside-deaf", says, c.muted, &t).into_any_element());
            lines.extend(deaf);
        }
        for (from, says) in self.asides_to_you(&seats) {
            let id = SharedString::from(format!("aside-from-{from}"));
            lines.push(
                div()
                    .flex()
                    .items_start()
                    .gap(px(4.0))
                    .child(
                        div()
                            .pt(px(1.0))
                            .child(icon(Icon::TalkAside, 12.0, c.accent_text)),
                    )
                    .child(status(id, says, c.accent_text, &t).flex_1().min_w_0())
                    .into_any_element(),
            );
        }
        let unheard = self.unheard_in_words();
        lines.extend(
            unheard.map(|says| status("aside-unheard", says, c.warning, &t).into_any_element()),
        );
        if place == CallBox::SettingsInShort {
            lines.truncate(1);
        }
        if lines.is_empty() {
            return None;
        }
        Some(
            div()
                .debug_selector(|| "aside".to_owned())
                .flex()
                .flex_col()
                .gap(px(2.0))
                .px(px(8.0))
                .pb(px(2.0))
                .children(lines)
                .into_any_element(),
        )
    }

    /// Who talks aside to you, and that in words.
    fn asides_to_you(&self, seats: &[VoiceStateDto]) -> Vec<(UserId, String)> {
        let me = self.client.user_id();
        let to_you = seats.iter().filter_map(|seat| {
            let aside = seat.aside.as_ref()?;
            if !aside.talking || !aside.to.has(me) {
                return None;
            }
            let others = aside.to.people().filter(|one| *one != me);
            let others: Vec<String> = others.map(|one| self.aside_name(one)).collect();
            let name = self.aside_name(seat.user_id);
            Some((seat.user_id, words::talks_to_you(&name, &others)))
        });
        to_you.collect()
    }

    fn unheard_in_words(&self) -> Option<String> {
        let unheard = self.client.unheard().into_iter();
        let names: Vec<String> = unheard.map(|one| self.aside_name(one)).collect();
        words::unheard(&names)
    }

    /// All that [`Self::render_aside`] says, for where there's only room for a sign.
    pub(crate) fn aside_in_words(&self) -> Option<AsideInWords> {
        let seats = self.client.voice_in(self.aside_call()?);
        let yours = self.client.talking_aside();
        let mut says = Vec::new();
        let mut wrong = false;
        if let Some(yours) = &yours {
            let (deaf, _) = self.deafened_or_not(yours, &seats);
            let chip = self.chip_in_words(yours, &seats);
            wrong = matches!(chip.tone, Tone::Warn | Tone::Bad);
            says.push(format!("{}. {}", chip.heading, chip.line));
            says.extend(words::deafened(&deaf));
        }
        let to_you = self.asides_to_you(&seats);
        let to_you_now = !to_you.is_empty();
        says.extend(to_you.into_iter().map(|(_, says)| says));
        let unheard = self.unheard_in_words();
        wrong |= unheard.is_some();
        says.extend(unheard);
        (!says.is_empty()).then(|| AsideInWords {
            says,
            held: yours.is_some_and(|yours| yours.held) || self.aside.holds.is_locked(),
            to_you: to_you_now,
            wrong,
        })
    }

    /// Your chip's words now.
    fn chip_in_words(&self, yours: &TalkingAside, seats: &[VoiceStateDto]) -> words::Chip {
        let names: Vec<String> = yours.to.iter().map(|one| self.aside_name(*one)).collect();
        let (_, hearing) = self.deafened_or_not(yours, seats);
        let key = self.aside_key().map(|key| key_label(&key));
        words::chip(yours, &names, &hearing, self.holding(key.as_deref()))
    }

    fn holding<'a>(&self, key: Option<&'a str>) -> Holding<'a> {
        Holding {
            key,
            locked: self.aside.holds.is_locked(),
            deafened: self.client.voice_choice().self_deaf,
        }
    }

    /// The names of those you chose who are deafened, and of those who aren't.
    fn deafened_or_not(
        &self,
        yours: &TalkingAside,
        seats: &[VoiceStateDto],
    ) -> (Vec<String>, Vec<String>) {
        let deaf = |user: &UserId| seats.iter().any(|s| s.user_id == *user && s.self_deaf);
        let (deaf, hearing): (Vec<UserId>, _) = yours.to.iter().partition(|user| deaf(user));
        let named = |users: Vec<UserId>| users.iter().map(|one| self.aside_name(*one)).collect();
        (named(deaf), named(hearing))
    }

    fn render_aside_chip(
        &self,
        place: CallBox,
        yours: &TalkingAside,
        seats: &[VoiceStateDto],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let names: Vec<String> = yours.to.iter().map(|one| self.aside_name(*one)).collect();
        let (_, hearing) = self.deafened_or_not(yours, seats);
        let key = self.aside_key().map(|key| key_label(&key));
        let holding = self.holding(key.as_deref());
        let says = self.chip_in_words(yours, seats);
        let line = match self.aside.setting_key {
            true => PRESS_A_KEY.to_owned(),
            false => says.line,
        };
        let short = place == CallBox::SettingsInShort;
        // In short there's no line under it to say that nobody hears you.
        let unheard = short && yours.held && matches!(says.tone, Tone::Warn | Tone::Bad);
        let lit = yours.held && !unheard;
        let ink = match (lit, unheard) {
            (true, _) => c.accent_text,
            (_, true) => tone_color(says.tone, &c),
            _ => c.text,
        };
        let heading = match short && self.aside.setting_key {
            true => "Press a key".to_owned(),
            false if unheard => line.split(':').next().unwrap_or(&line).to_owned(),
            false => says.heading.clone(),
        };
        let drawn_as = format!("aside-heading: {heading}");
        let hold = div()
            .id("aside-hold")
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{}. {line}", says.heading)))
            .map(reachable)
            .debug_selector(|| "aside-hold".to_owned())
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(5.0))
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(c.line)
            .cursor_pointer()
            .map(|d| match lit {
                true => d.bg(c.accent_pill).border_color(c.accent),
                false => d.hover(|s| s.bg(c.hover)),
            })
            .focus_visible(|s| s.border_color(c.focus_ring))
            .child(icon(Icon::TalkAside, 13.0, ink))
            .child(
                div()
                    .debug_selector(move || drawn_as)
                    .min_w_0()
                    .truncate()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink)
                    .child(heading),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.press_the_chip(cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.let_go_of_the_chip(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.let_go_of_the_chip(cx)),
            )
            // With Ctrl down by then, macOS's left button comes up as the right one.
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| this.let_go_of_the_chip(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| this.let_go_of_the_chip(cx)),
            )
            .on_click(cx.listener(|this, click, _, cx| {
                // The mouse held it for as long as it was down.
                if popover::pressed_at(click).is_none() {
                    this.lock_aside(cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    this.aside.menu.right_clicked(place, press, window, cx);
                    cx.notify();
                }),
            )
            .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                this.aside.menu.keyed(place, window, cx);
                cx.notify();
            }));
        let end = IconButton::new("aside-end", Icon::Close, "Stop talking aside")
            .build(&t)
            .debug_selector(|| "aside-end".to_owned())
            .on_click(cx.listener(|this, _, _, cx| this.end_aside(cx)));
        let key_words = match key.is_some() {
            true => "Change key",
            false => "Set a key",
        };
        let key_link = (!yours.held && !self.aside.setting_key).then(|| {
            form::link("aside-key", key_words, c.accent_text, &t)
                .debug_selector(|| "aside-key".to_owned())
                .on_click(cx.listener(|this, _, _, cx| this.ask_for_aside_key(cx)))
        });
        let line = status("aside-line", line, tone_color(says.tone, &c), &t);
        let through = words::through_a_hold(&names, &hearing, holding);
        div()
            .relative()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(hold)
                    .child(end),
            )
            .when(!short, |d| {
                d.child(
                    // As high as the highest of what a hold says, all in one place: the chip
                    // never moves under the hand that holds it.
                    div()
                        .grid()
                        .grid_cols(1)
                        .children(through.map(|(line, held)| {
                            let link = (!held).then(|| div().child(key_words));
                            in_one_place(line_and_link(div().child(line), link, &t)).invisible()
                        }))
                        .child(in_one_place(line_and_link(line, key_link, &t))),
                )
            })
            .children(self.render_aside_menu(place, yours, key.is_some(), cx))
            .into_any_element()
    }

    fn render_aside_menu(
        &self,
        place: CallBox,
        yours: &TalkingAside,
        has_key: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.aside.menu.target().filter(|at| **at == place)?;
        let mut menu = Menu::new("aside-menu", "Talking aside");
        for one in &yours.to {
            let remove = format!("Stop talking aside to {}", self.aside_name(*one));
            menu = menu.item(MenuItem::new(ChipAction::Remove(*one), remove));
        }
        menu = menu
            .item(MenuItem::new(ChipAction::End, "Stop talking aside").icon(Icon::Close))
            .separator();
        menu = match has_key {
            true => menu
                .item(MenuItem::new(ChipAction::SetKey, "Change the key to hold…"))
                .item(MenuItem::new(ChipAction::ClearKey, "Clear the key")),
            false => menu.item(MenuItem::new(ChipAction::SetKey, "Set a key to hold…")),
        };
        self.aside.menu.render(
            menu,
            |this: &mut Self| &mut this.aside.menu,
            |this, event, window, cx| this.aside_menu_chose(event, window, cx),
            &self.theme,
            cx,
        )
    }

    fn aside_menu_chose(
        &mut self,
        event: MenuEvent<ChipAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        self.aside.menu.close(window, cx);
        let MenuEvent::Chose(action) = event else {
            return;
        };
        match action {
            ChipAction::End => self.end_aside(cx),
            ChipAction::Remove(one) => self.aside_chose(super::AsideAction::Remove, one, cx),
            ChipAction::SetKey => self.ask_for_aside_key(cx),
            ChipAction::ClearKey => self.set_aside_key(None, cx),
        }
    }
}

/// The line under the chip, and beside it, if there's room, the way to set a key.
fn line_and_link(
    line: impl Styled + IntoElement,
    link: Option<impl Styled + IntoElement>,
    t: &Theme,
) -> Div {
    let small = px(t.size.caption);
    div()
        .flex()
        .flex_wrap()
        .items_start()
        .gap(Theme::space(2))
        .child(line.text_size(small).flex_1().min_w(px(96.0)))
        .children(link.map(|link| link.text_size(small)))
}

/// `what` in the only cell of its grid, over what else is there.
fn in_one_place(what: Div) -> Div {
    what.col_start(1).row_start(1)
}

/// A line that's read out when it changes, and wraps: in a narrow bar it's still all there.
pub(crate) fn status(
    id: impl Into<gpui::ElementId>,
    says: String,
    color: gpui::Hsla,
    t: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let says = SharedString::from(says);
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(says.clone())
        .text_size(px(t.size.caption))
        .text_color(color)
        .child(says)
}
