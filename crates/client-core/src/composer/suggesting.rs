//! The list open over the composer: the session it completes, the actions the registry
//! found for it, and the highlight. Each edit or caret move updates it; the highlight
//! follows its item while the query stays the same.

use super::action::{Action, ActionKey, Section};
use super::context::ActionContext;
use super::list::{ListKey, ListNav, ListOutcome, Start};
use super::recents::Recents;
use super::registry::{Registry, Suggestions};
use super::scope::Scope;
use super::session::Session;
use super::source::Trigger;

/// Why an open list has nothing in it: a `/` that matches no command still shows a
/// row saying so, so commands never seem broken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Empty {
    /// Nothing typed after the slash, and there are no commands here.
    NoCommands,
    /// No command has the name typed (`/xyz`).
    NoSuchCommand(String),
}

/// An open suggestion list.
#[derive(Debug, Clone)]
pub struct Suggesting {
    session: Session,
    found: Suggestions,
    nav: ListNav<ActionKey>,
    /// A choice the person must make (#163: apps sharing a command name), not
    /// suggestions for what's typed.
    choosing: bool,
}

impl Suggesting {
    /// The list for `text` with the caret at `cursor`, from `registry`, if anything is
    /// being typed there that it has matches for, or if it's a `/name` (with no
    /// matches, the list is [empty](Suggesting::empty)). `before` is the list open until
    /// now: its highlight carries over while the query is the same.
    pub fn update(
        before: Option<Suggesting>,
        text: &str,
        cursor: usize,
        registry: &Registry<'_>,
        cx: &ActionContext,
        recents: &Recents,
    ) -> Option<Suggesting> {
        let session = Session::at(text, cursor)?;
        let found = registry.suggest(session.query(), cx, recents, Scope::All);
        if found.is_empty() && session.trigger != Trigger::Command {
            return None;
        }
        let keys = found.keys();
        let nav = match before {
            Some(before)
                if !before.choosing
                    && before.session.trigger == session.trigger
                    && before.session.query == session.query =>
            {
                let mut nav = before.nav;
                nav.refresh(keys);
                nav
            }
            _ => ListNav::new(keys, Start::First),
        };
        Some(Suggesting {
            session,
            found,
            nav,
            choosing: false,
        })
    }

