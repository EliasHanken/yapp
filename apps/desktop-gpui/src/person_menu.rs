//! The menu for a person (#144): what you can do with someone from a right-click on their
//! row, or from its ⋯ button. Everyone gets Message, View profile, Copy username, the
//! friend actions that fit where you stand with them (on a server with friends: Add
//! friend, Cancel friend request, Accept or Decline, or Remove friend), Block (or
//! Unblock) and, where the server takes reports, Report; the owner, admins and moderators
//! also get the role, remove and ban actions their role allows. The menu only offers what
//! the server would allow: the server still checks.
//!
//! Elsewhere (a message's author, a conversation in the sidebar, a tile in a call) the
//! same menu offers the everyday actions, [`everyday_actions`], plus Mention; `opening` is
//! the shell's side of it, `by_keyboard` how the keys open it. From a message's author it
//! has the moderation ones too (`moderating`). For someone in a workspace's voice room it
//! also has what you may do with them there (`crate::voice_host`), and in any call how
//! loud they are for you (`crate::person_volume`).

mod by_keyboard;
mod moderating;
mod opening;

pub(crate) use opening::{MenuPlace, PersonMenuTarget};

use gpui::SharedString;
use yapp_client_core::call::{PersonVolume, ShareVolume};
use yapp_client_core::friends::FriendState;
use yapp_client_core::waves::Wave;
use yapp_domain::{ChannelId, Role, Standing, UserId};
use yapp_protocol::http::{MemberDto, UserDto};

use crate::aside::AsideAction;
use crate::friends::{FriendAction, wave_word};
use crate::icons::Icon;
use crate::listen_together;
use crate::only_sound;
use crate::person_volume;
use crate::pop_out::place_menu;
use crate::running::actions_for;
use crate::share_volume;
use crate::stage::{Again, TileAction, item as tile_item};
use crate::ui::menu::{Menu, MenuItem};
use crate::voice_host::{self, RoomFor, VoiceAction};

/// Pin a conversation, a person's or a group's, or let it go again.
pub(crate) fn pin_words(pin: bool) -> (Icon, &'static str) {
    match pin {
        true => (Icon::Pin, "Pin conversation"),
        false => (Icon::Unpin, "Unpin conversation"),
    }
}

/// Something to do with a person, chosen from their menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonAction {
    /// Pin your conversation with them near the top of your messages, or (`false`) no longer
    /// (`your_place.rs`).
    Pin(bool),
    /// Open their profile card.
    ViewProfile,
    /// Open (or start) a one-to-one conversation with them.
    Message,
    /// Ring them, for when it matters: offered wherever you could from your messages with
    /// them ([`crate::calls::offers_call`]).
    Call,
    /// Ring them again in your call, which they aren't in: only them.
    RingAgain(Again),
    /// Join them in the voice room they're in.
    Join(ChannelId),
    /// Wave at a friend, or back (`friends/up_for.rs`).
    Wave(Wave),
    /// Talk aside to them in your call, or no longer (`aside.rs`).
    Aside(AsideAction),
    /// Put `@username` in the composer you're writing in.
    Mention,
    /// Put their username on the clipboard.
    CopyUsername,
    /// Their name stands in a text that has a menu too (`docs/person.rs`): open that.
    TheText,
    /// Add them as a friend, or answer, take back or end a request or friendship.
    Friend(FriendAction),
    Block,
    Unblock,
    /// Stop hearing, or hear again, the sounds they play in your call. Only for you.
    MuteSounds,
    UnmuteSounds,
    /// Tell the workspace's moderators about them.
    Report,
    /// Give them a workspace role.
    SetRole(Role),
    /// Choose which of the workspace's own roles they have.
    Roles,
    /// Stop them posting for a while (beta slice 5b); asks how long first.
    TimeOut,
    /// Keep them out of the channel their menu was opened in; asks how long first.
    KeepOut,
    /// End what keeps them out of that channel.
    LetBackIn,
    /// Change how long, and why, they're kept out of it.
    KeepOutFor,
    /// Remove them from the workspace.
    Remove,
    /// Remove them and keep them out.
    Ban,
    /// How loud they are for you: as the menu shows it, and as chosen on its slider.
    Volume(PersonVolume),
    /// Mute them for yourself only, or (`false`) hear them again.
    MuteForMe(bool),
    /// Hear the sound they share without a picture, or (`false`) no longer (`listen_together.rs`).
    Listen(bool),
    /// Share another program's sound in place of yours, or stop sharing it.
    AnotherSound,
    StopSound,
    /// How loud the sound of their share is for you, likewise on a slider of its own.
    ShareVolume(ShareVolume),
    /// Have the sound of every share get quieter while people talk, or (`false`) not.
    QuieterShares(bool),
    /// Move, disconnect or mute them in the voice room they're in.
    Voice(VoiceAction),
    /// What a tile offers, whatever is on it: their camera larger, or back.
    Tile(TileAction),
    /// Their tile of your call into a small window over other apps, or back.
    PopOut,
    PutBack,
    GoToTile,
}

