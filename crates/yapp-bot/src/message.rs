//! What a bot says: text and, optionally, a note, up to five buttons and a select
//! (ADR-0016 section 7). One builder for posting, editing and answering, so a message
//! looks the same wherever it's sent.
//!
//! A button's `custom_id` comes back when it's clicked. The SDK's router reads it as
//! `route` or `route:data` (`roll-again:2d6`), so one handler serves every button of a
//! kind and the data says which one.

use yapp_protocol::interactions::{ButtonDto, ButtonStyle, ComponentDto, NoteDto, SelectDto};

/// A message to send.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    pub body: String,
    pub components: Vec<ComponentDto>,
}

impl Message {
    /// A message saying `body`.
    pub fn text(body: impl Into<String>) -> Message {
        Message {
            body: body.into(),
            components: Vec::new(),
        }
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
    fn a_custom_id_is_a_route_and_its_data() {
        assert_eq!(split_custom_id("roll-again:2d6"), ("roll-again", "2d6"));
        assert_eq!(split_custom_id("check-in"), ("check-in", ""));
        assert_eq!(split_custom_id("a:b:c"), ("a", "b:c"));
    }
}
