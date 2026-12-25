//! Choosing how you're shown to others, on your card or from the palette. One change is on
//! its way at a time, so the server hears them in the order you made them and the last one
//! is what stays. Until it's answered your card shows the one you chose; if that didn't
//! take, the card goes back and says why, or the line under the composer does once the card
//! is closed.

use gpui::Context;
use yapp_client_core::ClientError;
use yapp_domain::Presence;

use crate::shell::Shell;

/// What didn't happen, before the reason.
const FAILED: &str = "Couldn't change how you're shown";

/// How you asked to be shown, until the server has it.
#[derive(Default)]
pub(crate) struct PresenceChoice {
    wanted: Option<Presence>,
    sending: Option<Presence>,
}

impl PresenceChoice {
    /// Ask for `presence`; what to send now, if nothing is on its way.
    fn ask(&mut self, presence: Presence) -> Option<Presence> {
        self.wanted = Some(presence);
        if self.sending.is_some() {
            return None;
        }
        self.sending = self.wanted;
        self.sending
    }

    /// The one on its way was answered; what to send next, if you chose another since.
    fn answered(&mut self) -> Option<Presence> {
        let sent = self.sending.take();
        if self.wanted == sent {
            self.wanted = None;
        }
        self.sending = self.wanted;
        self.sending
    }
}

impl Shell {
    /// How you're shown, or will be once the server has what you chose.
    pub(crate) fn chosen_presence(&self) -> Presence {
        let wanted = self.presence_choice.wanted;
        wanted.unwrap_or_else(|| self.client.my_presence())
    }

    /// Be shown as `presence`.
    pub(crate) fn set_presence(&mut self, presence: Presence, cx: &mut Context<Self>) {
        if let Some(status) = self.status_on_card() {
            status.update(cx, |status, cx| status.drop_problem(cx));
        }
        if let Some(now) = self.presence_choice.ask(presence) {
            self.send_presence(now, cx);
        }
        if presence == Presence::Invisible {
            self.say_if_seen_playing(cx);
        }
        cx.notify();
    }

    fn send_presence(&mut self, presence: Presence, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_presence(presence).await });
        cx.spawn(async move |this, cx| {
            let answer = (job.await).unwrap_or_else(|e| Err(ClientError::Network(e.to_string())));
            let _ = this.update(cx, |this, cx| this.presence_answered(answer, cx));
        })
        .detach();
    }

    fn presence_answered(&mut self, answer: Result<(), ClientError>, cx: &mut Context<Self>) {
        // Whatever became of this one, a newer choice is what counts.
        if let Some(next) = self.presence_choice.answered() {
            self.send_presence(next, cx);
        } else if let Err(why) = answer {
            self.say_on_card(FAILED, &why, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_go_one_at_a_time_and_the_last_one_stays() {
        let mut choice = PresenceChoice::default();
        assert_eq!(choice.ask(Presence::Idle), Some(Presence::Idle));
        assert_eq!(choice.ask(Presence::Invisible), None, "one is on its way");
        assert_eq!(choice.ask(Presence::DoNotDisturb), None);
        assert_eq!(choice.wanted, Some(Presence::DoNotDisturb));
        assert_eq!(choice.answered(), Some(Presence::DoNotDisturb));
        assert_eq!(choice.answered(), None);
        assert_eq!(choice.wanted, None, "the server's word again");
        assert_eq!(choice.ask(Presence::Online), Some(Presence::Online));
    }

    #[test]
    fn there_and_back_again_is_sent_once() {
        let mut choice = PresenceChoice::default();
        choice.ask(Presence::Idle);
        choice.ask(Presence::Online);
        choice.ask(Presence::Idle);
        assert_eq!(choice.answered(), None);
        assert_eq!(choice.wanted, None);
    }
}
