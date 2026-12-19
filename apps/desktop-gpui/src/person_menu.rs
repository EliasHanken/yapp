//! The menu for a person (#144): what you can do with someone from a right-click on their
//! row, or from its ⋯ button. Everyone gets Message, Copy username, Block (or Unblock)
//! and, where the server takes reports, Report; the owner, admins and moderators also
//! get the role, remove and ban actions their role allows. The menu only offers what the
//! server would allow: the server still checks.
//!
//! Elsewhere (a message's author, a conversation in the sidebar, a tile in a call) the
//! same menu offers the everyday actions, [`everyday_actions`], plus View profile and
//! Mention; `opening` is the shell's side of it.

mod opening;

pub(crate) use opening::PersonMenuTarget;

use yapp_domain::{Role, UserId};
use yapp_protocol::http::{MemberDto, UserDto};

use crate::icons::Icon;
use crate::members::actions_for;
use crate::ui::menu::{Menu, MenuItem};

/// Something to do with a person, chosen from their menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonAction {
    /// Open their profile card.
    ViewProfile,
    /// Open (or start) a one-to-one conversation with them.
    Message,
    /// Put `@username` in the composer you're writing in.
    Mention,
    /// Put their username on the clipboard.
    CopyUsername,
    Block,
    Unblock,
    /// Tell the workspace's moderators about them.
    Report,
    /// Give them a workspace role.
    SetRole(Role),
    /// Stop them posting for a while (beta slice 5b); asks how long first.
    TimeOut,
    /// Remove them from the workspace.
    Remove,
    /// Remove them and keep them out.
    Ban,
}

/// What `viewer` (with `viewer_role` in the workspace) may do with `member`, in menu
/// order; `blocked` says whether the viewer has them blocked now, `moderation` whether
/// the server has moderators and reports. Your own row offers only Copy username.
pub fn person_actions(
    viewer: UserId,
    viewer_role: Role,
    member: &MemberDto,
    blocked: bool,
    moderation: bool,
) -> Vec<PersonAction> {
    if member.user.id == viewer {
        return vec![PersonAction::CopyUsername];
    }
    let mut actions = vec![
        PersonAction::Message,
        PersonAction::CopyUsername,
        if blocked {
            PersonAction::Unblock
        } else {
            PersonAction::Block
        },
    ];
    if moderation && !member.user.bot {
        actions.push(PersonAction::Report);
    }
    let may = actions_for(viewer, viewer_role, member, moderation);
    actions.extend(may.roles.into_iter().map(PersonAction::SetRole));
    let times_out = moderation
        && !member.user.bot
        && viewer_role.may_on(yapp_domain::Power::TimeOut, Some(member.role));
    actions.extend(times_out.then_some(PersonAction::TimeOut));
    actions.extend(may.remove.then_some(PersonAction::Remove));
    actions.extend(may.ban.then_some(PersonAction::Ban));
    actions
}

/// What `viewer` may do with `user` from their name or picture outside the members
/// panel, in menu order: View profile, Message, Mention (where there's a composer to
/// put it in, `can_mention`), Copy username, then Block or Unblock (`blocked` says
/// which). Your own name offers View profile and Copy username. The moderation actions
/// stay in the members panel, which knows each person's role.
pub fn everyday_actions(
    viewer: UserId,
    user: &UserDto,
    blocked: bool,
    can_mention: bool,
) -> Vec<PersonAction> {
    if user.id == viewer {
        return vec![PersonAction::ViewProfile, PersonAction::CopyUsername];
    }
    let mut actions = vec![PersonAction::ViewProfile, PersonAction::Message];
    if can_mention {
        actions.push(PersonAction::Mention);
    }
    actions.push(PersonAction::CopyUsername);
    actions.push(match blocked {
        true => PersonAction::Unblock,
        false => PersonAction::Block,
    });
    actions
}

