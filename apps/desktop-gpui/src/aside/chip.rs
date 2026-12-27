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
use crate::voice::tone_color;

/// What the chip's menu does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChipAction {
    End,
    Remove(UserId),
    SetKey,
    ClearKey,
}

/// While the next key pressed becomes the one to hold.
const PRESS_A_KEY: &str = "Press a key: an F-key, Space or A to Z (Escape cancels). An F-key is \
     the sure choice: an input method can take a letter while you write.";

impl Shell {
    /// Before each draw: a closed menu gives the keys back.
    pub(crate) fn settle_aside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.aside.menu.settle(window, cx);
    }

    /// The part of your bar about talking aside, if there's anything to say.
    pub(crate) fn render_aside(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let call = self.aside_call()?;
        let t = self.theme;
        let c = t.colors;
        let me = self.client.user_id();
        let seats = self.client.voice_in(call);
        let mut lines: Vec<AnyElement> = Vec::new();
        if let Some(yours) = self.client.talking_aside() {
            lines.push(self.render_aside_chip(&yours, &seats, cx));
            let (deaf, _) = self.deafened_or_not(&yours, &seats);
            let deaf = words::deafened(&deaf)
                .map(|says| status("aside-deaf", says, c.muted, &t).into_any_element());
            lines.extend(deaf);
        }
        for seat in &seats {
            let to_you =
                |aside: &&yapp_protocol::aside::AsideDto| aside.talking && aside.to.has(me);
            let Some(aside) = seat.aside.as_ref().filter(to_you) else {
                continue;
            };
            let others: Vec<String> = (aside.to.people())
                .filter(|one| *one != me)
                .map(|one| self.aside_name(one))
                .collect();
            let says = words::talks_to_you(&self.aside_name(seat.user_id), &others);
            let id = SharedString::from(format!("aside-from-{}", seat.user_id));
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
        let unheard: Vec<String> = (self.client.unheard().into_iter())
            .map(|one| self.aside_name(one))
            .collect();
        let unheard = words::unheard(&unheard);
        lines.extend(
            unheard.map(|says| status("aside-unheard", says, c.warning, &t).into_any_element()),
        );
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
        yours: &TalkingAside,
        seats: &[VoiceStateDto],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let names: Vec<String> = yours.to.iter().map(|one| self.aside_name(*one)).collect();
        let (_, hearing) = self.deafened_or_not(yours, seats);
        let key = self.aside_key().map(|key| key_label(&key));
        let holding = Holding {
            key: key.as_deref(),
            locked: self.aside.holds.is_locked(),
            deafened: self.client.voice_choice().self_deaf,
            room_hears: self.client.mic_open() && self.client.microphone_held_back().is_none(),
        };
        let says = words::chip(yours, &names, &hearing, holding);
        let line = match self.aside.setting_key {
            true => PRESS_A_KEY.to_owned(),
            false => says.line,
        };
        let ink = match yours.held {
            true => c.accent_text,
            false => c.text,
        };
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
            .map(|d| match yours.held {
                true => d.bg(c.accent_pill).border_color(c.accent),
                false => d.hover(|s| s.bg(c.hover)),
            })
            .focus_visible(|s| s.border_color(c.focus_ring))
            .child(icon(Icon::TalkAside, 13.0, ink))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink)
                    .child(says.heading),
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
                cx.listener(|this, press, window, cx| {
                    this.aside.menu.right_clicked((), press, window, cx);
                    cx.notify();
                }),
            )
            .on_action(cx.listener(|this, _: &ShowMenu, window, cx| {
                this.aside.menu.keyed((), window, cx);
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
            .child(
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
            .children(self.render_aside_menu(yours, key.is_some(), cx))
            .into_any_element()
    }

    fn render_aside_menu(
        &self,
        yours: &TalkingAside,
        has_key: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.aside.menu.target()?;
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
fn status(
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
