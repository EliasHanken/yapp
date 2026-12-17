//! What a profile card offers and says, decided without GPUI: the actions for whose
//! card it is, the workspaces you share, where the card floats from what opened it,
//! and the open-or-close rule for the button that opened it.

use gpui::{Anchor, Pixels, Point, point, px};
use yapp_domain::UserId;

/// What a card's buttons do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardAction {
    /// Your own card: open the Profile tab of Settings.
    EditProfile,
    /// Open the one-to-one conversation with them, starting it if there is none.
    Message,
    /// Start a call in that conversation (it rings them).
    Call,
}

/// The buttons on `person`'s card, seen by `viewer`. Calls are offered only when
/// `can_call` (connected, not the offline fixture).
pub fn actions(viewer: UserId, person: UserId, can_call: bool) -> Vec<CardAction> {
    if viewer == person {
        return vec![CardAction::EditProfile];
    }
    let mut actions = vec![CardAction::Message];
    if can_call {
        actions.push(CardAction::Call);
    }
    actions
}

/// What the Call button says: starting one moves you out of a call you're in.
pub fn call_label(in_a_call: bool, name: &str) -> String {
    match in_a_call {
        true => format!("Leave your call and call {name}"),
        false => format!("Call {name}"),
    }
}

/// The names of the workspaces both of you are in, by name. Each workspace comes
/// with whether `person` is among its members.
pub fn in_common(workspaces: impl IntoIterator<Item = (String, bool)>) -> Vec<String> {
    let mut names: Vec<String> = workspaces
        .into_iter()
        .filter_map(|(name, theirs)| theirs.then_some(name))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// How many workspace names are spelled out before "and N more".
const NAMED: usize = 3;

/// The shared workspaces in a line: "None", "Dev", "Dev and Games",
/// "Dev, Games and Home", "Dev, Games, Home and 2 more".
pub fn in_common_line(names: &[String]) -> String {
    match names {
        [] => "None".to_owned(),
        [one] => one.clone(),
        _ if names.len() <= NAMED => {
            let (last, rest) = names.split_last().expect("two or more");
            format!("{} and {last}", rest.join(", "))
        }
        _ => format!(
            "{} and {} more",
            names[..NAMED].join(", "),
            names.len() - NAMED
        ),
    }
}

/// What opened a card, which decides where it floats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opener {
    /// Your profile bar at the bottom of the sidebar: the card rises above it.
    ProfileBar,
    /// A person in the Details panel at the window's right: the card sits to its left.
    DetailsPanel,
    /// A mention in a message: the card drops below it.
    Mention,
    /// A message's author (picture or name): the card sits to the right of the press.
    Author,
}

/// The gap between a card and what opened it.
const GAP: f32 = 8.0;

impl Opener {
    /// Which corner of the card sits at the point it opened from, and how far off.
    pub fn placement(self) -> (Anchor, Point<Pixels>) {
        match self {
            Opener::ProfileBar => (Anchor::BottomLeft, point(px(0.0), px(-GAP))),
            Opener::DetailsPanel => (Anchor::TopRight, point(px(-GAP), px(0.0))),
            Opener::Mention => (Anchor::TopLeft, point(px(0.0), px(GAP))),
            Opener::Author => (Anchor::TopLeft, point(px(GAP), px(0.0))),
        }
    }
}

/// The username a mention names, from its text (`@alice`).
pub fn mentioned(pill: &str) -> &str {
    pill.strip_prefix('@').unwrap_or(pill)
}

/// The card's open-or-close rule for the button that opened it. A press outside the
/// card closes it, and a press on its own button arrives first as that, then as the
/// button's click: the click from the press that just closed `who`'s card leaves it
/// closed instead of opening it again. A press on someone else opens theirs.
#[derive(Debug)]
pub struct Reopen<K> {
    closed_by: Option<(Point<Pixels>, K)>,
}

impl<K> Default for Reopen<K> {
    fn default() -> Self {
        Reopen { closed_by: None }
    }
}

impl<K: PartialEq> Reopen<K> {
    /// A press outside `who`'s open card went down at `at`: it closes the card.
    pub fn closed_by_press(&mut self, at: Point<Pixels>, who: K) {
        self.closed_by = Some((at, who));
    }

    /// Something else closed it (Escape, a choice in it).
    pub fn closed(&mut self) {
        self.closed_by = None;
    }