/// What a profile card's More button offers for `user`: the everyday actions the card has
/// no button of its own for (it already shows their profile and Message).
pub fn card_more_actions(
    viewer: UserId,
    user: &UserDto,
    blocked: bool,
    can_mention: bool,
) -> Vec<PersonAction> {
    everyday_actions(viewer, user, blocked, can_mention)
        .into_iter()
        .filter(|a| !matches!(a, PersonAction::ViewProfile | PersonAction::Message))
        .collect()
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

/// The menu for `user` with `actions`: everyday actions first, then a separator before
/// the moderation ones. Blocking, removing and banning are in the danger colour, and
/// each asks first when chosen.
pub fn person_menu(user: &UserDto, actions: &[PersonAction]) -> Menu<PersonAction> {
    let name = crate::blocking::shown_name(user).to_owned();
    let mut menu = Menu::new("person-menu", name);
    let mut moderating = false;
    for &action in actions {
        let is_moderation = matches!(
            action,
            PersonAction::SetRole(_)
                | PersonAction::TimeOut
                | PersonAction::Remove
                | PersonAction::Ban
        );
        if is_moderation && !moderating {
            menu = menu.separator();
            moderating = true;
        }
        menu = menu.item(item(action, user));
    }
    menu
}

fn item(action: PersonAction, user: &UserDto) -> MenuItem<PersonAction> {
    let (glyph, label) = match action {
        PersonAction::ViewProfile => (Icon::Profile, "View profile"),
        PersonAction::Message => (Icon::Message, "Message"),
        PersonAction::Mention => (Icon::AtSign, "Mention"),
        PersonAction::CopyUsername => (Icon::Copy, "Copy username"),
        PersonAction::Block => (Icon::Block, "Block"),
        PersonAction::Unblock => (Icon::Unblock, "Unblock"),
        PersonAction::Report => (Icon::Report, "Report…"),
        PersonAction::SetRole(Role::Admin) => (Icon::MakeAdmin, "Make admin"),
        PersonAction::SetRole(Role::Moderator) => (Icon::MakeAdmin, "Make moderator"),
        PersonAction::SetRole(_) => (Icon::MakeMember, "Make member"),
        PersonAction::TimeOut => (Icon::Limited, "Time out…"),
        PersonAction::Remove => (Icon::RemovePerson, "Remove from the workspace"),
        PersonAction::Ban => (Icon::Ban, "Ban"),
    };
    let item = MenuItem::new(action, label).icon(glyph);
    match action {
        PersonAction::CopyUsername => item.detail(format!("@{}", user.username)),
        PersonAction::Block | PersonAction::Remove | PersonAction::Ban => item.danger(),
        _ => item,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Context, IntoElement, Render, TestAppContext, VisualTestContext, Window};

    use super::*;
    use crate::a11y_tree;
    use crate::theme::Theme;
    use crate::ui::menu::{self, MenuEvent, MenuState};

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
        }
    }

    #[test]
    fn a_member_can_message_copy_block_and_report_someone_else_but_not_moderate() {
        let actions = person_actions(
            UserId::new(),
            Role::Member,
            &member(Role::Member),
            false,
            true,
        );
        assert_eq!(
            actions,
            [
                PersonAction::Message,
                PersonAction::CopyUsername,
                PersonAction::Block,
                PersonAction::Report
            ]
        );
        let older = person_actions(
            UserId::new(),
            Role::Member,
            &member(Role::Member),
            false,
            false,
        );
        assert!(
            !older.contains(&PersonAction::Report),
            "a server without reports"
        );
    }

    #[test]
    fn someone_you_blocked_offers_unblock_instead() {
        let actions = person_actions(
            UserId::new(),
            Role::Member,
            &member(Role::Member),
            true,
            true,
        );
        assert!(actions.contains(&PersonAction::Unblock));
        assert!(!actions.contains(&PersonAction::Block));
    }

    #[test]
    fn the_owner_also_gets_the_role_remove_and_ban() {
        let actions = person_actions(
            UserId::new(),
            Role::Owner,
            &member(Role::Member),
            false,
            true,
        );
        assert_eq!(
            &actions[4..],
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
            Role::Owner,
            &member(Role::Admin),
            false,
            true,
        );
        assert!(admin.contains(&PersonAction::SetRole(Role::Member)));
    }

    #[test]
    fn a_moderator_can_time_out_members_but_not_admins_and_only_on_a_server_that_has_it() {
        let me = UserId::new();
        let times_out = |role, on, moderation| {
            person_actions(me, role, &member(on), false, moderation)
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
        let on_member = person_actions(me, Role::Admin, &member(Role::Member), false, true);
        assert_eq!(
            &on_member[4..],
            [
                PersonAction::TimeOut,
                PersonAction::Remove,
                PersonAction::Ban
            ]
        );
        for role in [Role::Admin, Role::Owner] {
            assert_eq!(
                person_actions(me, Role::Admin, &member(role), false, true).len(),
                4
            );
        }
    }

    #[test]
    fn a_name_in_a_message_offers_the_everyday_actions_and_no_moderation() {
        let markus = member(Role::Member).user;
        assert_eq!(
            everyday_actions(UserId::new(), &markus, false, true),
            [
                PersonAction::ViewProfile,
                PersonAction::Message,
                PersonAction::Mention,
                PersonAction::CopyUsername,
                PersonAction::Block,
            ]
        );
    }

    #[test]
    fn mention_is_left_out_where_there_is_no_composer_and_unblock_replaces_block() {
        let markus = member(Role::Member).user;
        let actions = everyday_actions(UserId::new(), &markus, true, false);
        assert!(!actions.contains(&PersonAction::Mention));
        assert!(actions.contains(&PersonAction::Unblock));
        assert!(!actions.contains(&PersonAction::Block));
    }

    #[test]
    fn a_cards_more_button_offers_what_the_card_has_no_button_for() {
        let markus = member(Role::Member).user;
        assert_eq!(
            card_more_actions(UserId::new(), &markus, false, true),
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
            everyday_actions(me.id, &me, false, true),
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
    fn your_own_row_offers_only_copy_username() {
        let mut myself = member(Role::Owner);
        let me = myself.user.id;
        myself.role = Role::Owner;
        assert_eq!(
            person_actions(me, Role::Owner, &myself, false, true),
            [PersonAction::CopyUsername]
        );
    }

    type Heard = Rc<RefCell<Vec<MenuEvent<PersonAction>>>>;

    struct Person {
        keys: MenuState,
        heard: Heard,
    }

    impl Render for Person {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            let markus = member(Role::Member);
            let actions = person_actions(UserId::new(), Role::Owner, &markus, false, true);
            let heard = self.heard.clone();
            person_menu(&markus.user, &actions).build(
                &self.keys,
                |this: &mut Self| &mut this.keys,
                move |_, event, _, _| heard.borrow_mut().push(event),
                &t,
                cx,
            )
        }
    }

    fn open(cx: &mut TestAppContext) -> (&mut VisualTestContext, Heard) {
        cx.update(menu::bind_keys);
        let heard = Heard::default();
        let log = heard.clone();
        let (view, cx) = cx.add_window_view(move |_, cx| Person {
            keys: MenuState::new(cx),
            heard: log,
        });
        cx.update(|window, cx| view.update(cx, |v, cx| v.keys.opened(window, cx)));
        cx.run_until_parked();
        (cx, heard)
    }

    #[gpui::test]
    fn the_menu_is_named_for_the_person_and_lists_each_action(cx: &mut TestAppContext) {
        let (cx, _) = open(cx);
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
        let (cx, heard) = open(cx);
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
}