/// How else than by writing you can talk to someone now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Talk {
    pub call: bool,
    /// The voice room they're in, if you may join them there.
    pub join: Option<ChannelId>,
    /// Where you two stand with waves, if you may wave at them now.
    pub wave: Option<Wave>,
}

impl Talk {
    /// Message, and what else there is.
    fn actions(self) -> impl Iterator<Item = PersonAction> {
        let call = self.call.then_some(PersonAction::Call);
        let join = self.join.map(PersonAction::Join);
        let wave = self.wave.map(PersonAction::Wave);
        [Some(PersonAction::Message), wave, call, join]
            .into_iter()
            .flatten()
    }
}

/// The friend actions for someone you stand with as `friend` (`None` where friends
/// aren't offered for them), in menu order.
fn friend_actions(friend: Option<FriendState>) -> impl Iterator<Item = PersonAction> {
    friend
        .map(FriendAction::offered)
        .unwrap_or_default()
        .into_iter()
        .map(PersonAction::Friend)
}

/// What `viewer` (who has `standing` in the workspace) may do with `member`, in menu
/// order; `blocked` says whether the viewer has them blocked now, `moderation` whether
/// the server has moderators and reports, `friend` where you stand with them (`None`
/// where friends aren't offered), `talk` how you can talk to them. Your own row offers
/// View profile and Copy username.
pub fn person_actions(
    viewer: UserId,
    standing: Standing,
    member: &MemberDto,
    blocked: bool,
    moderation: bool,
    friend: Option<FriendState>,
    talk: Talk,
) -> Vec<PersonAction> {
    if member.user.id == viewer {
        return vec![PersonAction::ViewProfile, PersonAction::CopyUsername];
    }
    let mut actions: Vec<_> = talk.actions().collect();
    actions.push(PersonAction::ViewProfile);
    actions.push(PersonAction::CopyUsername);
    actions.extend(friend_actions(friend));
    actions.push(if blocked {
        PersonAction::Unblock
    } else {
        PersonAction::Block
    });
    if moderation && !member.user.bot {
        actions.push(PersonAction::Report);
    }
    actions.extend(moderation_actions(viewer, standing, member, moderation));
    actions
}

/// The role, time-out, remove and ban actions `viewer` (who has `standing` there) may use
/// on `member`, in menu order; none on yourself or a bot.
pub fn moderation_actions(
    viewer: UserId,
    standing: Standing,
    member: &MemberDto,
    moderation: bool,
) -> Vec<PersonAction> {
    let mut actions = Vec::new();
    let may = actions_for(viewer, standing, member, moderation);
    actions.extend(may.roles.into_iter().map(PersonAction::SetRole));
    let times_out = moderation
        && !member.user.bot
        && standing.may_on(yapp_domain::Power::TimeOut, Some(member.stands_at()));
    actions.extend(times_out.then_some(PersonAction::TimeOut));
    actions.extend(may.remove.then_some(PersonAction::Remove));
    actions.extend(may.ban.then_some(PersonAction::Ban));
    actions
}

/// What `viewer` may do with `user` from their name or picture outside the People
/// page, in menu order: how you can talk to them (Message, and what `talk` adds), View profile,
/// Mention (where there's a composer to put it in, `can_mention`), Copy username, the friend actions for where you stand
/// (`friend`, `None` where friends aren't offered), then Block or Unblock (`blocked`
/// says which). Your own name offers View profile and Copy username.
pub fn everyday_actions(
    viewer: UserId,
    user: &UserDto,
    blocked: bool,
    can_mention: bool,
    friend: Option<FriendState>,
    talk: Talk,
) -> Vec<PersonAction> {
    if user.id == viewer {
        return vec![PersonAction::ViewProfile, PersonAction::CopyUsername];
    }
    let mut actions: Vec<_> = talk.actions().collect();
    actions.push(PersonAction::ViewProfile);
    if can_mention {
        actions.push(PersonAction::Mention);
    }
    actions.push(PersonAction::CopyUsername);
    actions.extend(friend_actions(friend));
    actions.push(match blocked {
        true => PersonAction::Unblock,
        false => PersonAction::Block,
    });
    actions
}