    /// A choice among `actions` for `session` that the person must make themselves:
    /// nothing is highlighted until they move to one.
    pub fn choice(session: Session, section: Section, actions: Vec<Action>) -> Suggesting {
        let found = Suggestions::single(section, actions);
        let nav = ListNav::new(found.keys(), Start::Nothing);
        Suggesting {
            session,
            found,
            nav,
            choosing: true,
        }
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    pub fn suggestions(&self) -> &Suggestions {
        &self.found
    }

    /// Why there's nothing in it, if there isn't.
    pub fn empty(&self) -> Option<Empty> {
        if !self.found.is_empty() {
            return None;
        }
        Some(match self.session.query.as_str() {
            "" => Empty::NoCommands,
            name => Empty::NoSuchCommand(name.to_owned()),
        })
    }

    /// Whether it lists commands for a `/name` being typed (or to choose between).
    pub fn for_command(&self) -> bool {
        self.session.trigger == Trigger::Command
    }

    /// Whether this is a choice the person must make (see [`Suggesting::choice`]).
    pub fn choosing(&self) -> bool {
        self.choosing
    }

    /// The action at `index`, in list order.
    pub fn get(&self, index: usize) -> Option<&Action> {
        self.found.get(index)
    }

    /// The index highlighted, if any.
    pub fn highlighted(&self) -> Option<usize> {
        self.nav.highlighted()
    }

    /// Whether the person moved the highlight where it is.
    pub fn chosen(&self) -> bool {
        self.nav.chosen()
    }

    /// Handle a key (see [`ListNav::key`]).
    pub fn key(&mut self, key: ListKey) -> ListOutcome {
        self.nav.key(key)
    }

    /// The pointer is over the item at `index`. Returns whether the highlight moved.
    pub fn hover(&mut self, index: usize) -> bool {
        let was = self.nav.highlighted();
        self.nav.hover(index);
        self.nav.highlighted() != was
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::sources::People;
    use crate::composer::sources::testing::in_channel;
    use yapp_domain::UserId;
    use yapp_protocol::http::UserDto;

    fn someone(username: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: username.into(),
            display_name: username.into(),
            avatar: None,
            bot: false,
        }
    }

    fn update(before: Option<Suggesting>, people: &[UserDto], text: &str) -> Option<Suggesting> {
        let registry = Registry::new().with(People {
            people,
            me: UserId::new(),
        });
        let cursor = text.len();
        Suggesting::update(
            before,
            text,
            cursor,
            &registry,
            &in_channel(),
            &Recents::default(),
        )
    }

    fn highlighted_label(list: &Suggesting) -> Option<&str> {
        list.get(list.highlighted()?).map(|a| a.label.as_str())
    }

    #[test]
    fn typing_a_mention_opens_the_list_on_the_best_match() {
        let people = [someone("bob"), someone("alba"), someone("al")];
        let list = update(None, &people, "hi @al").expect("open");
        assert_eq!(list.session().range, 3..6);
        assert_eq!(list.suggestions().len(), 2);
        assert_eq!(highlighted_label(&list), Some("alba"));
        assert!(!list.choosing());
        assert!(
            update(None, &people, "hi @zed").is_none(),
            "no matches, no list"
        );
        assert!(update(None, &people, "hi").is_none(), "nothing being typed");
    }

    #[test]
    fn arrows_move_the_highlight() {
        let people = [someone("alba"), someone("al")];
        let mut list = update(None, &people, "@a").expect("open");
        assert_eq!(list.key(ListKey::Down), ListOutcome::Moved);
        assert_eq!(highlighted_label(&list), Some("al"));
        assert_eq!(list.key(ListKey::Enter), ListOutcome::Pick(1));
    }

    #[test]
    fn the_highlight_survives_new_results_and_resets_on_a_new_query() {
        let mut people = vec![someone("alba"), someone("al")];
        let mut list = update(None, &people, "@a").expect("open");
        list.key(ListKey::Down);
        // Who can read the channel is fetched again: someone new matches too.
        people.insert(0, someone("ada"));
        let list = update(Some(list), &people, "@a").expect("open");
        assert_eq!(highlighted_label(&list), Some("al"), "still on al");
        assert!(list.chosen());
        let list = update(Some(list), &people, "@al").expect("open");
        assert_eq!(
            highlighted_label(&list),
            Some("alba"),
            "a new query starts over"
        );
        assert!(!list.chosen());
    }

    #[test]
    fn a_choice_starts_with_nothing_highlighted() {
        let people = [someone("alba"), someone("al")];
        let open = update(None, &people, "@a").expect("open");
        let actions: Vec<Action> = open.suggestions().iter().cloned().collect();
        let mut choice = Suggesting::choice(open.session().clone(), Section::People, actions);
        assert!(choice.choosing());
        assert_eq!(choice.highlighted(), None);
        assert_eq!(
            choice.key(ListKey::Enter),
            ListOutcome::Unhandled,
            "never a guess"
        );
        choice.key(ListKey::Down);
        assert_eq!(choice.key(ListKey::Enter), ListOutcome::Pick(0));
        // Typing again replaces the choice with suggestions for what's typed.
        let list = update(Some(choice), &people, "@a").expect("open");
        assert!(!list.choosing());
        assert_eq!(list.highlighted(), Some(0));
    }

    #[test]
    fn the_pointer_moves_the_highlight() {
        let people = [someone("alba"), someone("al")];
        let mut list = update(None, &people, "@a").expect("open");
        assert!(list.hover(1));
        assert!(!list.hover(1), "already there");
        assert_eq!(highlighted_label(&list), Some("al"));
    }

    #[test]
    fn a_slash_that_matches_nothing_still_shows_a_row_saying_so() {
        let registry = Registry::new();
        let open = |text: &str| {
            let cx = in_channel();
            Suggesting::update(None, text, text.len(), &registry, &cx, &Recents::default())
        };
        let nothing = open("/").expect("a list, not none");
        assert!(nothing.suggestions().is_empty());
        assert_eq!(nothing.empty(), Some(Empty::NoCommands));
        let unknown = open("/xyz").expect("a list, not none");
        assert_eq!(unknown.empty(), Some(Empty::NoSuchCommand("xyz".into())));
        assert_eq!(unknown.highlighted(), None);
        assert!(open("/xyz ").is_none(), "the name is done");
        assert!(open("//").is_none(), "a literal slash");
        assert!(
            update(None, &[], "@zed").is_none(),
            "names still show nothing"
        );
        let people = [someone("al")];
        assert_eq!(update(None, &people, "@al").and_then(|l| l.empty()), None);
    }
}
