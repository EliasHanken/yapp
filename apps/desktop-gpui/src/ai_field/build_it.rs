//! "Build it", under a plan that an agent of yours wrote when you asked it for one: your order to do
//! just that, as an answer to the plan. The agent's program looks itself whether the plan is its own
//! and still as it wrote it.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_client_core::cache::MessageView;
use yapp_client_core::{AgentChoice, SendOptions};
use yapp_domain::{MessageId, UserId};
use yapp_protocol::agent_offer::AgentWay;

use super::{order, ways};
use crate::blocking::shown_name;
use crate::shell::Shell;
use crate::ui::button::low_button;

const SAYS: &str = "Build it";

/// What the agent's program writes under each plan that can be built, and under nothing else
/// (`yapp-agent`, `job/shown.rs`).
const ASKS: &str = "Shall I build this?";

/// Whether `text` is a plan that can be built. A question isn't one, nor is a plan that was cut: the
/// program would refuse your yes to it.
fn is_plan(text: &str) -> bool {
    let last = text.trim_end().lines().last();
    last.is_some_and(|last| last.trim() == ASKS)
}

impl Shell {
    /// The agent that wrote the plan in `row`, if you can say yes to it now.
    fn plans(&self, row: &MessageView) -> Option<(UserId, MessageId)> {
        let (plan, asked) = (row.id?, row.reply_to.as_ref()?.id);
        if !row.author.bot || !is_plan(&row.body) {
            return None;
        }
        let agent = self.offer_of(row.author.id)?;
        let can = agent.ways.contains(&AgentWay::Build)
            && !self.ai_field.building.contains(&plan)
            && self.client.is_open_plan(asked, plan);
        can.then_some((agent.bot.id, plan))
    }

    pub(crate) fn render_build_it(
        &self,
        row: &MessageView,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (agent, plan) = self.plans(row)?;
        let id = format!("build-it-{}", row.local_id);
        let button = low_button(id, SAYS, &self.theme)
            .debug_selector(|| "build-it".into())
            .aria_description("Your agent does what this plan says")
            .on_click(cx.listener(move |this, _, _, cx| this.build_it(agent, plan, cx)));
        let line = div().flex().pt(px(8.0)).pb(px(4.0)).child(button);
        Some(line.into_any_element())
    }

    fn build_it(&mut self, agent: UserId, plan: MessageId, cx: &mut Context<Self>) {
        let Some((channel, offer)) = self.channel.zip(self.offer_of(agent)) else {
            return;
        };
        if let Some(left) = self.slow_wait(channel) {
            return self.show_toast(crate::peace::slow_wait_text(left), None, cx);
        }
        let choice = AgentChoice {
            way: Some(AgentWay::Build),
            ..ways::choice_of(offer, &self.chosen_for(agent))
        };
        let text = order(&offer.bot.username, SAYS);
        let says = format!("{} builds it", shown_name(&offer.bot));
        // One press is one order, however fast the next one comes.
        if !self.ai_field.building.insert(plan) {
            return;
        }
        self.note_order(agent, &text);
        let options = SendOptions {
            reply_to: Some(plan),
            ..SendOptions::default()
        };
        let client = self.client.clone();
        let sends = self.rt.spawn(async move {
            let sent = client.send_order(channel, &text, Vec::new(), options, choice);
            sent.await
        });
        cx.spawn(async move |this, cx| {
            let why = match sends.await {
                Ok(Ok(_)) => None,
                Ok(Err(e)) => Some(e.to_string()),
                Err(e) => Some(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                // From now on the message itself says that it was told.
                this.ai_field.building.remove(&plan);
                match why {
                    Some(why) => this.show_toast(format!("Not sent: {why}"), None, cx),
                    None => this.say(says, gpui::accesskit::Live::Polite, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::is_plan;

    #[test]
    fn only_what_asks_whether_to_build_can_be_built() {
        for plan in [
            "1. Read\n2. Write\n\nShall I build this?",
            "So:\n- Read\n\nShall I build this?\n",
        ] {
            assert!(is_plan(plan), "{plan}");
        }
        for not in [
            "",
            "Which page?",
            "1. Read\n2. Write",
            "I'd paint it blue. Shall I?",
            "You wrote: Shall I build this?",
            "Shall I build this?\n\nOr not?",
        ] {
            assert!(!is_plan(not), "{not}");
        }
    }
}