/// `actions` over their name in a text, whose own menu is a step from there.
pub fn with_text(mut actions: Vec<PersonAction>) -> Vec<PersonAction> {
    let copy = |a: &PersonAction| *a == PersonAction::CopyUsername;
    let at = actions.iter().position(copy).map_or(0, |at| at + 1);
    actions.insert(at, PersonAction::TheText);
    actions
}

/// What a profile card's More button offers for `user`: the everyday actions the card has
/// no button of its own for (it already shows their profile, Message, Call, Join and the one
/// friend action it shows for where you stand, [`FriendAction::on_card`]).
pub fn card_more_actions(
    viewer: UserId,
    user: &UserDto,
    blocked: bool,
    can_mention: bool,
    friend: Option<FriendState>,
) -> Vec<PersonAction> {
    let on_card = friend
        .and_then(FriendAction::on_card)
        .map(PersonAction::Friend);
    everyday_actions(viewer, user, blocked, can_mention, friend, Talk::default())
        .into_iter()
        .filter(|a| !matches!(a, PersonAction::ViewProfile | PersonAction::Message))
        .filter(|a| Some(*a) != on_card)
        .collect()
}

/// `actions` with talking aside to them, after the other ways to talk to them.
pub fn with_aside(mut actions: Vec<PersonAction>, aside: AsideAction) -> Vec<PersonAction> {
    let other = |a: &PersonAction| group(*a) != Group::Talking;
    let at = actions.iter().position(other).unwrap_or(actions.len());
    actions.insert(at, PersonAction::Aside(aside));
    actions
}

/// `actions` with Roles… before what else you may do about them there.
pub fn with_roles(mut actions: Vec<PersonAction>) -> Vec<PersonAction> {
    let first = |a: &PersonAction| group(*a) == Group::Moderation;
    let at = actions.iter().position(first).unwrap_or(actions.len());
    actions.insert(at, PersonAction::Roles);
    actions
}

/// `actions` with those about the open channel, before Remove and Ban: keeping them out of
/// it, or letting them back in if they're `kept_out` now.
pub fn with_channel(mut actions: Vec<PersonAction>, kept_out: bool) -> Vec<PersonAction> {
    let these: &[PersonAction] = match kept_out {
        true => &[PersonAction::LetBackIn, PersonAction::KeepOutFor],
        false => &[PersonAction::KeepOut],
    };
    let graver = |a: &PersonAction| matches!(a, PersonAction::Remove | PersonAction::Ban);
    let at = actions.iter().position(graver).unwrap_or(actions.len());
    actions.splice(at..at, these.iter().copied());
    actions
}

/// What to type into a composer to mention `username` with the caret after `before`:
/// `@username` and a space, with a space in front unless the caret is at the start or
/// after a space already.
pub fn mention_text(before: &str, username: &str) -> String {
    match before.chars().next_back() {
        Some(c) if !c.is_whitespace() => format!(" @{username} "),
        _ => format!("@{username} "),
    }
}

/// The places a person's menu names.
#[derive(Default)]
pub struct Places<'a> {
    /// The channel Keep out and Let back are about.
    pub here: Option<&'a str>,
    /// What Join says: "Join Lounge".
    pub join: SharedString,
    /// Where Move to can take them.
    pub rooms: Vec<RoomFor>,
}

/// The menu for `user` with `actions`: talking to them first, then the everyday ones, how you hear them,
/// what you may do with them in voice and the moderation ones, with a line between.
/// Blocking, removing and banning are in the danger colour, and each asks first when
/// chosen. The `places` some of them are about are named in their words.
pub fn person_menu(
    user: &UserDto,
    actions: &[PersonAction],
    places: &Places<'_>,
) -> Menu<PersonAction> {
    let name = crate::blocking::shown_name(user).to_owned();
    let mut menu = Menu::new("person-menu", name);
    let mut last = None;
    for &action in actions {
        let group = group(action);
        if last.is_some_and(|last| last != group) {
            menu = menu.separator();
        }
        last = Some(group);
        menu = match action {
            PersonAction::Volume(volume) => menu.slider(person_volume::slider(volume)),
            PersonAction::ShareVolume(volume) => {
                menu.slider(share_volume::slider(volume, PersonAction::ShareVolume))
            }
            _ => menu.item(item(action, user, places)),
        };
    }
    menu
}

