//! How the field is laid out while it asks an agent: whom it asks on top, as pills with room for
//! more beside them; what you write; and at its foot what you can add, where it's sent, Chat or
//! AI, and the round button. Under it a line says how it goes, and who sees what you ask.

use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, canvas,
    div, prelude::FluentBuilder as _, px,
};
use yapp_protocol::http::UserDto;

use super::BALL;
use super::mood::{End, Mood};
use super::trip::is_here;
use crate::ball::State;
use crate::blocking::shown_name;
use crate::icons::{Icon, icon};
use crate::segmented::{LOW, LOW_CORNER, low_ground};
use crate::shell::Shell;
use crate::small_moves::turning::turning;
use crate::theme::Theme;
use crate::ui::focus::{reachable, ring_around};
use crate::ui::tooltip::{Tips as _, Tooltip};

/// Between the field's edge, without its line, and the pills on top.
const PAD: f32 = 9.0;
/// How high the pills' row is, with the room over it.
pub(crate) const PILLS: f32 = PAD + LOW;

/// With less room than this the computer is its picture alone, and with still less it's gone: what
/// you choose stays readable.
const PLACE_ALONE: f32 = 460.0;
const NO_PLACE: f32 = 360.0;
/// With less than this the agent is its ball alone: under it the field says its name.
const NO_NAME: f32 = 340.0;
/// How high a row of text is, of its size, as GPUI has it.
const ROW: f32 = 1.618;
/// How much sooner than the others its name is cut off.
const FIRST_TO_GO: f32 = 1000.0;

/// `what` in the row on top, which shrinks by `share` of what's missing.
fn gives_way(share: f32, what: AnyElement) -> gpui::Div {
    let mut place = div().min_w_0().child(what);
    place.style().flex_shrink = Some(share);
    place
}

/// What the agent is asked with, for its caller to fill. Without a ground, as what can't be
/// pressed has none.
pub(super) fn pill(id: &'static str, t: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .min_w_0()
        .h(px(LOW))
        .px(px(8.0))
        .flex()
        .items_center()
        .gap(px(5.0))
        .rounded(px(LOW_CORNER))
        .text_size(px(t.size.small))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.colors.text)
}

impl Shell {
    /// What's on top: whom it asks, how fast, and where that runs if it's known. There's nothing to
    /// choose of the last yet, so those are words and no button. At the right what it does.
    pub(crate) fn render_pills(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let asked = self.asks_agent();
        let agent = asked.or_else(|| self.ai_field.whom.before(self.channel?))?;
        let row = div()
            .h(px(PILLS))
            .pt(px(PAD))
            .px(px(PAD))
            .flex()
            .gap(px(6.0))
            .child(gives_way(
                1.0,
                self.steps_in(self.render_asked(agent, cx), 0),
            ))
            .children(
                self.render_speed(agent.id, cx)
                    .map(|speed| gives_way(1.0, self.steps_in(speed, 1))),
            );
        let drawn = self.composer.drawn();
        let place = self
            .where_it_runs()
            .filter(|_| !drawn.is_narrower(NO_PLACE));
        let place = place.map(|place| {
            let says = SharedString::from(format!("Runs on {place}"));
            let pill = pill("where-it-runs", &self.theme)
                .role(Role::Label)
                .aria_value(says.clone())
                .tip(Tooltip::builder(says, self.theme))
                .text_color(self.theme.colors.soft)
                .child(icon(Icon::Screen, 15.0, self.theme.colors.soft))
                .when(!drawn.is_narrower(PLACE_ALONE), |pill| {
                    pill.child(div().min_w_0().truncate().child(place))
                });
            gives_way(FIRST_TO_GO, self.steps_in(pill.into_any_element(), 2))
        });
        let ways = self.render_ways(agent.id, cx).map(|ways| {
            // Its own, as what steps in takes no margin.
            let right = div().flex_none().ml_auto();
            right.child(self.steps_in(ways, 4))
        });
        Some(row.children(place).children(ways).into_any_element())
    }

    /// Where the agent that the field asks runs, if its owner gave that a name.
    fn where_it_runs(&self) -> Option<SharedString> {
        let agent = self.asked_here()?;
        let named = agent.computer.as_ref().or(agent.computer_label.as_ref())?;
        Some(named.clone().into())
    }

