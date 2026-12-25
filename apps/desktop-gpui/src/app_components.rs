//! What apps add to the channel (M3 slice 5): the card, the buttons and the select on a
//! bot's message, the last two of which send what you pick to its bot and show while it
//! answers or that it didn't; and the bot's answers only you see, above the composer until
//! dismissed or a minute has passed. All drawn by us from plain values the server checked:
//! labels are text, nothing more.

use std::time::Duration;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::MessageView;
use yapp_client_core::interactions::{InteractionState, InteractionTarget};
use yapp_client_core::panels::PanelKey;
use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::interactions::{ButtonDto, ButtonStyle, ComponentDto, SelectDto};
use yapp_protocol::widgets::WidgetNode;

use crate::app_nodes::{CARD_HEIGHT, Place, cut_off};
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::theme::{Theme, ThemeColors};
use crate::ui::button::ghost_button;
use crate::ui::focus::reachable;
use crate::ui::icon_button::icon_button;

/// The widest a card gets, as a poll's.
const CARD_WIDTH: f32 = 420.0;

/// What you did with a component, and what it said (for the answer's card).
enum Pick {
    Click { label: String },
    Choose { value: String, label: String },
}

/// A message's components, with what they're on.
struct On {
    channel: ChannelId,
    message: MessageId,
    local_id: i64,
    bot: String,
}

impl Shell {
    /// The card, note, buttons and select on `row`, a bot's message, under its text.
    pub(crate) fn render_components(
        &mut self,
        row: &MessageView,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if row.components.is_empty() {
            return None;
        }
        let on = On {
            channel: self.channel?,
            message: row.id?,
            local_id: row.local_id,
            bot: if row.author.display_name.is_empty() {
                row.author.username.clone()
            } else {
                row.author.display_name.clone()
            },
        };
        let mut buttons = Vec::new();
        let mut selects = Vec::new();
        let mut note = None;
        let mut card = None;
        for (i, component) in row.components.iter().enumerate() {
            match component {
                ComponentDto::Button(b) => buttons.push(self.render_button(&on, i, b, cx)),
                ComponentDto::Select(s) => selects.push(self.render_select(&on, i, s, cx)),
                ComponentDto::Note(n) => note = Some(self.render_note(&n.text)),
                ComponentDto::Card(shown) => {
                    card = Some(self.render_card(&on, &shown.content, cx));
                }
                // Kinds this build doesn't know: left out.
                ComponentDto::Unknown(_) => {}
            }
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                // Air above the buttons and below them, so a run of bot messages with
                // buttons doesn't read as one wall.
                .pt(px(6.0))
                .pb(Theme::space(2))
                .children(card)
                .children(note)
                .when(!buttons.is_empty(), |d| {
                    d.child(div().flex().flex_wrap().gap(px(6.0)).children(buttons))
                })
                .children(selects)
                .into_any_element(),
        )
    }

