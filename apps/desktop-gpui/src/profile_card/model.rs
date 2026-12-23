//! What a profile card offers and says, decided without GPUI: the actions for whose
//! card it is, the "now" line, the workspaces you share, where the card floats from
//! what opened it, and the open-or-close rule for the button that opened it.

use gpui::{Anchor, Pixels, Point, point, px};
use time::OffsetDateTime;
use yapp_client_core::friends::FriendState;
use yapp_domain::{ProfileColour, UserId};
use yapp_protocol::http::ProfileDto;
use yapp_protocol::profile::StatusTextDto;

use super::Fetched;
use crate::friends::FriendAction;

/// What a card's buttons do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardAction {
    /// Your own card: open the Profile tab of Settings.
    EditProfile,
    /// Open the one-to-one conversation with them, starting it if there is none.
    Message,
    /// Open the voice room they're in, as its row in the sidebar does.
    JoinVoice,
    /// Start a call in that conversation (it rings them).
    Call,
    /// Their menu: the everyday actions the card has no button for.
    More,
    /// Show or hide the names of the workspaces you share (the card stays open).
    ShowInCommon,
    /// The one friend action the card shows for where you stand
    /// ([`FriendAction::on_card`]); the card stays open and follows the change.
    Friend(FriendAction),
    /// Say what their role at this place in the line lets them do, or stop saying it.
    ExplainRole(usize),
    /// Give them roles, or take them, on the card; or put that away.
    SetRoles,
}

impl CardAction {
    /// Whether the card closes first: it does when the action takes you somewhere else,
    /// not for More (its menu opens over the card), the shared workspaces or their roles.
    pub fn closes_card(self) -> bool {
        !matches!(
            self,
            CardAction::More
                | CardAction::ShowInCommon
                | CardAction::Friend(_)
                | CardAction::ExplainRole(_)
                | CardAction::SetRoles
        )
    }
}

/// The buttons on `person`'s card, seen by `viewer`. Calls are offered only when
/// `can_call` (connected, not the offline fixture); Join voice only when they're in a
/// voice room you can open and aren't in (`joinable`); Add friend beside them when
/// you aren't friends and neither has asked (`friend`, `None` where friends aren't
/// offered). The card's friend line has the other states' action.
pub fn actions(
    viewer: UserId,
    person: UserId,
    can_call: bool,
    joinable: bool,
    friend: Option<FriendState>,
) -> Vec<CardAction> {
    if viewer == person {
        return vec![CardAction::EditProfile];
    }
    let mut actions = vec![CardAction::Message];
    actions.extend(joinable.then_some(CardAction::JoinVoice));
    let add = friend == Some(FriendState::None);
    actions.extend(add.then_some(CardAction::Friend(FriendAction::Add)));
    actions.extend(can_call.then_some(CardAction::Call));
    actions.push(CardAction::More);
    actions
}

/// The line under the banner saying what they're doing now: "In voice · lounge" while
/// they're in the voice room named `room`, nothing otherwise.
pub fn now_line(room: Option<&str>) -> Option<String> {
    room.map(|room| format!("In voice · {room}"))
}

/// What a card shows from a server with profile extras (`profile_extras.v1`): their
/// status sentence (in place of the status word), their colour, and the local-time and
/// here-since chips, worded. All empty on a server without them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardExtras {
    pub sentence: Option<String>,
    pub colour: Option<ProfileColour>,
    pub local_time: Option<String>,
    pub here_since: Option<String>,
}

/// The extras for `name`'s card at `now`: from their `profile` once it's here and their
/// live `sentence`; nothing unless the server `has_feature`.
pub fn extras(
    has_feature: bool,
    name: &str,
    profile: Option<&ProfileDto>,
    sentence: Option<&StatusTextDto>,
    now: OffsetDateTime,
) -> CardExtras {
    if !has_feature {
        return CardExtras::default();
    }
    CardExtras {
        sentence: sentence.map(|s| s.text.clone()),
        colour: profile.and_then(|p| p.colour),
        local_time: profile
            .and_then(|p| p.utc_offset_minutes)
            .map(|offset| local_time_chip(name, offset, now)),
        here_since: profile.and_then(|p| p.here_since).map(here_since_chip),
    }
}

