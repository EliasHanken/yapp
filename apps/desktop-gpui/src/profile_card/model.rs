//! What a profile card offers and says, decided without GPUI: the actions for whose
//! card it is, what it says of their status and clock, the workspaces you share, where the
//! card floats from what opened it, and the open-or-close rule for the button that opened
//! it. What it says of their voice room is in `room`.

use gpui::{Anchor, Pixels, Point, point, px};
use time::OffsetDateTime;
use yapp_client_core::ClientError;
use yapp_client_core::friends::FriendState;
use yapp_domain::{Presence, ProfileColour, UserId};
use yapp_protocol::http::ProfileDto;
use yapp_protocol::profile::StatusTextDto;

use super::Fetched;
use crate::friends::FriendAction;
use crate::status_sentence::until_words;

/// What a card's buttons do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardAction {
    /// Your own card: open the Profile tab of Settings.
    EditProfile,
    /// Your own card: be shown like this from now on.
    ShowAs(Presence),
    /// Open the one-to-one conversation with them, starting it if there is none.
    Message,
    /// Join the voice room they're in, leaving the one you're in.
    JoinVoice,
    /// Your own card: open the voice room you're in, as its row in the sidebar does.
    GoToRoom,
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
                | CardAction::ShowAs(_)
                | CardAction::ShowInCommon
                | CardAction::Friend(_)
                | CardAction::ExplainRole(_)
                | CardAction::SetRoles
        )
    }
}

/// The buttons at the end of `person`'s card, seen by `viewer`. Calls are offered only
/// when `can_call` (connected, not the offline fixture); Add friend beside them when
/// you aren't friends and neither has asked (`friend`, `None` where friends aren't
/// offered). The card's friend line has the other states' action, and their voice room
/// its own Join.
pub fn actions(
    viewer: UserId,
    person: UserId,
    can_call: bool,
    friend: Option<FriendState>,
) -> Vec<CardAction> {
    if viewer == person {
        return vec![CardAction::EditProfile];
    }
    let mut actions = vec![CardAction::Message];
    let add = friend == Some(FriendState::None);
    actions.extend(add.then_some(CardAction::Friend(FriendAction::Add)));
    actions.extend(can_call.then_some(CardAction::Call));
    actions.push(CardAction::More);
    actions
}

/// What a card shows from a server with profile extras (`profile_extras.v1`): their
/// status sentence, their colour, and the time where they are. All empty on a server
/// without them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardExtras {
    pub sentence: Option<Sentence>,
    pub colour: Option<ProfileColour>,
    pub local_time: Option<LocalTime>,
}

/// A status sentence as a card shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sentence {
    pub text: String,
    /// What follows it when it ends: " until 17:00" ([`until_words`]).
    pub end: Option<String>,
}

impl Sentence {
    /// `text`, going at `clear_at` if it does, as it reads at `now`; beside the clock of
    /// someone `elsewhere`, whose hours aren't yours.
    pub fn new(
        text: String,
        clear_at: Option<OffsetDateTime>,
        elsewhere: bool,
        now: OffsetDateTime,
    ) -> Self {
        let end = clear_at.and_then(|at| until_words(&text, at, elsewhere, now));
        Sentence { text, end }
    }

    /// All of it on one line: "Painting the boat until 17:00".
    pub fn line(&self) -> String {
        format!("{}{}", self.text, self.end.as_deref().unwrap_or_default())
    }
}

/// The time where someone is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalTime {
    /// "14:32".
    pub clock: String,
    /// "14:32 where Markus is".
    pub said: String,
}

/// The extras for `name`'s card at `now`: from their `profile` once it's here and their
/// live `sentence`; nothing unless the server `has_feature`. `mine` is your own offset
/// from UTC, or `None` on your own card, which shows no clock.
pub fn extras(
    has_feature: bool,
    name: &str,
    profile: Option<&ProfileDto>,
    sentence: Option<&StatusTextDto>,
    mine: Option<i16>,
    now: OffsetDateTime,
) -> CardExtras {
    if !has_feature {
        return CardExtras::default();
    }
    let theirs = profile.and_then(|p| p.utc_offset_minutes);
    let elsewhere = mine.is_some() && theirs.is_some() && mine != theirs;
    CardExtras {
        sentence: sentence.map(|s| Sentence::new(s.text.clone(), s.clear_at, elsewhere, now)),
        colour: profile.and_then(|p| p.colour),
        local_time: theirs.map(|offset| local_time(name, offset, now)),
    }
}

