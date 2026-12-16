//! What apps add to the channel (M3 slice 5): the buttons and the select on a bot's
//! message, which send what you pick to its bot and show while it answers or that it
//! didn't; and the bot's answers only you see, above the composer until dismissed. All
//! drawn by us from plain values the server checked: labels are text, nothing more.

use gpui::{
    AnyElement, Context, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use yapp_client_core::cache::MessageView;
use yapp_client_core::interactions::{InteractionState, InteractionTarget};
use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::interactions::{ButtonDto, ButtonStyle, ComponentDto, SelectDto};

use crate::icons::{Icon, icon, icon_button};
use crate::shell::Shell;
use crate::theme::{Theme, ThemeColors};

/// Answers only for you shown at once; older ones wait until these are dismissed.
const EPHEMERAL_SHOWN: usize = 3;

/// What you did with a component.
enum Pick {
    Click,
    Choose(String),
}

/// A message's components, with what they're on.
struct On {
    channel: ChannelId,
    message: MessageId,
    local_id: i64,
    bot: String,
}

impl Shell {
    /// The buttons and select on `row`, a bot's message, under its text.
    pub(crate) fn render_components(
        &self,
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
        for (i, component) in row.components.iter().enumerate() {
            match component {
                ComponentDto::Button(b) => buttons.push(self.render_button(&on, i, b, cx)),
                ComponentDto::Select(s) => selects.push(self.render_select(&on, i, s, cx)),
                // Kinds this build doesn't know: left out.
                ComponentDto::Unknown => {}
            }
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .pt(Theme::space(1))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(Theme::space(1))
                        .children(buttons),
                )
                .children(selects)
                .into_any_element(),
        )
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
        let c = t.colors;
        let state = self.state_of(on, &button.custom_id);
        let tone = match button.style {
            ButtonStyle::Primary => c.accent,
            ButtonStyle::Danger => c.danger,
            ButtonStyle::Secondary | ButtonStyle::Unknown => c.ink,
        };
        let (channel, message, bot) = (on.channel, on.message, on.bot.clone());
        let custom_id = button.custom_id.clone();
        chip(
            SharedString::from(format!("component-{}-{i}", on.local_id)),
            &button.label,
            tone,
            state,
            &on.bot,
            &t,
        )
        .when(state != Some(InteractionState::Waiting), |d| {
            d.on_click(cx.listener(move |this, _, _, cx| {
                this.pick(
                    channel,
                    message,
                    bot.clone(),
                    custom_id.clone(),
                    Pick::Click,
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
            c.ink,
            state,
            &on.bot,
            &t,
        )
        .aria_expanded(open)
        .child(icon(Icon::Disclose, 12.0, c.ink_muted))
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
                chip(
                    SharedString::from(format!("component-{}-{i}-{n}", on.local_id)),
                    &option.label,
                    c.ink,
                    None,
                    &on.bot,
                    &t,
                )
                .role(Role::MenuItem)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_select = None;
                    let pick = Pick::Choose(value.clone());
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
                Pick::Click => client.click(channel, message, &bot, &custom_id).await,
                Pick::Choose(value) => {
                    client
                        .select_option(channel, message, &bot, &custom_id, &value)
                        .await
                }
            }
        });
        self.sent_to_app(job, cx);
    }

    /// An app was used (`job` sends it): redraw while it answers, and say if it failed.
    pub(crate) fn sent_to_app(
        &mut self,
        job: tokio::task::JoinHandle<Result<(), yapp_client_core::ClientError>>,
        cx: &mut Context<Self>,
    ) {
        self.redraw_when_interactions_change(cx);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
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

    /// Bots' answers only you see in the open channel, above the composer.
    pub(crate) fn render_ephemeral(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let answers = self.client.ephemeral_in(self.channel?);
        if answers.is_empty() {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let skip = answers.len().saturating_sub(EPHEMERAL_SHOWN);
        let cards = answers.into_iter().skip(skip).map(|answer| {
            let id = answer.interaction_id;
            let m = answer.message;
            let bot = if m.author.display_name.is_empty() {
                m.author.username
            } else {
                m.author.display_name
            };
            div()
                .id(SharedString::from(format!("ephemeral-{id}")))
                .role(Role::Note)
                .aria_label(SharedString::from(format!(
                    "{bot}, only you can see this: {}",
                    m.body
                )))
                .flex()
                .items_start()
                .gap(Theme::space(2))
                .px(Theme::space(3))
                .py(Theme::space(2))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .bg(c.surface_side)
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
                                .gap(Theme::space(2))
                                .text_size(px(t.size.caption))
                                .child(div().text_color(c.ink).child(bot))
                                .child(
                                    div().text_color(c.ink_muted).child("Only you can see this"),
                                ),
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
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .mb(Theme::space(1))
                .children(cards)
                .into_any_element(),
        )
    }
}

/// A button-like chip: `label` in `tone`; waiting, it says so and takes no clicks;
/// failed, it says `bot` didn't answer.
pub(crate) fn chip(
    id: SharedString,
    label: &str,
    tone: Hsla,
    state: Option<InteractionState>,
    bot: &str,
    t: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let c: ThemeColors = t.colors;
    let (border, glyph, said) = match state {
        None => (c.line, None, label.to_owned()),
        Some(InteractionState::Waiting) => (
            c.pending,
            Some((Icon::Pending, c.pending)),
            format!("{label}, waiting for {bot}"),
        ),
        Some(InteractionState::Failed) => (
            c.danger,
            Some((Icon::Failed, c.danger)),
            format!("{label}, {bot} didn't answer"),
        ),
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(SharedString::from(said))
        .tab_stop(true)
        .flex()
        .items_center()
        .gap(px(4.0))
        .px(Theme::space(2))
        .py(px(2.0))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(border)
        .text_size(px(t.size.small))
        .text_color(tone)
        .cursor_pointer()
        .hover(|s| s.bg(c.surface_hover))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .children(glyph.map(|(g, color)| icon(g, 12.0, color)))
        .child(label.to_owned())
}