/// The local-time chip: the time on their clock now, `utc_offset_minutes` from UTC,
/// and whose it is ("14:32 where Markus is"), in words that don't guess anyone's gender.
pub fn local_time_chip(name: &str, utc_offset_minutes: i16, now: OffsetDateTime) -> String {
    let theirs = yapp_client_core::profile_extras::local_time_for(utc_offset_minutes, now);
    let clock = format!("{:02}:{:02}", theirs.hour(), theirs.minute());
    match name.trim() {
        "" => format!("{clock} where they are"),
        name => format!("{clock} where {name} is"),
    }
}

/// The here-since chip: the month and year their account was made ("Here since Dec
/// 2026").
pub fn here_since_chip(since: OffsetDateTime) -> String {
    format!(
        "Here since {} {}",
        crate::status_sentence::short_month(since.month()),
        since.year()
    )
}

/// What the workspaces-in-common chip says.
pub fn in_common_chip(shared: &Fetched<Vec<String>>) -> String {
    match shared {
        Fetched::Loading => "Checking workspaces…".to_owned(),
        Fetched::Failed(_) => "Couldn't check workspaces".to_owned(),
        Fetched::Ready(names) => match names.len() {
            0 => "No workspaces in common".to_owned(),
            1 => "1 workspace in common".to_owned(),
            n => format!("{n} workspaces in common"),
        },
    }
}

