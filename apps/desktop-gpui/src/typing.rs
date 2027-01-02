//! Who is typing in the open channel, shown under the composer, and telling the server
//! while you type (`yapp_client_core` throttles that to once every few seconds).

use std::time::Duration;

use gpui::{Context, SharedString};
use yapp_domain::{ChannelId, UserId};

use crate::shell::Shell;

/// How often the line is redrawn while anyone shows as typing.
const TICK: Duration = Duration::from_secs(1);

/// The line for these people typing, by name; none for nobody.
pub fn typing_line(names: &[String]) -> Option<String> {
    Some(match names {
        [] => return None,
        [one] => format!("{one} is typing…"),
        [a, b] => format!("{a} and {b} are typing…"),
        [a, b, c] => format!("{a}, {b} and {c} are typing…"),
        _ => "Several people are typing…".to_owned(),
    })
}

impl Shell {
    /// Someone started or stopped typing in `channel`: while anyone is typing in the
    /// open one, redraw every second so each drops off when they go quiet.
    pub(crate) fn typing_changed(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if self.channel != Some(channel) || self.typing_ticker.is_some() {
            return;
        }
        self.typing_ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let going = this.update(cx, |this, cx| {
                    cx.notify();
                    let anyone = this
                        .channel
                        .is_some_and(|ch| !this.client.typing_in(ch).is_empty());
                    if !anyone {
                        this.typing_ticker = None;
                    }
                    anyone
                });
                if !matches!(going, Ok(true)) {
                    return;
                }
            }
        }));
    }

    /// The line saying who else is typing in the open channel, if anyone. An agent of yours is
    /// at work instead (`ai_field.rs`).
    pub(crate) fn typing_line(&self) -> Option<SharedString> {
        let channel = self.channel?;
        let names: Vec<String> = self
            .client
            .typing_in(channel)
            .into_iter()
            .filter(|user| !self.is_your_agent(*user))
            .map(|user| self.name_of(channel, user))
            .collect();
        typing_line(&names).map(Into::into)
    }

    fn name_of(&self, channel: ChannelId, user: UserId) -> String {
        self.channel_people
            .get(&channel)
            .and_then(|people| people.iter().find(|p| p.id == user))
            .map(|p| p.display_name.clone())
            .or_else(|| self.client.known_user(user).map(|u| u.display_name))
            .unwrap_or_else(|| "Someone".to_owned())
    }

    /// You typed in the composer: say so in the open channel (throttled by the client).
    pub(crate) fn tell_typing(&self, text: &str) {
        let Some(channel) = self.channel.filter(|_| !text.trim().is_empty()) else {
            return;
        };
        let client = self.client.clone();
        self.rt.spawn(async move {
            if let Err(e) = client.typing(channel).await {
                log::debug!("saying you're typing: {e}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn one_two_three_then_several() {
        assert_eq!(typing_line(&[]), None);
        assert_eq!(typing_line(&names(&["Alice"])).unwrap(), "Alice is typing…");
        assert_eq!(
            typing_line(&names(&["Alice", "Bob"])).unwrap(),
            "Alice and Bob are typing…"
        );
        assert_eq!(
            typing_line(&names(&["Alice", "Bob", "Carol"])).unwrap(),
            "Alice, Bob and Carol are typing…"
        );
        assert_eq!(
            typing_line(&names(&["A", "B", "C", "D"])).unwrap(),
            "Several people are typing…"
        );
    }
}
