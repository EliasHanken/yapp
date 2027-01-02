//! Stop: while the agent that the field asks works on what you asked it here, and the field is
//! empty, its button stops that. It sends what you'd write for it, "@atlas-bot stop", so the
//! agent does the same, and everyone in the channel sees it. The button is the same in every
//! message field; elsewhere it sends.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    AnimationExt as _, AnyElement, App, Context, Div, Hsla, InteractiveElement as _,
    IntoElement as _, MouseButton, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ConnectionState, SendOptions, TRYING_OUT};
use yapp_domain::{ChannelId, UserId};

use crate::blocking::shown_name;
use crate::composer::ComposeTarget;
use crate::icons::{Icon, icon};
use crate::keys;
use crate::motion;
use crate::peace::slow_wait_text;
use crate::send_menu::SendPage;
use crate::shell::Shell;
use crate::theme::contrast::over;
use crate::ui::focus::{reachable, ring_around};
use crate::ui::tooltip::{Tips as _, Tooltip};

/// An agent that hasn't stopped by then can be told again.
const AGAIN_AFTER: Duration = Duration::from_secs(10);

/// The button that was just pressed to send stops nothing yet: the second press of a double
/// click was for that.
const COUNTS_AFTER: Duration = Duration::from_millis(500);

/// An agent where it works.
type Job = (ChannelId, UserId);

/// When the button was pressed to send, and whom you told to stop, and when.
#[derive(Default)]
pub(super) struct Stops {
    sent: Option<Instant>,
    told: HashMap<Job, Instant>,
}

impl Stops {
    /// Whether you told `agent` to stop what it does in `channel` now.
    pub(super) fn was_told(&self, channel: ChannelId, agent: UserId) -> bool {
        self.told.contains_key(&(channel, agent))
    }
}

/// How long the button is held for the ways to send.
const HELD_FOR: Duration = Duration::from_millis(450);

/// The round button while it's pressed, and whether that opened its menu.
#[derive(Default)]
pub(super) struct Held {
    press: u64,
    is_down: bool,
    opened: bool,
}

/// How big the round button and what's in it are.
pub(crate) const ROUND: f32 = 32.0;
const SQUARE: f32 = 11.0;
const ARROW: f32 = 18.0;

impl Shell {
    /// The agent that the field's button stops now, instead of asking it: the one it asks, while
    /// that has taken up something here and nothing is written.
    fn to_stop(&self, cx: &App) -> Option<UserId> {
        let asked = self.asks_agent()?.id;
        // An agent stops for its owner alone.
        let works = self.is_your_agent(asked) && self.agent_does(asked).is_some();
        (works && !self.has_something_to_send(ComposeTarget::Channel, cx)).then_some(asked)
    }

    pub(super) fn stops_now(&self, cx: &App) -> bool {
        self.to_stop(cx).is_some()
    }

    /// Whether the field of `target` has anything in it that a press on its button sends.
    fn has_something_to_send(&self, target: ComposeTarget, cx: &App) -> bool {
        let Some(composer) = self.composer(target) else {
            return false;
        };
        let here = self.timeline_of(target);
        !composer.is_blank(cx)
            || !composer.model().attachments().is_empty()
            || here.is_some_and(|here| {
                self.draft_gifs.get(here).is_some() || self.voice_message_ready(here)
            })
    }

    fn is_stopping(&self, agent: UserId, now: Instant) -> bool {
        let told = self
            .channel
            .and_then(|channel| self.ai_field.stops.told.get(&(channel, agent)));
        told.is_some_and(|told| now.saturating_duration_since(*told) < AGAIN_AFTER)
    }

    /// Before each draw: an agent that stopped can be told again when it works the next time.
    pub(super) fn settle_stops(&mut self) {
        let open = self.channel;
        let told = std::mem::take(&mut self.ai_field.stops.told).into_iter();
        let told = told.filter(|((channel, agent), _)| {
            open != Some(*channel) || self.agent_does(*agent).is_some()
        });
        self.ai_field.stops.told = told.collect();
    }