/// The menu's groups; a line goes between two.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    /// Their row among your messages.
    Row,
    Talking,
    Everyday,
    /// Only for you: how you hear them.
    Hearing,
    /// Only for you: where their tile of your call is.
    Tile,
    /// For everyone: what a host does.
    Voice,
    Moderation,
}

fn group(action: PersonAction) -> Group {
    match action {
        PersonAction::Pin(_) => Group::Row,
        PersonAction::Listen(_)
        | PersonAction::AnotherSound
        | PersonAction::StopSound
        | PersonAction::Volume(_)
        | PersonAction::MuteForMe(_)
        | PersonAction::ShareVolume(_)
        | PersonAction::QuieterShares(_)
        | PersonAction::MuteSounds
        | PersonAction::UnmuteSounds => Group::Hearing,
        PersonAction::Message
        | PersonAction::Call
        | PersonAction::RingAgain(_)
        | PersonAction::Join(_)
        | PersonAction::Wave(_)
        | PersonAction::Aside(_) => Group::Talking,
        PersonAction::Voice(_) => Group::Voice,
        PersonAction::Tile(_)
        | PersonAction::PopOut
        | PersonAction::PutBack
        | PersonAction::GoToTile => Group::Tile,
        PersonAction::SetRole(_)
        | PersonAction::Roles
        | PersonAction::TimeOut
        | PersonAction::KeepOut
        | PersonAction::LetBackIn
        | PersonAction::KeepOutFor
        | PersonAction::Remove
        | PersonAction::Ban => Group::Moderation,
        _ => Group::Everyday,
    }
}

fn item(action: PersonAction, user: &UserDto, places: &Places<'_>) -> MenuItem<PersonAction> {
    let (glyph, label) = match action {
        PersonAction::Pin(pin) => pin_words(pin),
        PersonAction::ViewProfile => (Icon::Profile, "View profile"),
        PersonAction::Message => (Icon::Message, "Message"),
        PersonAction::Call => (Icon::Call, "Call"),
        PersonAction::Wave(wave) => (Icon::Emoji, wave_word(wave)),
        PersonAction::Tile(tile) => return tile_item(tile, PersonAction::Tile),
        PersonAction::PopOut => (Icon::OpenExternally, "Pop out"),
        PersonAction::PutBack => place_menu::PUT_BACK,
        PersonAction::GoToTile => place_menu::GO_TO,
        PersonAction::Join(_) => {
            return MenuItem::new(action, places.join.clone()).icon(Icon::Voice);
        }
        PersonAction::RingAgain(again) => {
            let label = format!("Ring {} again", crate::blocking::shown_name(user));
            let item = MenuItem::new(action, label).icon(Icon::Call);
            return match again.when() {
                Some(when) => item.enabled(false).hint(when),
                None => item,
            };
        }
        PersonAction::Aside(aside) => {
            let label = crate::aside::words::action_label(aside, crate::blocking::shown_name(user));
            let item = MenuItem::new(action, label).icon(Icon::TalkAside);
            // As many as there can be are chosen already.
            return match aside {
                AsideAction::Full => item.enabled(false).hint("Four at most"),
                _ => item,
            };
        }
        PersonAction::Mention => (Icon::AtSign, "Mention"),
        PersonAction::CopyUsername => (Icon::Copy, "Copy username"),
        PersonAction::TheText => (Icon::File, "Text…"),
        PersonAction::Friend(friend) => (friend.icon(), friend.label()),
        PersonAction::Block => (Icon::Block, "Block"),
        PersonAction::Unblock => (Icon::Unblock, "Unblock"),
        PersonAction::MuteSounds => (Icon::Silent, "Mute their sounds"),
        PersonAction::UnmuteSounds => (Icon::Voice, "Unmute their sounds"),
        PersonAction::Report => (Icon::Report, "Report…"),
        PersonAction::SetRole(Role::Admin) => (Icon::MakeAdmin, "Make admin"),
        PersonAction::SetRole(Role::Moderator) => (Icon::MakeAdmin, "Make moderator"),
        PersonAction::SetRole(_) => (Icon::MakeMember, "Make member"),
        PersonAction::Roles => (Icon::Account, "Roles…"),
        PersonAction::TimeOut => (Icon::Limited, "Time out…"),
        PersonAction::KeepOut => {
            let label = format!("Keep out of {}…", places.here.unwrap_or("this channel"));
            return MenuItem::new(action, label).icon(Icon::Ban);
        }
        PersonAction::LetBackIn => {
            let label = format!("Let back into {}", places.here.unwrap_or("this channel"));
            return MenuItem::new(action, label).icon(Icon::Unblock);
        }
        PersonAction::KeepOutFor => (Icon::Limited, "Change how long…"),
        PersonAction::Remove => (Icon::RemovePerson, "Remove from the workspace"),
        PersonAction::Ban => (Icon::Ban, "Ban"),
        PersonAction::Listen(true) => {
            let item = MenuItem::new(action, listen_together::LISTEN).icon(Icon::Sounds);
            let item = item.detail(listen_together::SHOWS_SHORT);
            return item.shortcut(crate::keys::LISTEN.shown());
        }
        PersonAction::Listen(false) => {
            let item = MenuItem::new(action, listen_together::STOP).icon(Icon::Silent);
            return item.shortcut(crate::keys::LISTEN.shown());
        }
        PersonAction::AnotherSound => (Icon::Sounds, only_sound::ANOTHER),
        PersonAction::StopSound => (Icon::StopSharing, only_sound::STOP),
        // These are sliders, not items ([`person_menu`]): their rows' words, if ever.
        PersonAction::Volume(_) => (Icon::Voice, "Volume"),
        PersonAction::ShareVolume(_) => (Icon::Voice, "Their share's sound"),
        PersonAction::MuteForMe(mute) => return person_volume::mute_item(mute),
        PersonAction::QuieterShares(on) => return share_volume::quieter_item(on, action),
        PersonAction::Voice(action) => {
            return voice_host::item(action, crate::blocking::shown_name(user), &places.rooms);
        }
    };
    let item = MenuItem::new(action, label).icon(glyph);
    match action {
        PersonAction::CopyUsername => item.detail(format!("@{}", user.username)),
        PersonAction::Block
        | PersonAction::Remove
        | PersonAction::Ban
        | PersonAction::StopSound => item.danger(),
        PersonAction::Friend(friend) if friend.is_danger() => item.danger(),
        _ => item,
    }
}

