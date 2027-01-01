//! How the field is laid out while it asks an agent: whom it asks on top, as pills with room for
//! more beside them; what you write; and at its foot what you can add, where it's sent, Chat or
//! AI, and the round button. Under it a line says how it goes, and who sees what you ask.

use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use yapp_protocol::http::UserDto;

use super::trip::is_here;
use crate::ball::State;
use crate::blocking::shown_name;
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::small_moves::turning::turning;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::tooltip::{Tips as _, Tooltip};

/// How high the pills' row is, with the room over it, and how high a pill is.
pub(crate) const PILLS: f32 = 46.0;
const PILL: f32 = 36.0;
/// The ball in a pill.
const BALL: f32 = 24.0;

/// A pill, for its caller to fill.
fn pill(id: &'static str, t: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .min_w_0()
        .h(px(PILL))
        .pl(px(8.0))
        .pr(px(14.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .rounded_full()
        .border_1()
        .border_color(gpui::transparent_black())
        .bg(t.colors.fill)
        .text_size(px(t.size.body))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.colors.text)
}

impl Shell {
    /// The pills on top: whom it asks, and where that runs if it's known.
    pub(crate) fn render_pills(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let asked = self.asks_agent();
        let agent = asked.or_else(|| self.ai_field.whom.before(self.channel?))?;
        let row = div()
            .h(px(PILLS))
            .pt(px(PILLS - PILL))
            .px(px(10.0))
            .flex()
            .gap(px(6.0))
            .child(self.steps_in(self.render_asked(agent, cx), 0));
        let place = self.where_it_runs().map(|place| {
            let says = SharedString::from(format!("Runs on {place}"));
            let pill = pill("where-it-runs", &self.theme)
                .role(Role::Label)
                .aria_value(says.clone())
                .tip(Tooltip::builder(says, self.theme))
                .child(icon(Icon::Screen, 18.0, self.theme.colors.soft))
                .child(div().min_w_0().truncate().child(place));
            self.steps_in(pill.into_any_element(), 2)
        });
        Some(row.children(place).into_any_element())
    }

    /// Where the agent that the field asks runs, if its owner gave that a name.
    fn where_it_runs(&self) -> Option<SharedString> {
        let label = self.asked_here()?.computer_label.clone()?;
        Some(label.into())
    }

    /// The agent that's asked, as its ball and its name, and the menu of the others if you've
    /// more than one here.
    fn render_asked(&self, agent: &UserDto, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let name = shown_name(agent).to_owned();
        let ball = self.agents_ball("asked", agent.id, BALL);
        let chip = pill("ask-agent", &t)
            .child(
                (div().flex_none().relative().child(ball))
                    .child(is_here(&self.ai_field.seat, agent.id)),
            )
            .child(div().min_w_0().child(turning("asked-name", name.clone())));
        let others = self.agents_to_ask().into_iter();
        let others = others.filter(|other| other.bot.id != agent.id).count();
        // In words what its ball shows.
        let does = self.agent_does(agent.id);
        let does = does.map_or(String::new(), |(_, does)| format!(". {does}"));
        let chip = chip.tip(Tooltip::builder(format!("{name}{does}"), t));
        let chip = match others > 0 && self.asks_agent().is_some() {
            false => chip
                .role(Role::Label)
                .aria_value(SharedString::from(format!("Asks {name}"))),
            true => chip
                .role(Role::Button)
                .aria_label(SharedString::from(format!("Ask {name}. Choose another")))
                .map(reachable)
                .cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .child(icon(Icon::Unfold, 14.0, c.soft))
                .on_click(cx.listener(|this, click, window, cx| {
                    this.ai_field.menu.button_clicked((), click, window, cx);
                    this.look_at_agents(cx);
                    cx.notify();
                })),
        };
        let menu = self.render_agents_menu(cx);
        let both = div().relative().min_w_0().child(chip).children(menu);
        both.into_any_element()
    }

    /// Where it's sent: the open channel.
    pub(crate) fn render_sent_to(&self) -> AnyElement {
        let t = self.theme;
        let name = SharedString::from(self.current_title());
        let place = div()
            .id("sent-to")
            .tip(Tooltip::builder(name.clone(), t))
            .h(px(PILL))
            .min_w_0()
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(px(t.size.body))
            .font_weight(FontWeight::SEMIBOLD)
            .child(icon(Icon::Channel, 16.0, t.colors.soft))
            .child(div().min_w_0().truncate().child(name));
        self.steps_in(place.into_any_element(), 5)
    }

    /// The line under the field while it asks: how it goes, or what's to know before you ask,
    /// with `typing` after it; and who sees it.
    pub(crate) fn render_ai_line(
        &self,
        notice: Option<AnyElement>,
        beside: Vec<AnyElement>,
        cx: &App,
    ) -> Option<AnyElement> {
        let t = self.theme;
        self.asks_agent()?;
        let first = match notice {
            Some(notice) => Some(notice),
            None => self.how_it_goes(cx).map(|(says, color)| {
                // What it does, for who can't see its ball.
                let asked = self.asks_agent().filter(|_| self.why_cant_ask().is_none());
                let does = asked.and_then(|agent| {
                    let (_, does) = self.agent_does(agent.id)?;
                    Some(format!("{}: {does}", shown_name(agent)))
                });
                let heard = does.map_or_else(|| says.clone(), SharedString::from);
                div()
                    .id("how-it-goes")
                    .debug_selector(|| "how-it-goes".into())
                    .role(Role::Label)
                    .aria_value(heard)
                    .min_w_0()
                    .text_color(color)
                    .tip(Tooltip::builder(says.clone(), t))
                    .child(turning("how-it-goes-words", says))
                    .into_any_element()
            }),
        };
        let sees = SharedString::from(format!("Everyone in {} sees it", self.channel_as_said()));
        let sees = div()
            .id("who-sees")
            .debug_selector(|| "who-sees".into())
            .min_w_0()
            .truncate()
            .role(Role::Label)
            .aria_value(sees.clone())
            .text_color(t.colors.muted)
            .tip(Tooltip::builder(
                format!("{sees}. You ask in the channel, and it answers there"),
                t,
            ))
            .child(sees);
        let line = div()
            .w_full()
            .pt(px(4.0))
            .px(px(14.0))
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .text_color(t.colors.text)
            .child(
                // With little room both give way, and neither is all gone.
                div()
                    .flex_grow_1()
                    .min_w_0()
                    .flex()
                    .gap(Theme::space(3))
                    .children(first)
                    .children(beside),
            )
            .child(self.steps_in(sees.into_any_element(), 6));
        Some(line.into_any_element())
    }

    /// How it goes with the agent that the field asks, in words and their colour.
    pub(super) fn how_it_goes(&self, cx: &App) -> Option<(SharedString, gpui::Hsla)> {
        let c = self.theme.colors;
        let agent = self.asks_agent()?;
        if let Some(why) = self.why_cant_ask() {
            let says = format!("{why}. What you write stays here");
            return Some((says.into(), c.warning));
        }
        if let Some((state, _)) = self.agent_does(agent.id) {
            let says = match state {
                State::YourYes => "It waits for you.",
                _ => "It's working.",
            };
            let says = match self.stops_now(cx) {
                true => format!("{says} Stop works at any moment."),
                false => says.to_owned(),
            };
            return Some((says.into(), c.muted));
        }
        let connected = self.asked_here().is_none_or(|agent| agent.connected);
        (!connected).then(|| {
            let says = format!("{} isn't connected", shown_name(agent));
            let says = format!("{says}. It takes this if it's back within ten minutes");
            (says.into(), c.warning)
        })
    }
}
