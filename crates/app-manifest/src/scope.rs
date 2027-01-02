//! Scopes and event types (ADR-0016 sections 3 and 4).

use std::fmt;

use serde::Serialize;

/// What an app may do. Declared in name order, which is also the canonical order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum Scope {
    /// Ask people for a yes to one exact thing (`asks`, host API 1.2), as a card on a message: it
    /// needs `messages:write` too. An agent never gets it.
    #[serde(rename = "asks")]
    Asks,
    /// Slash commands in the composer, and the interactions they and its buttons send.
    #[serde(rename = "commands")]
    Commands,
    /// Read the docs its owner let it into. For agents alone: the server makes those, and takes no
    /// manifest with it from anybody.
    #[serde(rename = "docs:read")]
    DocsRead,
    /// Change the docs its owner let it into to write. For agents alone, too.
    #[serde(rename = "docs:write")]
    DocsWrite,
    /// Its game's program sits at the game's tables.
    #[serde(rename = "games")]
    Games,
    /// List the workspace's members.
    #[serde(rename = "members:read")]
    MembersRead,
    /// Read the history of channels the bot may read.
    #[serde(rename = "messages:read")]
    MessagesRead,
    /// Post, and edit and delete its own messages.
    #[serde(rename = "messages:write")]
    MessagesWrite,
    /// Add and remove its own reactions.
    #[serde(rename = "reactions:write")]
    ReactionsWrite,
    /// Play sound in the voice rooms an admin allows it in. It can't hear them, and it does learn
    /// who is there and when they talk.
    #[serde(rename = "voice:speak")]
    VoiceSpeak,
    /// Set the content of its widgets.
    #[serde(rename = "widgets")]
    Widgets,
}

impl Scope {
    /// Every scope, in canonical order.
    pub const ALL: [Scope; 11] = [
        Scope::Asks,
        Scope::Commands,
        Scope::DocsRead,
        Scope::DocsWrite,
        Scope::Games,
        Scope::MembersRead,
        Scope::MessagesRead,
        Scope::MessagesWrite,
        Scope::ReactionsWrite,
        Scope::VoiceSpeak,
        Scope::Widgets,
    ];

    /// Its name in manifests and on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Asks => "asks",
            Scope::Commands => "commands",
            Scope::DocsRead => "docs:read",
            Scope::DocsWrite => "docs:write",
            Scope::Games => "games",
            Scope::MembersRead => "members:read",
            Scope::MessagesRead => "messages:read",
            Scope::MessagesWrite => "messages:write",
            Scope::ReactionsWrite => "reactions:write",
            Scope::VoiceSpeak => "voice:speak",
            Scope::Widgets => "widgets",
        }
    }

    /// The scope with this name, if there is one.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == name)
    }
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An event an app can subscribe to. Declared in name order, the canonical order.
/// (`interaction` isn't here: an app gets it with the `commands` or `widgets` scope.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum EventType {
    #[serde(rename = "app.installed")]
    AppInstalled,
    #[serde(rename = "app.uninstalled")]
    AppUninstalled,
    #[serde(rename = "message.created")]
    MessageCreated,
    #[serde(rename = "message.deleted")]
    MessageDeleted,
    #[serde(rename = "message.updated")]
    MessageUpdated,
    #[serde(rename = "reaction.added")]
    ReactionAdded,
    #[serde(rename = "workspace.member.joined")]
    WorkspaceMemberJoined,
}

impl EventType {
    /// Every event type, in canonical order.
    pub const ALL: [EventType; 7] = [
        EventType::AppInstalled,
        EventType::AppUninstalled,
        EventType::MessageCreated,
        EventType::MessageDeleted,
        EventType::MessageUpdated,
        EventType::ReactionAdded,
        EventType::WorkspaceMemberJoined,
    ];

    /// Its name in manifests and envelopes.
    pub fn as_str(self) -> &'static str {
        match self {
            EventType::AppInstalled => "app.installed",
            EventType::AppUninstalled => "app.uninstalled",
            EventType::MessageCreated => "message.created",
            EventType::MessageDeleted => "message.deleted",
            EventType::MessageUpdated => "message.updated",
            EventType::ReactionAdded => "reaction.added",
            EventType::WorkspaceMemberJoined => "workspace.member.joined",
        }
    }

    /// The event type with this name, if there is one.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.as_str() == name)
    }

    /// The scope an app needs to subscribe to it; `None` for events about the app itself.
    pub fn required_scope(self) -> Option<Scope> {
        match self {
            EventType::AppInstalled | EventType::AppUninstalled => None,
            EventType::MessageCreated
            | EventType::MessageDeleted
            | EventType::MessageUpdated
            | EventType::ReactionAdded => Some(Scope::MessagesRead),
            EventType::WorkspaceMemberJoined => Some(Scope::MembersRead),
        }
    }
}

impl fmt::Display for EventType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_order_is_name_order() {
        let scopes: Vec<_> = Scope::ALL.iter().map(|s| s.as_str()).collect();
        assert!(scopes.is_sorted());
        assert!(Scope::ALL.is_sorted());
        let events: Vec<_> = EventType::ALL.iter().map(|e| e.as_str()).collect();
        assert!(events.is_sorted());
        assert!(EventType::ALL.is_sorted());
    }

    #[test]
    fn names_read_back_and_serialize_as_themselves() {
        for s in Scope::ALL {
            assert_eq!(Scope::parse(s.as_str()), Some(s));
            assert_eq!(serde_json::to_string(&s).ok(), Some(format!("\"{s}\"")));
        }
        for e in EventType::ALL {
            assert_eq!(EventType::parse(e.as_str()), Some(e));
            assert_eq!(serde_json::to_string(&e).ok(), Some(format!("\"{e}\"")));
        }
        assert_eq!(Scope::parse("admin"), None);
        assert_eq!(Scope::parse("voice:hear"), None);
    }
}
