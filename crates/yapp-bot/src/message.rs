//! What a bot says: text and, optionally, a card, a note, up to five buttons and a select
//! (ADR-0016 section 7). One builder for posting, editing and answering, so a message
//! looks the same wherever it's sent.
//!
//! A button's `custom_id` comes back when it's clicked. The SDK's router reads it as
//! `route` or `route:data` (`roll-again:2d6`), so one handler serves every button of a
//! kind and the data says which one.

use yapp_protocol::interactions::{
    ButtonDto, ButtonStyle, CardDto, ComponentDto, NoteDto, SelectDto,
};

use yapp_domain::MessageId;
use yapp_protocol::version::{MESSAGE_CARDS, MESSAGE_CARDS_2};
use yapp_protocol::widgets::WidgetNode;

use crate::card::Card;

/// A message to send.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    pub body: String,
    pub components: Vec<ComponentDto>,
    /// The message in the same channel that this one answers. An edit doesn't change it.
    pub reply_to: Option<MessageId>,
}

impl Message {
    /// A message saying `body`.
    pub fn text(body: impl Into<String>) -> Message {
        Message {
            body: body.into(),
            components: Vec::new(),
            reply_to: None,
        }
    }

    /// Say it as the answer to `message`, which has to be in the same channel.
    pub fn replying_to(mut self, message: MessageId) -> Message {
        self.reply_to = Some(message);
        self
    }

    /// Add a button (secondary style). Clicking it sends `custom_id` back.
    pub fn button(self, custom_id: impl Into<String>, label: impl Into<String>) -> Message {
        self.styled_button(custom_id, label, ButtonStyle::Secondary)
    }

    /// Add the button for the main thing to do.
    pub fn primary(self, custom_id: impl Into<String>, label: impl Into<String>) -> Message {
        self.styled_button(custom_id, label, ButtonStyle::Primary)
    }

    /// Add a button for something that can't be undone.
    pub fn danger(self, custom_id: impl Into<String>, label: impl Into<String>) -> Message {
        self.styled_button(custom_id, label, ButtonStyle::Danger)
    }

    /// Add a quiet line under the text (one a message, up to 100 characters).
    pub fn note(mut self, text: impl Into<String>) -> Message {
        self.components
            .push(ComponentDto::Note(NoteDto { text: text.into() }));
        self
    }

    /// Put `card` under the text, in place of any card there was (one a message). An
    /// empty card is none.
    pub fn card(self, card: Card) -> Message {
        let mut message = self.without_card();
        if !card.is_empty() {
            message.components.push(ComponentDto::Card(CardDto {
                content: card.into_nodes(),
            }));
        }
        message
    }

    fn without_card(mut self) -> Message {
        self.components
            .retain(|c| !matches!(c, ComponentDto::Card(_)));
        self
    }

    /// What the server has to be able to do for its card.
    pub(crate) fn needs(&self) -> impl Iterator<Item = &'static str> {
        self.components.iter().flat_map(|component| {
            let card = match component {
                ComponentDto::Card(card) => Some(card),
                _ => None,
            };
            let second = card.filter(|card| card.content.iter().any(is_second));
            (card.map(|_| MESSAGE_CARDS).into_iter()).chain(second.map(|_| MESSAGE_CARDS_2))
        })
    }

    /// Without what a server that can do no more than `features` would refuse the message for:
    /// what a card can't hold there, or the whole card. Its text and buttons stay.
    pub(crate) fn for_a_server_with(mut self, features: &[String]) -> Message {
        let can = |need: &str| features.iter().any(|f| f == need);
        self.components.retain_mut(|component| match component {
            ComponentDto::Card(CardDto { content }) => {
                content.retain(|node| can(MESSAGE_CARDS_2) || !is_second(node));
                can(MESSAGE_CARDS) && !content.is_empty()
            }
            _ => true,
        });
        self
    }

    /// Add a select.
    pub fn select(mut self, select: SelectDto) -> Message {
        self.components.push(ComponentDto::Select(select));
        self
    }

    fn styled_button(
        mut self,
        custom_id: impl Into<String>,
        label: impl Into<String>,
        style: ButtonStyle,
    ) -> Message {
        self.components.push(ComponentDto::Button(ButtonDto {
            custom_id: custom_id.into(),
            label: label.into(),
            style,
        }));
        self
    }
}

impl From<&str> for Message {
    fn from(body: &str) -> Message {
        Message::text(body)
    }
}

impl From<String> for Message {
    fn from(body: String) -> Message {
        Message::text(body)
    }
}

/// Whether a card holds it only with `message_cards.v2`.
fn is_second(node: &WidgetNode) -> bool {
    matches!(node, WidgetNode::Chart(_) | WidgetNode::Rows { .. })
}

/// `route` and `data` from a `custom_id` of the form `route` or `route:data`.
pub fn split_custom_id(custom_id: &str) -> (&str, &str) {
    custom_id.split_once(':').unwrap_or((custom_id, ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_keep_their_order_and_style() {
        let m = Message::text("hi")
            .primary("again:2d6", "Roll again")
            .button("me:2d6", "Only me");
        assert_eq!(m.components.len(), 2);
        let ComponentDto::Button(first) = &m.components[0] else {
            panic!("a button")
        };
        assert_eq!(first.style, ButtonStyle::Primary);
        assert_eq!(first.custom_id, "again:2d6");
    }

    #[test]
    fn a_message_has_one_card_and_keeps_its_buttons_without_it() {
        let m = Message::text("Who's in?")
            .card(Card::new().heading("Old"))
            .primary("in", "In")
            .card(Card::new().heading("New"));
        let cards: Vec<&CardDto> = (m.components.iter())
            .filter_map(|c| match c {
                ComponentDto::Card(card) => Some(card),
                _ => None,
            })
            .collect();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].content, Card::new().heading("New").into_nodes());
        assert_eq!(Message::text("x").card(Card::new()).needs().count(), 0);
        let plain = m.without_card();
        assert_eq!(plain, Message::text("Who's in?").primary("in", "In"));
    }

    #[test]
    fn a_custom_id_is_a_route_and_its_data() {
        assert_eq!(split_custom_id("roll-again:2d6"), ("roll-again", "2d6"));
        assert_eq!(split_custom_id("check-in"), ("check-in", ""));
        assert_eq!(split_custom_id("a:b:c"), ("a", "b:c"));
    }
}