/// Every shared workspace by name, for a screen reader and the opened chip:
/// "Dev", "Dev and Games", "Dev, Games and Home".
pub fn every_name(names: &[String]) -> String {
    match names.split_last() {
        None => String::new(),
        Some((only, [])) => only.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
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

/// The shared workspaces in a short line, for the chip's tooltip: "None", "Dev", "Dev and Games",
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
    #[test]
    fn more_and_the_shared_list_keep_the_card_open() {
        assert!(
            !CardAction::More.closes_card(),
            "its menu opens over the card"
        );
        assert!(!CardAction::ShowInCommon.closes_card());
        assert!(!CardAction::ExplainRole(0).closes_card());
        assert!(!CardAction::SetRoles.closes_card());
        for action in [
            CardAction::EditProfile,
            CardAction::Message,
            CardAction::JoinVoice,
            CardAction::Call,
        ] {
            assert!(action.closes_card(), "{action:?} goes somewhere else");
        }
    }

    use super::*;

    #[test]
    fn your_own_card_offers_edit_profile_only() {
        let me = UserId::new();
        assert_eq!(actions(me, me, true, true, None), [CardAction::EditProfile]);
    }

    #[test]
    fn someone_elses_card_offers_message_call_when_calls_work_and_more() {
        let (me, them) = (UserId::new(), UserId::new());
        assert_eq!(
            actions(me, them, true, false, None),
            [CardAction::Message, CardAction::Call, CardAction::More]
        );
        assert_eq!(
            actions(me, them, false, false, None),
            [CardAction::Message, CardAction::More]
        );
    }

    #[test]
    fn join_voice_comes_with_message_while_they_are_in_a_room_you_can_open() {
        let (me, them) = (UserId::new(), UserId::new());
        assert_eq!(
            actions(me, them, true, true, None),
            [
                CardAction::Message,
                CardAction::JoinVoice,
                CardAction::Call,
                CardAction::More
            ]
        );
    }

    #[test]
    fn add_friend_sits_beside_message_only_while_neither_has_asked() {
        let (me, them) = (UserId::new(), UserId::new());
        let add = CardAction::Friend(FriendAction::Add);
        assert_eq!(
            actions(me, them, true, false, Some(FriendState::None)),
            [CardAction::Message, add, CardAction::Call, CardAction::More]
        );
        let asked = FriendState::Asked(yapp_domain::FriendRequestId::new());
        for state in [FriendState::Friends, FriendState::AsksYou, asked] {
            assert!(
                !actions(me, them, true, false, Some(state)).contains(&add),
                "{state:?}: the friend line has its action"
            );
        }
        assert!(!actions(me, me, true, false, Some(FriendState::None)).contains(&add));
        assert!(!add.closes_card(), "the card stays and follows the change");
    }

    #[test]
    fn the_now_line_shows_only_while_they_are_in_voice() {
        assert_eq!(
            now_line(Some("lounge")).as_deref(),
            Some("In voice · lounge")
        );
        assert_eq!(now_line(None), None);
    }

    #[test]
    fn the_local_time_chip_says_their_time_and_whose() {
        use time::macros::datetime;
        let now = datetime!(2026-12-19 13:32 UTC);
        assert_eq!(local_time_chip("Markus", 60, now), "14:32 where Markus is");
        assert_eq!(local_time_chip("Ana", -210, now), "10:02 where Ana is");
        assert_eq!(
            local_time_chip("Kai", 600, now),
            "23:32 where Kai is",
            "past midnight would read 00:xx"
        );
        assert_eq!(local_time_chip("  ", 0, now), "13:32 where they are");
    }

    fn profile() -> ProfileDto {
        let mut p = ProfileDto::default_for(yapp_protocol::http::UserDto {
            id: UserId::new(),
            username: "markus".into(),
            display_name: "Markus".into(),
            avatar: None,
            bot: false,
        });
        p.utc_offset_minutes = Some(60);
        p.here_since = Some(time::macros::datetime!(2026-12-01 0:00 UTC));
        p.colour = Some(ProfileColour::Teal);
        p
    }

    #[test]
    fn a_card_shows_the_extras_only_from_a_server_with_them() {
        let now = time::macros::datetime!(2026-12-19 13:32 UTC);
        let p = profile();
        let sentence = StatusTextDto {
            text: "On a train".into(),
            clear_at: None,
        };
        assert_eq!(
            extras(true, "Markus", Some(&p), Some(&sentence), now),
            CardExtras {
                sentence: Some("On a train".into()),
                colour: Some(ProfileColour::Teal),
                local_time: Some("14:32 where Markus is".into()),
                here_since: Some("Here since Dec 2026".into()),
            }
        );
        assert_eq!(
            extras(false, "Markus", Some(&p), Some(&sentence), now),
            CardExtras::default(),
            "nothing extra without the feature"
        );
        let mut private = p.clone();
        private.utc_offset_minutes = None;
        assert_eq!(
            extras(true, "Markus", Some(&private), None, now).local_time,
            None,
            "no chip unless they share their time"
        );
        assert_eq!(
            extras(true, "Markus", None, Some(&sentence), now),
            CardExtras {
                sentence: Some("On a train".into()),
                ..CardExtras::default()
            },
            "the sentence shows before the profile arrives"
        );
    }

    #[test]
    fn here_since_says_the_month_and_year() {
        use time::macros::datetime;
        assert_eq!(
            here_since_chip(datetime!(2026-12-01 0:00 UTC)),
            "Here since Dec 2026"
        );
        assert_eq!(
            here_since_chip(datetime!(2025-03-14 0:00 UTC)),
            "Here since Mar 2025"
        );
    }

    #[test]
    fn the_in_common_chip_counts_the_workspaces() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let chip = |n: &[&str]| in_common_chip(&Fetched::Ready(names(n)));
        assert_eq!(chip(&[]), "No workspaces in common");
        assert_eq!(chip(&["Dev"]), "1 workspace in common");
        assert_eq!(chip(&["Dev", "Games"]), "2 workspaces in common");
        assert_eq!(in_common_chip(&Fetched::Loading), "Checking workspaces…");
        assert_eq!(
            in_common_chip(&Fetched::Failed("offline".into())),
            "Couldn't check workspaces"
        );
    }

    #[test]
    fn every_shared_workspace_can_be_read_by_name() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(every_name(&names(&["Dev"])), "Dev");
        assert_eq!(every_name(&names(&["Dev", "Games"])), "Dev and Games");
        assert_eq!(
            every_name(&names(&["A", "B", "C", "D", "E"])),
            "A, B, C, D and E",
            "no name hidden behind \"and 2 more\""
        );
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