/// The time on `name`'s clock now, `utc_offset_minutes` from UTC, and whose it is, in
/// words that don't guess anyone's gender.
pub fn local_time(name: &str, utc_offset_minutes: i16, now: OffsetDateTime) -> LocalTime {
    let theirs = yapp_client_core::profile_extras::local_time_for(utc_offset_minutes, now);
    let clock = format!("{:02}:{:02}", theirs.hour(), theirs.minute());
    let said = match name.trim() {
        "" => format!("{clock} where they are"),
        name => format!("{clock} where {name} is"),
    };
    LocalTime { clock, said }
}

/// What a card knows of someone after `answer`, asked while it knew `before`. No answer
/// leaves what's there, unless it's that there's nothing for you to see any more.
pub fn answered(
    before: &Fetched<ProfileDto>,
    answer: Result<ProfileDto, ClientError>,
) -> Fetched<ProfileDto> {
    match (before, answer) {
        (_, Ok(profile)) => Fetched::Ready(profile),
        (Fetched::Ready(_), Err(e)) if !matches!(e, ClientError::NotFound) => {
            log::warn!("fetching a profile again: {e}");
            before.clone()
        }
        (_, Err(e)) => Fetched::Failed(e.to_string()),
    }
}

/// How many workspaces you share, for the card.
pub fn in_common_count(shared: &Fetched<Vec<String>>) -> String {
    match shared {
        Fetched::Loading => "Checking workspaces…".to_owned(),
        Fetched::Failed(_) => "Couldn't check workspaces".to_owned(),
        Fetched::Ready(names) => match names.len() {
            0 => "No workspaces shared".to_owned(),
            1 => "1 workspace shared".to_owned(),
            n => format!("{n} workspaces shared"),
        },
    }
}

/// Every shared workspace by name, for a screen reader and the opened list:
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