    /// The agent that's asked, as its ball and its name. It opens the menu of your agents
    /// ([`super::menu`]), also where there's only this one.
    fn render_asked(&self, agent: &UserDto, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let name = shown_name(agent).to_owned();
        let ball = self.agents_ball("asked", agent.id, BALL);
        let named = !self.composer.drawn().is_narrower(NO_NAME);
        let chip = pill("ask-agent", &t)
            .bg(low_ground(&t))
            .child(
                (div().flex_none().relative().child(ball))
                    .child(is_here(&self.ai_field.seat, agent.id)),
            )
            .when(named, |chip| {
                let words = div().min_w_0().debug_selector(|| "asked-name".into());
                chip.child(words.child(turning("asked-name", name.clone())))
            });
        // In words what its ball shows.
        let does = self.agent_does(agent.id);
        let does = does.map_or(String::new(), |(_, does)| format!(". {does}"));
        let chip = chip.tip(Tooltip::builder(format!("{name}{does}"), t));
        let chip = match self.asks_agent().is_some() {
            false => chip
                .role(Role::Label)
                .aria_value(SharedString::from(format!("Asks {name}"))),
            true => chip
                .role(Role::Button)
                .aria_label(SharedString::from(format!("Ask {name}. Your agents")))
                .map(reachable)
                .cursor_pointer()
                .hover(|s| s.bg(c.fill))
                .focus_visible(|s| s.shadow(ring_around(&c)))
                .when(named, |chip| chip.child(icon(Icon::Unfold, 12.0, c.soft)))
                .on_click(cx.listener(|this, click, window, cx| {
                    this.ai_field.menu.button_clicked((), click, window, cx);
                    this.look_at_agents(cx);
                    cx.notify();
                })),
        };
        let menu = self.render_agents_menu(cx);
        let home = self.ai_field.home.clone();
        let home = canvas(move |at, _, _| home.set(Some(at)), |_, _, _, _| {});
        let both = div().relative().min_w_0();
        let both = both
            .child(home.absolute().size_full())
            .child(chip)
            .children(menu);
        both.into_any_element()
    }

    /// Where it's sent: the open channel.
    pub(crate) fn render_sent_to(&self) -> AnyElement {
        let t = self.theme;
        let name = SharedString::from(self.current_title());
        let place = div()
            .id("sent-to")
            .tip(Tooltip::builder(name.clone(), t))
            .h(px(LOW))
            .min_w_0()
            .px(px(9.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .text_size(px(t.size.small))
            .font_weight(FontWeight::SEMIBOLD)
            .child(icon(Icon::Channel, 15.0, t.colors.soft))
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
        let is_notice = notice.is_some();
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
                let mark = self.render_mark();
                let strong = mark.is_some();
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(strong, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .children(mark)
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
        // With no room for both, who sees it wraps to a second row that isn't shown, and a screen
        // reader still says it. What went wrong can have more rows than one, and they all show.
        let row = (t.size.caption * ROW).round();
        let line = div()
            .w_full()
            .flex()
            .items_center()
            .gap_x(Theme::space(3))
            .when(!is_notice, |d| d.flex_wrap().h(px(row)).overflow_hidden())
            .text_color(t.colors.text)
            .child(
                div()
                    .flex_grow_1()
                    .min_w_0()
                    .max_w_full()
                    .flex()
                    .gap(Theme::space(3))
                    .children(first)
                    .children(beside),
            )
            .child(self.steps_in(sees.into_any_element(), 6));
        let line = div().w_full().pt(px(4.0)).px(px(14.0)).child(line);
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
        if let Some(why) = self.why_not_as_written(cx) {
            return Some((why.into(), c.warning));
        }
        let name = shown_name(agent);
        if self.asked_mood() == Mood::Needs {
            // Where the question is, its work in the chat says.
            return Some((format!("{name} needs your yes").into(), c.text));
        }
        if let Some((state, _)) = self.agent_does(agent.id) {
            let says = match state {
                State::Reasoning => format!("{name} thinks."),
                _ => format!("{name} is at work."),
            };
            let says = match self.stops_now(cx) {
                true => format!("{says} Stop works at any moment."),
                false => says,
            };
            return Some((says.into(), c.muted));
        }
        let connected = self.asked_here().is_none_or(|agent| agent.connected);
        if !connected {
            let says = format!("{name} isn't connected");
            let says = format!("{says}. It takes this if it's back within ten minutes");
            return Some((says.into(), c.warning));
        }
        let ended = self.how_it_ended().map(|end| {
            let says = match end {
                End::Done => format!("{name} is done. It's in the chat"),
                End::Answered => format!("{name} answered in the chat"),
            };
            (says.into(), c.text)
        });
        ended.or_else(|| Some((self.what_it_does()?.into(), c.muted)))
    }

    /// What stands before the line while it waits for you, or as it's done: the light's colour
    /// never says it alone.
    fn render_mark(&self) -> Option<AnyElement> {
        let c = self.theme.colors;
        if self.why_cant_ask().is_some() {
            return None;
        }
        let side = px(16.0);
        let mark = match self.asked_mood() {
            Mood::Needs => div()
                .debug_selector(|| "needs-you".into())
                .rounded_full()
                .bg(c.warning)
                .text_color(c.raised)
                .text_size(px(12.0))
                .line_height(side)
                .font_weight(FontWeight::BOLD)
                .text_center()
                .child("!"),
            Mood::Done => div().debug_selector(|| "is-done".into()).child(icon(
                Icon::Check,
                side.into(),
                c.text,
            )),
            _ => return None,
        };
        Some(mark.flex_none().size(side).into_any_element())
    }
}