    /// The round button at the foot of the field of `target`: an arrow that sends, or a square
    /// while there's something to stop.
    pub(crate) fn render_round(&self, target: ComposeTarget, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let now = cx.background_executor().now();
        let in_channel = target == ComposeTarget::Channel;
        let stop = self.to_stop(cx).filter(|_| in_channel);
        let stopping = stop.is_some_and(|agent| self.is_stopping(agent, now));
        let composer = self.composer(target);
        let runs = composer.is_some_and(|composer| composer.command().is_some());
        let in_code = composer.is_some_and(|composer| composer.input.read(cx).in_code_block());
        let send = match in_code {
            true => keys::SEND_NOW.shown(),
            false => keys::SEND.shown(),
        };
        let asked = self.asks_agent().filter(|_| in_channel).map(shown_name);
        let (label, keys) = match (asked, stop.is_some(), stopping) {
            (None, ..) if runs => ("Run".to_owned(), Some(send)),
            (None, ..) => ("Send".to_owned(), Some(send)),
            (Some(name), false, _) => (format!("Ask {name}"), Some(send)),
            (Some(name), true, false) => (format!("Stop {name}"), None),
            (Some(name), true, true) => (format!("Stopping {name}"), None),
        };
        let label = SharedString::from(label);
        // A reply in a thread is sent now, and so is a command.
        let has_ways = in_channel && !runs && self.asks_agent().is_none();
        let stops = stop.is_some();
        let can = (stops && !stopping) || self.has_something_to_send(target, cx);
        let rests = Hsla::from(over(c.fill, c.raised));
        let button = div()
            .id("send")
            .debug_selector(|| "send".into())
            .role(Role::Button)
            .aria_label(label.clone())
            .map(reachable)
            .relative()
            .flex_none()
            .size(px(ROUND))
            .rounded_full()
            .cursor_pointer()
            .hover(|s| s.opacity(0.9))
            .focus_visible(|s| s.shadow(ring_around(&c)))
            // Over the arrow it would lie on the menu that opens there.
            .when(!(in_channel && self.send_menu.is_open()), |button| {
                button.tip(Tooltip::with_keys(label, keys, t))
            })
            .when(has_ways, |button| {
                // A right click, or holding it, has the other ways to send.
                button
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, window, cx| {
                            this.toggle_send_menu(SendPage::Main, None, window, cx)
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| this.round_is_down(window, cx)),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| {
                            let held = &mut this.ai_field.held;
                            (held.is_down, held.opened) = (false, false);
                        }),
                    )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.ai_field.held.is_down = false;
                match stop {
                    _ if std::mem::take(&mut this.ai_field.held.opened) => {}
                    Some(agent) => this.stop_agent(agent, cx),
                    None => {
                        this.ai_field.stops.sent = Some(cx.background_executor().now());
                        this.submit_in(target, false, window, cx)
                    }
                }
            }))
            .with_spring("send-can", motion::COLOUR.to(can), move |button, can| {
                let ink = motion::mix(c.muted, c.on_act, can.0);
                let sign = div().absolute().top_0().left_0().size_full();
                let sign = sign.with_spring("send-stops", motion::SMALL.to(stops), {
                    move |sign, at| sign.children(signs(at.0, ink))
                });
                button.bg(motion::mix(rests, c.act, can.0)).child(sign)
            });
        button.into_any_element()
    }

    /// The round button is pressed: if it's still down in a moment, the other ways to send open.
    fn round_is_down(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let held = &mut self.ai_field.held;
        held.press += 1;
        (held.is_down, held.opened) = (true, false);
        let press = held.press;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(HELD_FOR).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let held = &mut this.ai_field.held;
                if held.is_down && held.press == press {
                    (held.is_down, held.opened) = (false, true);
                    this.toggle_send_menu(SendPage::Main, None, window, cx);
                }
            });
        })
        .detach();
    }

    /// Tell `agent` to stop what it does in the open channel, once.
    fn stop_agent(&mut self, agent: UserId, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let Some(channel) = self.channel else {
            return;
        };
        let asked = self.asks_agent().filter(|asked| asked.id == agent);
        let Some(username) = asked.map(|asked| asked.username.clone()) else {
            return;
        };
        let job = (channel, agent);
        let just_sent = (self.ai_field.stops.sent)
            .is_some_and(|sent| now.saturating_duration_since(sent) < COUNTS_AFTER);
        if just_sent || self.is_stopping(agent, now) {
            return;
        }
        let cant = if self.trying_out.is_some() {
            Some(TRYING_OUT.to_owned())
        } else if let Some(left) = self.slow_wait(channel) {
            Some(slow_wait_text(left))
        } else {
            // It would be sent once you're back, to whatever the agent does by then.
            (self.client.connection() != ConnectionState::Online)
                .then(|| "You're offline".to_owned())
        };
        if let Some(why) = cant {
            self.show_problem_in(ComposeTarget::Channel, format!("Not stopped: {why}"));
            return cx.notify();
        }
        self.ai_field.stops.told.insert(job, now);
        self.ai_field.sent.stops(agent);
        self.drop_problem_in(ComposeTarget::Channel);
        let client = self.client.clone();
        let says = format!("@{username} stop");
        let sends = self.rt.spawn(async move {
            let sent = client.send_with(channel, &says, Vec::new(), SendOptions::default());
            sent.await
        });
        cx.spawn(async move |this, cx| {
            let why = match sends.await {
                Ok(Ok(_)) => None,
                Ok(Err(e)) => Some(e.to_string()),
                Err(e) => Some(e.to_string()),
            };
            if let Some(why) = why {
                let _ = this.update(cx, |this, cx| {
                    this.ai_field.stops.told.remove(&job);
                    this.show_problem_in(ComposeTarget::Channel, format!("Not stopped: {why}"));
                    cx.notify();
                });
                return;
            }
            cx.background_executor().timer(AGAIN_AFTER).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
        cx.notify();
    }
}

/// The arrow, which goes up and away, and the square that comes in its place, `stop` of the way.
fn signs(stop: f32, ink: Hsla) -> [Div; 2] {
    let seen = stop.clamp(0.0, 1.0);
    let middle = |side: f32| px((ROUND - side) / 2.0);
    let side = SQUARE * stop.max(0.0);
    [
        div()
            .absolute()
            .left(middle(ARROW))
            .top(middle(ARROW) - px(8.0 * stop))
            .opacity(1.0 - seen)
            .child(icon(Icon::Up, ARROW, ink)),
        div()
            .absolute()
            .left(middle(side))
            .top(middle(side))
            .size(px(side))
            .rounded(px(3.5))
            .bg(ink)
            .opacity(seen),
    ]
}
