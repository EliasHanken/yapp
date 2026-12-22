//! People for `@name`: who can read the channel, not you. Picking one puts `@username `
//! in the draft.

use yapp_domain::UserId;
use yapp_protocol::http::UserDto;

use crate::composer::{
    Action, ActionContext, ActionKey, ActionSource, Effect, Query, Section, Trigger, Visual,
};

/// The people who can read the channel, as last fetched.
pub struct People<'a> {
    pub people: &'a [UserDto],
    /// You: never suggested.
    pub me: UserId,
}

impl ActionSource for People<'_> {
    fn actions(&self, query: Query<'_>, _: &ActionContext) -> Vec<Action> {
        if query.trigger != Trigger::Mention {
            return Vec::new();
        }
        self.people
            .iter()
            .filter(|p| p.id != self.me)
            .map(person)
            .collect()
    }
}

fn person(p: &UserDto) -> Action {
    Action {
        key: ActionKey::new("person", p.id),
        section: Section::People,
        label: p.display_name.clone(),
        usage: None,
        detail: Some(format!("@{}", p.username)),
        trailing: None,
        visual: Visual::Person(p.id),
        heading: None,
        spoken: format!("{} (@{})", p.display_name, p.username),
        keys: None,
        // The username first: it's unique, a display name may not be.
        terms: vec![p.username.clone(), p.display_name.clone()],
        also: "",
        effect: Effect::Insert(format!("@{} ", p.username)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::Registry;
    use crate::composer::sources::testing::{ask, labels};

    fn someone(username: &str, display: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: username.into(),
            display_name: display.into(),
            avatar: None,
            bot: false,
        }
    }

    #[test]
    fn usernames_and_names_first_then_name_words_and_never_you() {
        let me = someone("me", "Me");
        let people = vec![
            someone("alice", "Alice Smith"),
            someone("bob", "Bob Alder"),
            someone("al", "Al"),
            me.clone(),
        ];
        let registry = Registry::new().with(People {
            people: &people,
            me: me.id,
        });
        assert_eq!(
            labels(&ask(&registry, Trigger::Mention, "al")),
            ["Alice Smith", "Al", "Bob Alder"]
        );
        assert_eq!(
            labels(&ask(&registry, Trigger::Mention, "SMI")),
            ["Alice Smith"]
        );
        assert_eq!(
            ask(&registry, Trigger::Mention, "").len(),
            3,
            "everyone but you"
        );
        assert!(ask(&registry, Trigger::Mention, "me").is_empty(), "not you");
        assert!(
            ask(&registry, Trigger::Emoji, "al").is_empty(),
            "only for @"
        );
    }

    #[test]
    fn picking_someone_mentions_them_by_username() {
        let people = vec![someone("ann", "Ann Lee")];
        let registry = Registry::new().with(People {
            people: &people,
            me: UserId::new(),
        });
        let found = ask(&registry, Trigger::Mention, "an");
        let ann = found.get(0).expect("suggested");
        assert_eq!(ann.effect, Effect::Insert("@ann ".into()));
        assert_eq!(ann.detail.as_deref(), Some("@ann"));
        assert_eq!(ann.spoken, "Ann Lee (@ann)");
    }
}