/// The shared workspaces in a short line, for a tooltip: "None", "Dev", "Dev and Games",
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
    /// Your profile bar at the bottom of the sidebar: the card rises above it, wherever on
    /// it you pressed.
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
        assert!(!CardAction::ShowAs(Presence::Idle).closes_card());
        assert!(!CardAction::ExplainRole(0).closes_card());
        assert!(!CardAction::SetRoles.closes_card());
        for action in [
            CardAction::EditProfile,
            CardAction::Message,
            CardAction::JoinVoice,
            CardAction::GoToRoom,
            CardAction::Call,
        ] {
            assert!(action.closes_card(), "{action:?} goes somewhere else");
        }
    }

    use super::*;

    #[test]
    fn your_own_card_offers_edit_profile_only() {
        let me = UserId::new();
        assert_eq!(actions(me, me, true, None), [CardAction::EditProfile]);
    }

    #[test]
    fn someone_elses_card_offers_message_call_when_calls_work_and_more() {
        let (me, them) = (UserId::new(), UserId::new());
        assert_eq!(
            actions(me, them, true, None),
            [CardAction::Message, CardAction::Call, CardAction::More]
        );
        assert_eq!(
            actions(me, them, false, None),
            [CardAction::Message, CardAction::More]
        );
    }

    #[test]
    fn add_friend_sits_beside_message_only_while_neither_has_asked() {
        let (me, them) = (UserId::new(), UserId::new());
        let add = CardAction::Friend(FriendAction::Add);
        assert_eq!(
            actions(me, them, true, Some(FriendState::None)),
            [CardAction::Message, add, CardAction::Call, CardAction::More]
        );
        let asked = FriendState::Asked(yapp_domain::FriendRequestId::new());
        for state in [FriendState::Friends, FriendState::AsksYou, asked] {
            assert!(
                !actions(me, them, true, Some(state)).contains(&add),
                "{state:?}: the friend line has its action"
            );
        }
        assert!(!actions(me, me, true, Some(FriendState::None)).contains(&add));
        assert!(!add.closes_card(), "the card stays and follows the change");
    }

    #[test]
    fn the_time_where_they_are_says_whose_it_is() {
        use time::macros::datetime;
        let now = datetime!(2026-12-19 13:32 UTC);
        let said = |name, offset| local_time(name, offset, now).said;
        assert_eq!(local_time("Markus", 60, now).clock, "14:32");
        assert_eq!(said("Markus", 60), "14:32 where Markus is");
        assert_eq!(said("Ana", -210), "10:02 where Ana is");
        assert_eq!(said("Kai", 645), "00:17 where Kai is", "past midnight");
        assert_eq!(said("  ", 0), "13:32 where they are");
    }

    #[test]
    fn a_sentence_says_when_it_ends_once() {
        let now = OffsetDateTime::now_utc();
        let at = now + time::Duration::hours(2);
        let ends = |text: &str, at| Sentence::new(text.to_owned(), at, false, now).line();
        assert_eq!(ends("Lunch", None), "Lunch");
        let lunch = ends("Lunch", Some(at));
        assert!(lunch.starts_with("Lunch until "), "{lunch}");
        assert_eq!(ends("Lunch until 5", Some(at)), "Lunch until 5");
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
        let on_a_train = Some(Sentence::new("On a train".into(), None, false, now));
        assert_eq!(
            extras(true, "Markus", Some(&p), Some(&sentence), Some(60), now),
            CardExtras {
                sentence: on_a_train.clone(),
                colour: Some(ProfileColour::Teal),
                local_time: Some(local_time("Markus", 60, now)),
            }
        );
        assert_eq!(
            extras(false, "Markus", Some(&p), Some(&sentence), Some(60), now),
            CardExtras::default(),
            "nothing extra without the feature"
        );
        let mut private = p.clone();
        private.utc_offset_minutes = None;
        assert_eq!(
            extras(true, "Markus", Some(&private), None, Some(60), now).local_time,
            None,
            "no clock unless they share their time"
        );
        assert_eq!(
            extras(true, "Markus", None, Some(&sentence), Some(60), now),
            CardExtras {
                sentence: on_a_train,
                ..CardExtras::default()
            },
            "the sentence shows before the profile arrives"
        );
    }

    #[test]
    fn an_end_beside_their_clock_is_yours_when_the_clocks_differ() {
        let now = OffsetDateTime::now_utc();
        let p = profile();
        let lunch = StatusTextDto {
            text: "Lunch".into(),
            clear_at: Some(now + time::Duration::hours(2)),
        };
        let line = |profile: Option<&ProfileDto>, mine| {
            let shown = extras(true, "Markus", profile, Some(&lunch), mine, now);
            shown.sentence.expect("a sentence").line()
        };
        assert!(line(Some(&p), Some(-300)).ends_with(" your time"));
        assert!(!line(Some(&p), Some(60)).contains("your"), "the same clock");
        assert!(!line(Some(&p), None).contains("your"), "your own card");
        assert!(
            !line(None, Some(-300)).contains("your"),
            "no clock beside it"
        );
    }

    #[test]
    fn a_card_keeps_what_it_knows_when_no_answer_comes() {
        let ready = Fetched::Ready(profile());
        let offline = || Err(ClientError::Network("offline".into()));
        let said = |before: &Fetched<ProfileDto>, answer| match answered(before, answer) {
            Fetched::Ready(p) => p.bio,
            Fetched::Failed(why) => why,
            Fetched::Loading => "loading".into(),
        };
        assert_eq!(said(&ready, offline()), "", "as it was");
        assert_eq!(said(&Fetched::Loading, offline()), "offline");
        let mut newer = profile();
        newer.bio = "New".into();
        assert_eq!(said(&ready, Ok(newer)), "New");
        let gone = said(&ready, Err(ClientError::NotFound));
        assert!(gone.contains("no longer"), "{gone}");
    }

    #[test]
    fn the_workspaces_you_share_are_counted() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let count = |n: &[&str]| in_common_count(&Fetched::Ready(names(n)));
        assert_eq!(count(&[]), "No workspaces shared");
        assert_eq!(count(&["Dev"]), "1 workspace shared");
        assert_eq!(count(&["Dev", "Games"]), "2 workspaces shared");
        assert_eq!(in_common_count(&Fetched::Loading), "Checking workspaces…");
        assert_eq!(
            in_common_count(&Fetched::Failed("offline".into())),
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