#[cfg(test)]
pub(crate) mod shell_tests;
#[cfg(test)]
mod talking_tests;

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Context, IntoElement, Render, TestAppContext, VisualTestContext, Window};

    use super::*;
    use crate::a11y_tree;
    use crate::theme::Theme;
    use crate::ui::menu::{MenuEvent, MenuState};

    fn member(role: Role) -> MemberDto {
        MemberDto {
            user: UserDto {
                id: UserId::new(),
                username: "markus".into(),
                display_name: "Markus".into(),
                avatar: None,
                bot: false,
            },
            role,
            roles: Vec::new(),
            level: None,
            given_by_you: Vec::new(),
        }
    }

    #[test]
    fn a_member_can_message_copy_block_and_report_someone_else_but_not_moderate() {
        let actions = person_actions(
            UserId::new(),
            Standing::before_roles(Role::Member),
            &member(Role::Member),
            false,
            true,
            None,
            Talk::default(),
        );
        assert_eq!(
            actions,
            [
                PersonAction::Message,
                PersonAction::ViewProfile,
                PersonAction::CopyUsername,
                PersonAction::Block,
                PersonAction::Report
            ]
        );
        let older = person_actions(
            UserId::new(),
            Standing::before_roles(Role::Member),
            &member(Role::Member),
            false,
            false,
            None,
            Talk::default(),
        );
        assert!(
            !older.contains(&PersonAction::Report),
            "a server without reports"
        );
    }

    #[test]
    fn roles_come_before_what_else_you_may_do_about_someone() {
        let of = |mine| {
            let standing = Standing::before_roles(mine);
            with_roles(person_actions(
                UserId::new(),
                standing,
                &member(Role::Member),
                false,
                true,
                None,
                Talk::default(),
            ))
        };
        let admins = of(Role::Admin);
        let at = |a| admins.iter().position(|x| *x == a).unwrap();
        assert!(at(PersonAction::Report) < at(PersonAction::Roles));
        assert!(at(PersonAction::Roles) < at(PersonAction::TimeOut));
        assert_eq!(of(Role::Member).last(), Some(&PersonAction::Roles));
    }

    #[test]
    fn someone_kept_out_is_let_back_in_instead() {
        use PersonAction::*;
        let menu = |kept_out| with_channel(vec![TimeOut, Remove, Ban], kept_out);
        assert_eq!(menu(false), [TimeOut, KeepOut, Remove, Ban]);
        assert_eq!(menu(true), [TimeOut, LetBackIn, KeepOutFor, Remove, Ban]);
        assert_eq!(with_channel(vec![Message], false), [Message, KeepOut]);
    }

    #[test]
    fn someone_you_blocked_offers_unblock_instead() {
        let actions = person_actions(
            UserId::new(),
            Standing::before_roles(Role::Member),
            &member(Role::Member),
            true,
            true,
            None,
            Talk::default(),
        );
        assert!(actions.contains(&PersonAction::Unblock));
        assert!(!actions.contains(&PersonAction::Block));
    }

    #[test]
    fn the_owner_also_gets_the_role_remove_and_ban() {
        let actions = person_actions(
            UserId::new(),
            Standing::before_roles(Role::Owner),
            &member(Role::Member),
            false,
            true,
            None,
            Talk::default(),
        );
        assert_eq!(
            &actions[5..],
            [
                PersonAction::SetRole(Role::Admin),
                PersonAction::SetRole(Role::Moderator),
                PersonAction::TimeOut,
                PersonAction::Remove,
                PersonAction::Ban
            ]
        );
        let admin = person_actions(
            UserId::new(),
            Standing::before_roles(Role::Owner),
            &member(Role::Admin),
            false,
            true,
            None,
            Talk::default(),
        );
        assert!(admin.contains(&PersonAction::SetRole(Role::Member)));
    }

    #[test]
    fn a_moderator_can_time_out_members_but_not_admins_and_only_on_a_server_that_has_it() {
        let me = UserId::new();
        let times_out = |role, on, moderation| {
            person_actions(
                me,
                Standing::before_roles(role),
                &member(on),
                false,
                moderation,
                None,
                Talk::default(),
            )
            .contains(&PersonAction::TimeOut)
        };
        assert!(times_out(Role::Moderator, Role::Member, true));
        assert!(!times_out(Role::Moderator, Role::Admin, true));
        assert!(!times_out(Role::Moderator, Role::Moderator, true));
        assert!(!times_out(Role::Member, Role::Member, true));
        assert!(!times_out(Role::Owner, Role::Member, false));
    }

    #[test]
    fn an_admin_can_remove_and_ban_members_but_not_other_admins_or_the_owner() {
        let me = UserId::new();
        let on_member = person_actions(
            me,
            Standing::before_roles(Role::Admin),
            &member(Role::Member),
            false,
            true,
            None,
            Talk::default(),
        );
        assert_eq!(
            &on_member[5..],
            [
                PersonAction::TimeOut,
                PersonAction::Remove,
                PersonAction::Ban
            ]
        );
        for role in [Role::Admin, Role::Owner] {
            assert_eq!(
                person_actions(
                    me,
                    Standing::before_roles(Role::Admin),
                    &member(role),
                    false,
                    true,
                    None,
                    Talk::default()
                )
                .len(),
                5
            );
        }
    }

    #[test]
    fn a_name_in_a_message_offers_the_everyday_actions_and_no_moderation() {
        let markus = member(Role::Member).user;
        assert_eq!(
            everyday_actions(UserId::new(), &markus, false, true, None, Talk::default()),
            [
                PersonAction::Message,
                PersonAction::ViewProfile,
                PersonAction::Mention,
                PersonAction::CopyUsername,
                PersonAction::Block,
            ]
        );
    }

    #[test]
    fn talking_to_them_comes_first_with_what_works_now() {
        use PersonAction::{Block, Call, CopyUsername, Join, Mention, Message, ViewProfile};
        let markus = member(Role::Member);
        let (me, room) = (UserId::new(), ChannelId::new());
        let everyday = |talk| everyday_actions(me, &markus.user, false, true, None, talk);
        let person = [ViewProfile, Mention, CopyUsername, Block];
        for (call, join, first) in [
            (false, None, vec![Message]),
            (true, None, vec![Message, Call]),
            (true, Some(room), vec![Message, Call, Join(room)]),
            (false, Some(room), vec![Message, Join(room)]),
        ] {
            let all = everyday(Talk {
                call,
                join,
                wave: None,
            });
            assert_eq!(all, [&first[..], &person[..]].concat());
            // The card has all of those itself.
            let more = card_more_actions(me, &markus.user, false, true, None);
            assert_eq!(more, person[1..]);
        }
        let own = everyday_actions(
            markus.user.id,
            &markus.user,
            false,
            true,
            None,
            Talk {
                call: true,
                join: Some(room),
                wave: None,
            },
        );
        assert_eq!(own, [ViewProfile, CopyUsername]);
        let standing = Standing::before_roles(Role::Member);
        let call = Talk {
            call: true,
            join: None,
            wave: None,
        };
        let people = person_actions(me, standing, &markus, false, false, None, call);
        assert_eq!(people, [Message, Call, ViewProfile, CopyUsername, Block]);
    }

    #[test]
    fn mention_is_left_out_where_there_is_no_composer_and_unblock_replaces_block() {
        let markus = member(Role::Member).user;
        let actions = everyday_actions(UserId::new(), &markus, true, false, None, Talk::default());
        assert!(!actions.contains(&PersonAction::Mention));
        assert!(actions.contains(&PersonAction::Unblock));
        assert!(!actions.contains(&PersonAction::Block));
    }

    #[test]
    fn a_cards_more_button_offers_what_the_card_has_no_button_for() {
        let markus = member(Role::Member).user;
        assert_eq!(
            card_more_actions(UserId::new(), &markus, false, true, None),
            [
                PersonAction::Mention,
                PersonAction::CopyUsername,
                PersonAction::Block,
            ]
        );
    }

    #[test]
    fn your_own_name_offers_your_profile_and_copy_username() {
        let me = member(Role::Member).user;
        assert_eq!(
            everyday_actions(me.id, &me, false, true, None, Talk::default()),
            [PersonAction::ViewProfile, PersonAction::CopyUsername]
        );
    }

    #[test]
    fn a_mention_is_spaced_from_the_word_before_it() {
        assert_eq!(mention_text("", "markus"), "@markus ");
        assert_eq!(mention_text("thanks ", "markus"), "@markus ");
        assert_eq!(mention_text("thanks", "markus"), " @markus ");
        assert_eq!(mention_text("line\n", "markus"), "@markus ");
    }

    #[test]
    fn your_own_row_offers_your_profile_and_copy_username() {
        let mut myself = member(Role::Owner);
        let me = myself.user.id;
        myself.role = Role::Owner;
        assert_eq!(
            person_actions(
                me,
                Standing::before_roles(Role::Owner),
                &myself,
                false,
                true,
                None,
                Talk::default()
            ),
            [PersonAction::ViewProfile, PersonAction::CopyUsername]
        );
    }

    /// The friend items a menu shows for `state`, by label.
    fn friend_labels(actions: &[PersonAction]) -> Vec<&'static str> {
        actions
            .iter()
            .filter_map(|a| match a {
                PersonAction::Friend(f) => Some(f.label()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn each_friend_state_gives_its_own_menu_items() {
        let markus = member(Role::Member).user;
        let me = UserId::new();
        let asked = FriendState::Asked(yapp_domain::FriendRequestId::new());
        for (state, want) in [
            (FriendState::None, vec!["Add friend"]),
            (asked, vec!["Cancel friend request"]),
            (
                FriendState::AsksYou,
                vec!["Accept friend request", "Decline friend request"],
            ),
            (FriendState::Friends, vec!["Remove friend"]),
        ] {
            let everyday = everyday_actions(me, &markus, false, true, Some(state), Talk::default());
            assert_eq!(friend_labels(&everyday), want, "{state:?}");
            let panel = person_actions(
                me,
                Standing::before_roles(Role::Member),
                &member(Role::Member),
                false,
                true,
                Some(state),
                Talk::default(),
            );
            assert_eq!(friend_labels(&panel), want, "{state:?} on the People page");
        }
        // Before Block, after Copy username.
        assert_eq!(
            everyday_actions(
                me,
                &markus,
                false,
                false,
                Some(FriendState::None),
                Talk::default()
            ),
            [
                PersonAction::Message,
                PersonAction::ViewProfile,
                PersonAction::CopyUsername,
                PersonAction::Friend(FriendAction::Add),
                PersonAction::Block,
            ]
        );
    }

    #[test]
    fn without_friends_offered_the_menu_has_none_of_them() {
        let markus = member(Role::Member).user;
        let me = UserId::new();
        assert!(
            friend_labels(&everyday_actions(
                me,
                &markus,
                false,
                true,
                None,
                Talk::default()
            ))
            .is_empty()
        );
        let panel = person_actions(
            me,
            Standing::before_roles(Role::Member),
            &member(Role::Member),
            false,
            true,
            None,
            Talk::default(),
        );
        assert!(friend_labels(&panel).is_empty());
        // Your own name never offers them.
        assert!(
            friend_labels(&everyday_actions(
                markus.id,
                &markus,
                false,
                true,
                Some(FriendState::None),
                Talk::default()
            ))
            .is_empty()
        );
    }

    #[test]
    fn a_card_s_more_leaves_out_the_friend_action_the_card_shows() {
        let markus = member(Role::Member).user;
        let me = UserId::new();
        let more = |state| card_more_actions(me, &markus, false, true, Some(state));
        assert!(
            friend_labels(&more(FriendState::None)).is_empty(),
            "Add is on the card"
        );
        assert_eq!(
            friend_labels(&more(FriendState::AsksYou)),
            ["Decline friend request"],
            "Accept is on the card"
        );
        assert_eq!(
            friend_labels(&more(FriendState::Friends)),
            ["Remove friend"]
        );
    }

    type Heard = Rc<RefCell<Vec<MenuEvent<PersonAction>>>>;

    struct Person {
        keys: MenuState,
        heard: Heard,
        friend: Option<FriendState>,
    }

    impl Render for Person {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            let markus = member(Role::Member);
            let actions = person_actions(
                UserId::new(),
                Standing::before_roles(Role::Owner),
                &markus,
                false,
                true,
                self.friend,
                Talk::default(),
            );
            let heard = self.heard.clone();
            person_menu(&markus.user, &actions, &Places::default()).build(
                &self.keys,
                |this: &mut Self| &mut this.keys,
                move |_, event, _, _| heard.borrow_mut().push(event),
                &t,
                cx,
            )
        }
    }

    fn open(
        cx: &mut TestAppContext,
        friend: Option<FriendState>,
    ) -> (&mut VisualTestContext, Heard) {
        cx.update(crate::keys::bind_keys);
        let heard = Heard::default();
        let log = heard.clone();
        let (view, cx) = cx.add_window_view(move |_, cx| Person {
            keys: MenuState::new(cx),
            heard: log,
            friend,
        });
        cx.update(|window, cx| view.update(cx, |v, cx| v.keys.opened(window, cx)));
        cx.run_until_parked();
        (cx, heard)
    }

    #[gpui::test]
    fn the_menu_is_named_for_the_person_and_lists_each_action(cx: &mut TestAppContext) {
        let (cx, _) = open(cx, None);
        let tree = a11y_tree::tree(cx);
        assert_eq!(tree.one("Menu").label.as_deref(), Some("Markus"));
        let items: Vec<_> = tree
            .with_role("MenuItem")
            .iter()
            .filter_map(|i| i.label.clone())
            .collect();
        assert_eq!(
            items,
            [
                "Message",
                "View profile",
                "Copy username",
                "Block",
                "Report…",
                "Make admin",
                "Make moderator",
                "Time out…",
                "Remove from the workspace",
                "Ban"
            ]
        );
    }

    #[gpui::test]
    fn the_arrows_and_enter_pick_an_action_and_escape_closes(cx: &mut TestAppContext) {
        let (cx, heard) = open(cx, None);
        cx.simulate_keystrokes("down enter end enter escape");
        assert_eq!(
            *heard.borrow(),
            [
                MenuEvent::Chose(PersonAction::Message),
                MenuEvent::Chose(PersonAction::Ban),
                MenuEvent::Dismissed,
            ]
        );
    }

    #[gpui::test]
    fn a_friend_s_menu_offers_remove_friend_and_choosing_it_says_so(cx: &mut TestAppContext) {
        let (cx, heard) = open(cx, Some(FriendState::Friends));
        let tree = a11y_tree::tree(cx);
        let items: Vec<_> = tree
            .with_role("MenuItem")
            .iter()
            .filter_map(|i| i.label.clone())
            .collect();
        assert_eq!(
            &items[..5],
            [
                "Message",
                "View profile",
                "Copy username",
                "Remove friend",
                "Block"
            ]
        );
        // Message, View profile, Copy username, Remove friend.
        cx.simulate_keystrokes("down down down down enter");
        assert_eq!(
            *heard.borrow(),
            [MenuEvent::Chose(PersonAction::Friend(FriendAction::Remove))]
        );
    }

    #[gpui::test]
    fn someone_who_asks_you_gets_accept_and_decline(cx: &mut TestAppContext) {
        let (cx, _) = open(cx, Some(FriendState::AsksYou));
        let tree = a11y_tree::tree(cx);
        tree.labelled("Accept friend request");
        tree.labelled("Decline friend request");
        assert!(
            !tree
                .nodes
                .iter()
                .any(|n| n.label.as_deref() == Some("Add friend")),
            "one state at a time"
        );
    }
}
