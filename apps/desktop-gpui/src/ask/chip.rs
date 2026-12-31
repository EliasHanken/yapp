//! The chip in your call's box: whom you'd ask, a button to hold, and its menu.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ask::AskStep;
use yapp_client_core::speech::{Language, NoSpeech, Readiness, Standing};
use yapp_domain::UserId;

use super::key::Silent;
use super::words;
use crate::aside::{PRESS_A_KEY, status};
use crate::form::link;
use crate::icons::{Icon, icon};
use crate::popover;
use crate::push_to_talk::key_label;
use crate::shell::Shell;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{Menu, MenuEvent, MenuItem, ShowMenu};
use crate::voice::{CallBox, tone_color};

/// What the chip's menu does.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ChipAction {
    Ask(UserId),
    /// Understand this language, by its id.
    Speak(String),
    SetKey,
    ClearKey,
}

impl Shell {
    /// The part of your call's box about asking, where there's a bot to ask.
    pub(crate) fn render_ask(&self, place: CallBox, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let silent = self.ask_silences_you();
        let Some(whom) = self.asks_whom() else {
            // Nobody to ask here, and you hold it still since the last call.
            let says = words::silence(silent)?;
            let line = status("ask-line", says.to_owned(), c.warning, &t);
            return Some(
                div()
                    .debug_selector(|| "ask".to_owned())
                    .px(px(8.0))
                    .pb(px(2.0))
                    .child(line)
                    .children(self.render_go_on_talking(silent, cx))
                    .into_any_element(),
            );
        };
        let now = self.client.asking();
        let readiness = self.client.speech_readiness();
        let cant = matches!(readiness, Some(Readiness::Not(_)));
        let key = self.ask_key().map(|key| key_label(&key));
        let (says, tone) = match self.ask.setting_key {
            true => (PRESS_A_KEY.to_owned(), crate::voice::Tone::Quiet),
            false => words::line(
                whom,
                readiness.as_ref(),
                now.as_ref(),
                silent,
                key.as_deref(),
            ),
        };
        let listens = now.as_ref().is_some_and(|now| now.step.is_listening());
        let held = listens || matches!(silent, Silent::Down | Silent::Locked);
        let ink = match (held, cant) {
            (true, _) => c.accent_text,
            (false, true) => c.muted,
            (false, false) => c.text,
        };
        // In short there's no line under it. The card says all but this, which matters most.
        let short = place == CallBox::SettingsInShort;
        let short = short && silent == Silent::No && !self.ask.setting_key;
        let heading = SharedString::from(format!("Ask {}", whom.bot.display_name));
        let hold = div()
            .id("ask-hold")
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{heading}. {says}")))
            .map(reachable)
            .debug_selector(|| "ask-hold".to_owned())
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
            .map(|d| match held {
                true => d.bg(c.accent_pill).border_color(c.accent),
                false => d.hover(|s| s.bg(c.hover)),
            })
            .focus_visible(|s| s.border_color(c.focus_ring))
            .child(icon(Icon::Actions, 13.0, ink))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink)
                    .child(heading),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.press_ask(window, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.let_go_of_ask_chip(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.let_go_of_ask_chip(cx)),
            )
            // With Ctrl down by then, macOS's left button comes up as the right one.
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| this.let_go_of_ask_chip(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| this.let_go_of_ask_chip(cx)),
            )
            .on_click(cx.listener(|this, click, window, cx| {
                // The mouse held it for as long as it was down.
                if popover::pressed_at(click).is_none() {
                    this.lock_ask(window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    this.ask.menu.right_clicked(place, press, window, cx);
                    this.look_whom_to_ask(cx);
                }),
            )
            .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                this.ask.menu.keyed(place, window, cx);
                this.look_whom_to_ask(cx);
            }));
        let more = IconButton::new("ask-more", Icon::Unfold, "Whom to ask, and the key")
            .build(&t)
            .debug_selector(|| "ask-more".to_owned())
            .on_click(cx.listener(move |this, click, window, cx| {
                this.ask.menu.button_clicked(place, click, window, cx);
                this.look_whom_to_ask(cx);
            }));
        Some(
            div()
                .debug_selector(|| "ask".to_owned())
                .relative()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .px(px(8.0))
                .pb(px(2.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(hold)
                        .child(more),
                )
                .when(!short, |d| {
                    d.child(status("ask-line", says, tone_color(tone, &c), &t))
                })
                .children(
                    (!listens)
                        .then(|| self.render_go_on_talking(silent, cx))
                        .flatten(),
                )
                .children(self.render_ask_menu(place, key.is_some(), cx))
                .into_any_element(),
        )
    }

    /// One press for the call to hear you again, where no key or button has to come up for it.
    fn render_go_on_talking(&self, silent: Silent, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let link = matches!(silent, Silent::Locked | Silent::Unseen).then(|| {
            link("ask-talk", "Go on talking", t.colors.accent_text, &t)
                .debug_selector(|| "ask-talk".to_owned())
                .on_click(cx.listener(|this, _, _, cx| this.go_on_talking(cx)))
        });
        link.map(|link| link.into_any_element())
    }

    /// What the rail says of it, where the box isn't: that the call doesn't hear you.
    pub(crate) fn ask_in_words(&self) -> Option<String> {
        let silence = words::silence(self.ask_silences_you()).map(str::to_owned);
        let Some(now) = self.client.asking() else {
            return silence;
        };
        let name = self.ask_name(now.to);
        let says = match now.step {
            AskStep::Opening | AskStep::Listening => {
                return Some(format!("You're asking {name}. The call doesn't hear you"));
            }
            AskStep::Understanding | AskStep::Waiting => format!("About to be sent to {name}"),
            AskStep::ByHand(_) => format!("What you said to {name} waits for you to send it"),
        };
        Some(match silence {
            Some(silence) => format!("{says}. {silence}"),
            None => says,
        })
    }

    /// Which of `languages` is understood now, by its id.
    fn speaks(&self, languages: &[Language]) -> Option<String> {
        let (Readiness::Ready { language }
        | Readiness::ToFetch { language }
        | Readiness::Fetching { language }) = self.client.speech_readiness()?
        else {
            return None;
        };
        let it = languages.iter().find(|one| one.name == language)?;
        Some(it.id.clone())
    }

    fn render_ask_menu(
        &self,
        place: CallBox,
        has_key: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.ask.menu.target().filter(|at| **at == place)?;
        let asks = self.asks_whom().map(|whom| whom.bot.id);
        let mut menu = Menu::new("ask-menu", "Asking aloud");
        for one in &self.ask.whom {
            let id = one.bot.id;
            let label = format!("Ask {}", one.bot.display_name);
            let mut item = MenuItem::new(ChipAction::Ask(id), label).checked(asks == Some(id));
            if let Some(words::Owner::Other(owner)) = &one.of {
                item = item.detail(format!("{owner}'s agent"));
            }
            menu = menu.item(item);
        }
        menu = menu.separator();
        let languages = self.client.speech_languages();
        let gone = Readiness::Not(NoSpeech::NotTheChosenOne);
        let is_gone = self.client.speech_readiness() == Some(gone);
        if languages.len() > 1 || is_gone && !languages.is_empty() {
            let now = self.speaks(&languages);
            for one in languages {
                let label = format!("Speak {}", one.name);
                let is_it = now.as_ref() == Some(&one.id);
                let mut item = MenuItem::new(ChipAction::Speak(one.id), label).checked(is_it);
                if one.standing != Standing::Ready {
                    item = item.detail("Needs a model from Apple");
                }
                menu = menu.item(item);
            }
            menu = menu.separator();
        }
        menu = match has_key {
            true => menu
                .item(MenuItem::new(ChipAction::SetKey, "Change the key to hold…"))
                .item(MenuItem::new(ChipAction::ClearKey, "Clear the key")),
            false => menu.item(MenuItem::new(ChipAction::SetKey, "Set a key to hold…")),
        };
        self.ask.menu.render(
            menu,
            |this: &mut Self| &mut this.ask.menu,
            |this, event, window, cx| {
                cx.notify();
                this.ask.menu.close(window, cx);
                match event {
                    MenuEvent::Chose(ChipAction::Ask(bot)) => {
                        let client = this.client.clone();
                        this.voice_job(async move { client.set_asked_last(bot).await }, cx);
                    }
                    MenuEvent::Chose(ChipAction::Speak(language)) => {
                        let client = this.client.clone();
                        let chosen = async move { client.choose_speech_language(&language).await };
                        this.voice_job(chosen, cx);
                    }
                    MenuEvent::Chose(ChipAction::SetKey) => this.wait_for_ask_key(cx),
                    MenuEvent::Chose(ChipAction::ClearKey) => this.set_ask_key(None, cx),
                    _ => {}
                }
            },
            &self.theme,
            cx,
        )
    }
}