    /// A button that opens `who`'s card was clicked, the press going down at
    /// `pressed_at` (`None` from the keyboard): whether to open it.
    pub fn should_open(&mut self, pressed_at: Option<Point<Pixels>>, who: K) -> bool {
        let closed_by = self.closed_by.take();
        match (pressed_at, closed_by) {
            (Some(at), Some((closing, whose))) => !(at == closing && who == whose),
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn your_own_card_offers_edit_profile_only() {
        let me = UserId::new();
        assert_eq!(actions(me, me, true), [CardAction::EditProfile]);
    }

    #[test]
    fn someone_elses_card_offers_message_and_call_when_calls_work() {
        let (me, them) = (UserId::new(), UserId::new());
        assert_eq!(
            actions(me, them, true),
            [CardAction::Message, CardAction::Call]
        );
        assert_eq!(actions(me, them, false), [CardAction::Message]);
    }

    #[test]
    fn the_call_button_says_when_it_moves_you_out_of_a_call() {
        assert_eq!(call_label(false, "Alice"), "Call Alice");
        assert_eq!(call_label(true, "Alice"), "Leave your call and call Alice");
    }

    #[test]
    fn workspaces_in_common_are_theirs_too_by_name() {
        let shared = in_common([
            ("games".to_owned(), true),
            ("Work".to_owned(), false),
            ("Dev".to_owned(), true),
        ]);
        assert_eq!(shared, ["Dev", "games"]);
    }

    #[test]
    fn workspaces_in_common_read_as_a_short_line() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(in_common_line(&[]), "None");
        assert_eq!(in_common_line(&names(&["Dev"])), "Dev");
        assert_eq!(in_common_line(&names(&["Dev", "Games"])), "Dev and Games");
        assert_eq!(
            in_common_line(&names(&["Dev", "Games", "Home"])),
            "Dev, Games and Home"
        );
        assert_eq!(
            in_common_line(&names(&["A", "B", "C", "D", "E"])),
            "A, B, C and 2 more"
        );
    }

    #[test]
    fn each_opener_places_the_card_beside_it() {
        assert_eq!(Opener::ProfileBar.placement().0, Anchor::BottomLeft);
        assert!(
            Opener::ProfileBar.placement().1.y < px(0.0),
            "above the bar"
        );
        assert_eq!(Opener::DetailsPanel.placement().0, Anchor::TopRight);
        assert!(
            Opener::DetailsPanel.placement().1.x < px(0.0),
            "left of the panel"
        );
        assert_eq!(Opener::Mention.placement().0, Anchor::TopLeft);
        assert!(
            Opener::Mention.placement().1.y > px(0.0),
            "below the mention"
        );
        assert_eq!(Opener::Author.placement().0, Anchor::TopLeft);
        assert!(
            Opener::Author.placement().1.x > px(0.0),
            "right of the author"
        );
    }

    #[test]
    fn a_mention_names_its_username() {
        assert_eq!(mentioned("@alice"), "alice");
        assert_eq!(mentioned("bob"), "bob");
    }

    #[test]
    fn the_press_that_closed_the_card_does_not_reopen_it() {
        let mut rule = Reopen::default();
        let at = point(px(10.0), px(20.0));
        rule.closed_by_press(at, "alice");
        assert!(
            !rule.should_open(Some(at), "alice"),
            "same press: stays closed"
        );
        assert!(
            rule.should_open(Some(at), "alice"),
            "the next press opens it"
        );
    }

    #[test]
    fn the_press_that_closed_one_card_opens_someone_elses() {
        let mut rule = Reopen::default();
        let at = point(px(10.0), px(20.0));
        rule.closed_by_press(at, "alice");
        assert!(rule.should_open(Some(at), "bob"));
    }

    #[test]
    fn a_press_elsewhere_or_the_keyboard_opens_it() {
        let here = point(px(10.0), px(20.0));
        let mut rule = Reopen::default();
        rule.closed_by_press(point(px(400.0), px(300.0)), "alice");
        assert!(rule.should_open(Some(here), "alice"));
        rule.closed_by_press(here, "alice");
        assert!(rule.should_open(None, "alice"), "the keyboard always opens");
        rule.closed_by_press(here, "alice");
        rule.closed();
        assert!(rule.should_open(Some(here), "alice"));
    }
}