    /// A bot's card under its text: one group to a screen reader, which says all of it. One
    /// that's too high is cut off, with a button to see the rest.
    fn render_card(
        &mut self,
        on: &On,
        content: &[WidgetNode],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let place = Place::Card {
            message: on.local_id,
        };
        let nodes = self.render_nodes(on.channel, place, &mut 0, content, cx);
        let said = self.node_reader(on.channel).spoken(content);
        let message = on.local_id;
        let tall = self.nodes.tall.contains(&message);
        let whole = self.nodes.whole.contains(&message);
        let shell = cx.weak_entity();
        let nodes = cut_off(nodes, whole, move |height, cx| {
            if (height > px(CARD_HEIGHT)) == tall {
                return;
            }
            // The next frame draws the button, or no longer does.
            let shell = shell.clone();
            cx.defer(move |cx| {
                let _ = shell.update(cx, |s, cx| {
                    match tall {
                        true => s.nodes.tall.remove(&message),
                        false => s.nodes.tall.insert(message),
                    };
                    cx.notify();
                });
            });
        });
        let more = tall.then(|| {
            let label = if whole { "Show less" } else { "Show all" };
            let id = SharedString::from(format!("{}-more", place.key()));
            div()
                .flex()
                .child(
                    ghost_button(id, label, &t)
                        .aria_expanded(whole)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            // Not the row's own click.
                            cx.stop_propagation();
                            if !this.nodes.whole.remove(&message) {
                                this.nodes.whole.insert(message);
                            }
                            cx.notify();
                        })),
                )
        });
        div()
            .id(SharedString::from(place.key()))
            .role(Role::Group)
            .aria_label(SharedString::from(said))
            .w_full()
            .max_w(px(CARD_WIDTH))
            .p(Theme::space(3))
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .text_size(px(t.size.small))
            .child(nodes)
            .children(more)
            .into_any_element()
    }

    /// A bot's quiet line above its buttons: what changed, say, when it updated the
    /// message in place.
    fn render_note(&self, text: &str) -> AnyElement {
        let t = self.theme;
        div()
            .text_size(px(t.size.caption))
            .text_color(t.colors.muted)
            .truncate()
            .child(text.to_owned())
            .into_any_element()
    }

    fn state_of(&self, on: &On, custom_id: &str) -> Option<InteractionState> {
        let target = InteractionTarget::Component {
            message: on.message,
            custom_id: custom_id.to_owned(),
        };
        self.client.interaction(&target).map(|p| p.state)
    }

    fn render_button(
        &self,
        on: &On,
        i: usize,
        button: &ButtonDto,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let state = self.state_of(on, &button.custom_id);
        let (channel, message, bot) = (on.channel, on.message, on.bot.clone());
        let (custom_id, label) = (button.custom_id.clone(), button.label.clone());
        let for_tests = custom_id.clone();
        chip(
            SharedString::from(format!("component-{}-{i}", on.local_id)),
            &button.label,
            button.style,
            state,
            &on.bot,
            &t,
        )
        .debug_selector(move || format!("component-{for_tests}"))
        .when(state != Some(InteractionState::Waiting), |d| {
            d.on_click(cx.listener(move |this, _, _, cx| {
                this.pick(
                    channel,
                    message,
                    bot.clone(),
                    custom_id.clone(),
                    Pick::Click {
                        label: label.clone(),
                    },
                    cx,
                )
            }))
        })
        .into_any_element()
    }

    /// A select: its placeholder, which opens its options as chips below it.
    fn render_select(
        &self,
        on: &On,
        i: usize,
        select: &SelectDto,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let state = self.state_of(on, &select.custom_id);
        let open = self
            .open_select
            .as_ref()
            .is_some_and(|(m, id)| *m == on.message && *id == select.custom_id);
        let placeholder = select.placeholder.as_deref().unwrap_or("Choose…");
        let key = (on.message, select.custom_id.clone());
        let toggle = chip(
            SharedString::from(format!("component-{}-{i}", on.local_id)),
            placeholder,
            ButtonStyle::Secondary,
            state,
            &on.bot,
            &t,
        )
        .aria_expanded(open)
        .child(icon(Icon::Disclose, 12.0, c.muted))
        .when(state != Some(InteractionState::Waiting), |d| {
            d.on_click(cx.listener(move |this, _, _, cx| {
                this.open_select = match this.open_select.take() {
                    Some(was) if was == key => None,
                    _ => Some(key.clone()),
                };
                cx.notify();
            }))
        });
        let options = open.then(|| {
            let chips = select.options.iter().enumerate().map(|(n, option)| {
                let (channel, message, bot) = (on.channel, on.message, on.bot.clone());
                let (custom_id, value) = (select.custom_id.clone(), option.value.clone());
                let label = option.label.clone();
                chip(
                    SharedString::from(format!("component-{}-{i}-{n}", on.local_id)),
                    &option.label,
                    ButtonStyle::Secondary,
                    None,
                    &on.bot,
                    &t,
                )
                .role(Role::MenuItem)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_select = None;
                    let pick = Pick::Choose {
                        value: value.clone(),
                        label: label.clone(),
                    };
                    this.pick(channel, message, bot.clone(), custom_id.clone(), pick, cx)
                }))
            });
            div()
                .id(SharedString::from(format!(
                    "component-{}-{i}-options",
                    on.local_id
                )))
                .role(Role::Menu)
                .aria_label(SharedString::from(placeholder.to_owned()))
                .flex()
                .flex_wrap()
                .gap(Theme::space(1))
                .children(chips)
        });
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(div().flex().child(toggle))
            .children(options)
            .into_any_element()
    }

    fn pick(
        &mut self,
        channel: ChannelId,
        message: MessageId,
        bot: String,
        custom_id: String,
        pick: Pick,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            match pick {
                Pick::Click { label } => {
                    client
                        .click(channel, message, &bot, &custom_id, &label)
                        .await
                }
                Pick::Choose { value, label } => {
                    client
                        .select_option(channel, message, &bot, &custom_id, &value, &label)
                        .await
                }
            }
        });
        self.sent_to_app(job, cx);
    }

    /// An app was used (`job` sends it): redraw while it answers, and say if it failed.
    pub(crate) fn sent_to_app(
        &mut self,
        job: crate::job::Answer<Result<(), yapp_client_core::ClientError>>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.redraw_when_interactions_change(cx);
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => s.show_failure(Some("Not sent to the app"), &e, cx),
                    Err(e) => s.show_problem(format!("Not sent to the app: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Bots' answers only you see in the open channel to what wasn't a message's button
    /// (a command, or one on a panel you left), above the composer: the newest few, each
    /// saying what you did that it answers. They go by themselves after a while, not while
    /// the pointer is on them.
    pub(crate) fn render_answer_cards(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.render_answers(AnswersAt::Composer, cx)
    }

    /// The newest answer only you see to the buttons of the open `panel`, on it, or to
    /// what else would show above the message box, which is under it.
    pub(crate) fn render_answers_on(
        &self,
        panel: &PanelKey,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.render_answers(AnswersAt::Panel(panel), cx)
    }

    /// The answers only you see to `message`'s buttons and select, in the timeline under
    /// it (#166).
    pub(crate) fn render_answers_under(
        &self,
        message: MessageId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.render_answers(AnswersAt::Message(message), cx)
    }

    /// The answer cards that belong `at` a place.
    fn render_answers(&self, at: AnswersAt<'_>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mut cards: Vec<_> = self
            .client
            .answer_cards(self.channel?, self.answer_cards_held)
            .into_iter()
            .filter(|card| match at {
                AnswersAt::Message(message) => card.under == Some(message),
                AnswersAt::Composer => card.under.is_none(),
                AnswersAt::Panel(panel) => {
                    let on_another =
                        |place: &PanelKey| place != panel && self.panel_here(place).is_some();
                    card.under.is_none() && !card.place.as_ref().is_some_and(on_another)
                }
            })
            .collect();
        if let AnswersAt::Panel(_) = at {
            // More would leave the page no room in a low window. The one before shows once
            // this one goes.
            cards.drain(..cards.len().saturating_sub(1));
        }
        if cards.is_empty() {
            return None;
        }
        let id = match at {
            AnswersAt::Message(message) => SharedString::from(format!("answer-cards-{message}")),
            AnswersAt::Composer | AnswersAt::Panel(_) => SharedString::from("answer-cards"),
        };
        let quiet = matches!(at, AnswersAt::Message(_));
        // On a panel nothing else says that it came.
        let role = match at {
            AnswersAt::Panel(_) => Role::Status,
            AnswersAt::Composer | AnswersAt::Message(_) => Role::Note,
        };
        Some(
            div()
                .id(id)
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .mt(px(if quiet { 4.0 } else { 0.0 }))
                .mb(Theme::space(1))
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.answer_cards_held = *hovered;
                    if !*hovered {
                        this.fade_answer_cards(cx);
                    }
                    cx.notify();
                }))
                // Under a message's buttons, an answer is a quiet line; above the
                // composer, a card saying which command it answers.
                .children(cards.into_iter().map(|card| match quiet {
                    true => self.render_quiet_answer(card, cx).into_any_element(),
                    false => self.render_answer_card(card, role, cx).into_any_element(),
                }))
                .into_any_element(),
        )
    }

    /// One answer only you see: what it answers, from which bot, its words, Dismiss.
    fn render_answer_card(
        &self,
        card: yapp_client_core::interactions::EphemeralView,
        role: Role,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let id = card.interaction_id;
        let m = card.message;
        let bot = if m.author.display_name.is_empty() {
            m.author.username
        } else {
            m.author.display_name
        };
        let line = card_line(card.cause.as_deref(), &bot);
        div()
            .id(SharedString::from(format!("ephemeral-{id}")))
            .role(role)
            .aria_label(SharedString::from(format!("{line}: {}", m.body)))
            .relative()
            .flex()
            .items_start()
            .gap(Theme::space(2))
            .pl(Theme::space(3))
            .pr(Theme::space(2))
            .py(Theme::space(2))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .overflow_hidden()
            // A mark at its edge: this is for you alone.
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.0))
                    .bg(c.accent),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(Theme::space(1))
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(icon(Icon::ShowYourShare, 12.0, c.muted))
                            .child(div().truncate().child(line)),
                    )
                    .child(div().text_size(px(t.size.body)).line_clamp(6).child(m.body)),
            )
            .child(
                icon_button(
                    SharedString::from(format!("ephemeral-dismiss-{id}")),
                    Icon::Close,
                    "Dismiss",
                    &t,
                )
                .size(px(20.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.client.dismiss_ephemeral(id);
                    cx.notify();
                })),
            )
    }

    /// An answer only you see to a message's button, as a quiet line under it: "Only you
    /// can see this", its words, Dismiss.
    fn render_quiet_answer(
        &self,
        card: yapp_client_core::interactions::EphemeralView,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let id = card.interaction_id;
        let body = card.message.body;
        div()
            .id(SharedString::from(format!("ephemeral-{id}")))
            .role(Role::Note)
            .aria_label(SharedString::from(format!("{ONLY_YOU}: {body}")))
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .text_size(px(t.size.caption))
            .child(icon(Icon::ShowYourShare, 12.0, c.muted))
            .child(
                div()
                    .flex_none()
                    .text_color(c.muted)
                    .child(format!("{ONLY_YOU} ·")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .line_clamp(3)
                    .text_color(c.text)
                    .child(body),
            )
            .child(
                div()
                    .id(SharedString::from(format!("ephemeral-dismiss-{id}")))
                    .role(Role::Button)
                    .aria_label("Dismiss")
                    .map(reachable)
                    .flex_none()
                    .px(Theme::space(1))
                    .rounded(px(t.radius.sm))
                    .text_color(c.muted)
                    .cursor_pointer()
                    .hover(|s| s.bg(c.hover).text_color(c.text))
                    .focus_visible(|s| s.text_color(c.text))
                    .child("Dismiss")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.client.dismiss_ephemeral(id);
                        cx.notify();
                    })),
            )
    }

    /// Redraw when the open channel's next answer card goes by itself, until none is left.
    pub(crate) fn fade_answer_cards(&mut self, cx: &mut Context<Self>) {
        self.answer_card_fade = Some(cx.spawn(async move |this, cx| {
            loop {
                let next = this.update(cx, |s, _| {
                    s.channel.and_then(|ch| s.client.next_card_change(ch))
                });
                let Ok(Some(wait)) = next else { return };
                // At least a moment: a card past its time goes when next drawn.
                let wait = wait.max(Duration::from_millis(500));
                cx.background_executor().timer(wait).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
    }

    /// Escape in an empty composer: the newest answer card goes. Whether there was one.
    pub(crate) fn dismiss_newest_card(&mut self) -> bool {
        let Some(channel) = self.channel else {
            return false;
        };
        let newest = self.client.answer_cards(channel, false).pop();
        newest.is_some_and(|card| {
            self.client.dismiss_ephemeral(card.interaction_id);
            true
        })
    }

    /// Whether an answer card shows in the open channel (Escape may dismiss it).
    pub(crate) fn has_answer_cards(&self) -> bool {
        self.channel.is_some_and(|ch| {
            !self
                .client
                .answer_cards(ch, self.answer_cards_held)
                .is_empty()
        })
    }
}

/// Where answers only you see are shown.
#[derive(Clone, Copy)]
enum AnswersAt<'a> {
    /// Under the message whose button or select was used.
    Message(MessageId),
    /// Above the composer: to a command, or to a button that isn't there with it.
    Composer,
    /// On the panel whose button was pressed.
    Panel(&'a PanelKey),
}

/// What marks an answer as yours alone.
const ONLY_YOU: &str = "Only you can see this";

/// A card's first line: what it answers, from which bot, for whom.
fn card_line(cause: Option<&str>, bot: &str) -> String {
    match cause {
        Some(cause) => format!("{cause} · {bot} · only you can see this"),
        None => format!("{bot} · only you can see this"),
    }
}

/// What a screen reader says for a bot's button called `label`.
pub(crate) fn spoken(label: &str, state: Option<InteractionState>, bot: &str) -> String {
    match state {
        None => label.to_owned(),
        Some(InteractionState::Waiting) => format!("{label}, waiting for {bot}"),
        Some(InteractionState::Failed) => format!("{label}, {bot} didn't answer"),
    }
}

/// A bot's button, in our style: `style` sets its colours (primary in the accent);
/// waiting, it says so and takes no clicks; failed, it says `bot` didn't answer.
pub(crate) fn chip(
    id: SharedString,
    label: &str,
    style: ButtonStyle,
    state: Option<InteractionState>,
    bot: &str,
    t: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let c: ThemeColors = t.colors;
    let (fill, ink, edge) = match style {
        ButtonStyle::Primary => (c.accent_strong, c.on_strong, c.accent_strong),
        ButtonStyle::Danger => (c.bg, c.danger, c.danger),
        ButtonStyle::Secondary | ButtonStyle::Unknown => (c.bg, c.text, c.line),
    };
    let (edge, glyph) = match state {
        None => (edge, None),
        Some(InteractionState::Waiting) => (c.muted, Some((Icon::Pending, c.muted))),
        Some(InteractionState::Failed) => (c.danger, Some((Icon::Failed, c.danger))),
    };
    let primary = style == ButtonStyle::Primary;
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(SharedString::from(spoken(label, state, bot)))
        .map(reachable)
        .flex()
        .items_center()
        .gap(px(4.0))
        .h(px(28.0))
        .px(px(10.0))
        .rounded(px(t.radius.sm))
        .border_1()
        .border_color(edge)
        .bg(fill)
        .shadow_sm()
        .text_size(px(t.size.small))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .cursor_pointer()
        .when(primary, |d| {
            d.hover(|s| s.opacity(0.9)).active(|s| s.opacity(0.75))
        })
        .when(!primary, |d| {
            d.hover(|s| s.bg(c.hover))
                .active(|s| s.bg(c.hover).border_color(c.muted))
        })
        .focus_visible(|s| s.border_color(c.focus_ring))
        .children(glyph.map(|(g, color)| icon(g, 12.0, color)))
        .child(label.to_owned())
}
