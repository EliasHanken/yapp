//! What you're saying to a bot, over the page and above what you write in: your words as they're
//! understood, that the call doesn't hear you, and the ways to send it or throw it away.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, deferred,
    div, point, prelude::FluentBuilder as _, px,
};
use yapp_client_core::ask::AskStep;
use yapp_client_core::speech::Readiness;
use yapp_domain::{ChannelId, ChannelKind};

use super::words;
use crate::icons::{Icon, icon};
use crate::sections::Part;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::scrollbar::Scrolls as _;

/// Wide enough for a sentence, and it fits the narrowest window.
const WIDTH: f32 = 420.0;
/// Clear of the composer.
const ABOVE: f32 = 96.0;

/// The key that sends what waits for you, on screen and for a screen reader.
struct SendKey {
    shown: &'static str,
    said: &'static str,
}

fn send_key() -> SendKey {
    match cfg!(target_os = "macos") {
        true => SendKey {
            shown: "⌘Enter",
            said: "Command Enter",
        },
        false => SendKey {
            shown: "Ctrl+Enter",
            said: "Control Enter",
        },
    }
}

impl Shell {
    /// Where the words go that are said in `call`.
    fn ask_place(&self, call: ChannelId) -> words::Place {
        let mut places = self.workspaces.iter();
        let open_to = places.find(|place| {
            let mut channels = place.channels.iter();
            channels.any(|one| one.id == call && one.kind == ChannelKind::Public)
        });
        words::Place {
            name: self.call_name(call),
            open_to: open_to.map(|place| place.name.clone()),
        }
    }

    /// The words a page up or down.
    pub(super) fn page_ask_words(&mut self, pages: f32, cx: &mut Context<Self>) {
        let words = &self.ask.words;
        let by = words.bounds().size.height * 0.8 * pages;
        let at = (words.offset().y - by).clamp(-words.max_offset().y, px(0.0));
        words.set_offset(point(px(0.0), at));
        cx.notify();
    }

    /// As many of the words as fit are in sight: the newest while you speak, and then from the
    /// first on.
    fn settle_ask_words(&mut self, step: AskStep) {
        let by_hand = matches!(step, AskStep::ByHand(_));
        let words = &self.ask.words;
        match step {
            AskStep::Opening | AskStep::Listening | AskStep::Understanding => {
                words.scroll_to_bottom()
            }
            // From there on it's yours to scroll.
            AskStep::ByHand(_) if self.ask.by_hand => {}
            AskStep::Waiting | AskStep::ByHand(_) => words.set_offset(point(px(0.0), px(0.0))),
        }
        self.ask.by_hand = by_hand;
    }

    pub(crate) fn render_ask_card(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let now = self.client.asking()?;
        self.settle_ask_words(now.step);
        let t = self.theme;
        let c = t.colors;
        let readiness = self.client.speech_readiness();
        let language = match &readiness {
            Some(Readiness::Ready { language }) => Some(language.as_str()),
            _ => None,
        };
        let words::Card {
            heading,
            below,
            words,
            understood,
        } = words::card(
            &self.ask_name(now.to),
            &now,
            &self.ask_place(now.channel),
            language,
        );
        let heading = SharedString::from(heading);
        let by_hand = matches!(now.step, AskStep::ByHand(_));
        let waits = by_hand || now.step == AskStep::Waiting;
        // Read out when it changes: that it begins, and then all that was understood. Not each
        // word as it comes, over your own voice.
        let said = match waits {
            true => SharedString::from(format!(
                "{heading}: {words}. {below} {}",
                match by_hand {
                    true => format!("{} sends it, Escape throws it away.", send_key().said),
                    false => "Escape takes it back.".to_owned(),
                }
            )),
            false => SharedString::from(format!("{heading}. {below}")),
        };
        let away = match now.step {
            AskStep::Waiting => "Take it back",
            _ => "Throw away",
        };
        let away = button::secondary_button("ask-away", away, &t)
            .debug_selector(|| "ask-away".into())
            .on_click(cx.listener(|this, _, _, cx| this.throw_ask_away(cx)));
        // A key or the mouse sends it by coming up.
        let is_locked = self.ask.holds.locked && now.step.is_listening();
        let send = (is_locked || by_hand).then(|| {
            button::primary_button("ask-send", "Send", true, &t)
                .debug_selector(|| "ask-send".into())
                .on_click(cx.listener(|this, _, _, cx| this.send_ask(cx)))
        });
        let hint = match now.step {
            AskStep::Waiting => "Esc takes it back".to_owned(),
            AskStep::ByHand(_) => format!("{} sends it · Esc throws it away", send_key().shown),
            _ if send.is_some() => "Esc throws it away".to_owned(),
            _ => "Let go to send · Esc throws it away".to_owned(),
        };
        let height = window.viewport_size().height - px(ABOVE) - Theme::space(3);
        let shown = {
            let (client, scroll) = (self.client.clone(), self.ask.words.clone());
            let (asking, in_front) = (now.clone(), self.window_active);
            move |_: Vec<gpui::Bounds<Pixels>>, _: &mut Window, _: &mut gpui::App| {
                if in_front {
                    client.ask_is_shown(&asking, scroll.max_offset().y <= px(1.0));
                }
            }
        };
        let card = div()
            .id("ask-card")
            .debug_selector(|| "ask-card".into())
            .role(Role::Status)
            .aria_label(said)
            .occlude()
            .w_full()
            .max_h(height)
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .p(Theme::space(3))
            .rounded(px(t.radius.lg))
            .bg(c.panel)
            .border_1()
            .border_color(c.edge_focus)
            .shadow_lg()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(icon(Icon::Actions, 16.0, c.accent_text))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.size.body))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.text)
                            .child(heading),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "ask-words".into())
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .on_children_prepainted(shown)
                    .text_size(px(t.size.title))
                    .text_color(match understood {
                        true => c.text,
                        false => c.muted,
                    })
                    .child(
                        div()
                            .id("ask-words")
                            .min_h_0()
                            .child(SharedString::from(words))
                            .scrolls_with(&self.ask.words, &t),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(below),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(hint),
                    )
                    .child(away)
                    .when_some(send, |d, send| d.child(send)),
            );
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(ABOVE))
                .px(Theme::space(3))
                .flex()
                .justify_center()
                .track_focus(&self.cards.ask)
                .child(
                    div()
                        .w(px(WIDTH))
                        .max_w_full()
                        .child(self.toast_room.keeps_off(Part::Shell))
                        // Over all of it: it goes by itself once you could read it.
                        .child(deferred(card)),
                )
                .into_any_element(),
        )
    }
}
