//! The menu for a channel (docs/design/right-click.md, slice 1): right-click a text or
//! voice channel in the sidebar or the open channel's name in the header, or press the
//! Menu key or ⇧F10 on its sidebar row. Which rows it has, for whom, is plain data
//! ([`channel_actions`], [`choice_actions`]), so the tests check them without drawing;
//! [`channel_menu`] draws them with the menu kit, and `opening` does what's chosen.
//!
//! Rows follow the design's order: open or go first, then the everyday actions, then
//! copy and settings, then what can't be undone, in red, after a line. Only what you may
//! do is listed. Mute, Notify about and Move have a submenu. A server without `mute.timed.v1`
//! offers Mute as plain on and off.
//!
//! A group conversation has a menu too, with fewer rows ([`group`]).
//!
//! Deleting a channel isn't offered: the server has no way to delete one yet. A temporary
//! room ends instead, for its maker and moderators.

pub(crate) mod group;
#[cfg(test)]
mod group_tests;
pub(crate) mod opening;
#[cfg(test)]
mod shell_tests;

use std::time::Duration;

use time::PrimitiveDateTime;
use yapp_domain::{ChannelKind, ChannelMedium, Power, SectionId, Standing};

use crate::channel_sections::Arrange;
use crate::icons::Icon;
use crate::keys;
use crate::person_menu::{KEEP_HERE, KEEP_NO_LONGER};
use crate::rooms::RoomPowers;
use crate::ui::menu::{Menu, MenuItem};

const WIDTH: f32 = 240.0;

/// How long a mute lasts, from the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MuteFor {
    Hour,
    EightHours,
    Day,
    /// Until I turn it back on.
    Unmuted,
}

impl MuteFor {
    pub(crate) const ALL: [MuteFor; 4] = [
        MuteFor::Hour,
        MuteFor::EightHours,
        MuteFor::Day,
        MuteFor::Unmuted,
    ];

    /// How long it lasts; `None` until unmuted.
    pub(crate) fn duration(self) -> Option<Duration> {
        let hours = |h: u64| Some(Duration::from_secs(h * 60 * 60));
        match self {
            MuteFor::Hour => hours(1),
            MuteFor::EightHours => hours(8),
            MuteFor::Day => hours(24),
            MuteFor::Unmuted => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            MuteFor::Hour => "For 1 hour",
            MuteFor::EightHours => "For 8 hours",
            MuteFor::Day => "For a day",
            MuteFor::Unmuted => "Until I turn it back on",
        }
    }

    /// How a toast says it: "Muted #general for 1 hour".
    pub(crate) fn said(self) -> &'static str {
        match self {
            MuteFor::Hour => " for 1 hour",
            MuteFor::EightHours => " for 8 hours",
            MuteFor::Day => " for a day",
            MuteFor::Unmuted => "",
        }
    }
}

/// What you hear about from a channel. You're always told of mentions, and never of
/// every message: "All messages" and "Nothing" need a level kept by the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Notify {
    /// Mentions, and the sidebar counts what's unread.
    WithCount,
    /// Mentions, without the count: what muting does.
    Mentions,
}

impl Notify {
    /// What's in force in a channel you `muted` or didn't.
    pub(crate) fn of(muted: bool) -> Notify {
        match muted {
            true => Notify::Mentions,
            false => Notify::WithCount,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Notify::WithCount => "Mentions and unread count",
            Notify::Mentions => "Mentions only",
        }
    }
}

/// A row's submenu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    /// How long to mute for.
    MuteFor,
    /// Mentions with the unread count, or alone.
    NotifyAbout,
    /// Up, down, or to another section.
    Move,
}

/// Something to do with a channel, chosen from its menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChannelAction {
    /// A group's face in the rail keeps its spot, or (`false`) no longer.
    KeepHere(bool),
    MarkRead,
    /// Join its call (or move your call here, or take your seat to this device).
    JoinVoice,
    /// The same, with your microphone off.
    JoinMuted,
    LeaveVoice,
    /// A bell on a voice room: be told when someone comes while it's empty, or not.
    RoomBell,
    /// Mute: the choice of how long, or at once where the server only mutes on and off.
    Mute,
    MuteFor(MuteFor),
    Unmute,
    NotifyAbout,
    Notify(Notify),
    /// Make an invite with this channel picked, or add people to a private one.
    InvitePeople,
    CopyLink,
    Edit,
    /// Choose a bot's panel to have beside its chat.
    AddPanel,
    /// Who is kept out of it, for those who may let them back in.
    KeptOut,
    /// Leave a private channel (asks first).
    Leave,
    /// End a temporary room for everyone (asks first).
    EndRoom,
    /// Where to move it in the list (those who manage channels).
    Move,
    MoveUp,
    MoveDown,
    /// To this section, or to none.
    MoveTo(Option<SectionId>),
    /// To a section still to be named.
    MoveToNew,
}

/// Where you are with a voice channel's call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Seat {
    /// In this call, on this device.
    Here,
    /// In this call on another device.
    OtherDevice,
    /// In another call.
    OtherCall,
    /// In no call.
    None,
}

/// What the menu needs to know about a channel and you.
#[derive(Debug, Clone)]
pub(crate) struct ChannelFacts {
    pub name: String,
    pub kind: ChannelKind,
    pub medium: ChannelMedium,
    /// Where you stand in its workspace.
    pub standing: Standing,
    pub unread: u32,
    pub muted: bool,
    /// When the mute ends by itself, as you'd read it ("today 17:00").
    pub muted_until: Option<String>,
    /// The server mutes for a while (`mute.timed.v1`).
    pub timed_mute: bool,
    /// Where you are with its call (voice channels).
    pub seat: Seat,
    /// You may join its call.
    pub may_join: bool,
    /// You have a bell on it (voice channels).
    pub bell: bool,
    /// The server is at an address a `yapp://` link can name.
    pub linkable: bool,
    /// What you may do with it as a temporary room, if it is one.
    pub room: Option<RoomPowers>,
    /// You may set its slow mode, on a server that has it.
    pub slows: bool,
    /// You may add a bot's panel to it.
    pub panels: bool,
    /// You may see who is kept out of it (`crate::keeping_out`).
    pub kept_out: bool,
    /// Where you may move it in the list, if you may.
    pub arrange: Option<Arrange>,
}

impl ChannelFacts {
    fn voice(&self) -> bool {
        self.medium == ChannelMedium::Voice
    }
}

/// The menu's rows, in order.
pub(crate) fn channel_actions(f: &ChannelFacts) -> Vec<ChannelAction> {
    use ChannelAction::*;
    let mut rows = Vec::new();
    if f.voice() {
        match f.seat {
            Seat::Here => rows.push(LeaveVoice),
            _ if !f.may_join => {}
            _ => rows.extend([JoinVoice, JoinMuted]),
        }
        rows.push(RoomBell);
    } else {
        if f.unread > 0 {
            rows.push(MarkRead);
        }
        rows.push(if f.muted { Unmute } else { Mute });
        rows.push(NotifyAbout);
    }
    // Those who invite people make invites; anyone in a private channel may add people to it.
    // An invite outlives a room, so an open room has none of its own.
    let invites = f.standing.may(Power::ManageInvites) && f.room.is_none();
    if invites || f.kind == ChannelKind::Private {
        rows.push(InvitePeople);
    }
    if f.linkable {
        rows.push(CopyLink);
    }
    // Those who only set its slow mode find just that there. On a room the row says Rename,
    // so it's for those who may.
    let edits = f.standing.may(Power::ManageChannels) || f.slows;
    if f.room.map_or(edits, |r| r.rename) {
        rows.push(Edit);
    }
    if f.panels {
        rows.push(AddPanel);
    }
    if f.kept_out {
        rows.push(KeptOut);
    }
    if f.arrange.is_some() {
        rows.push(Move);
    }
    if f.kind == ChannelKind::Private {
        rows.push(Leave);
    }
    if f.room.is_some_and(|r| r.end) {
        rows.push(EndRoom);
    }
    rows
}

/// The rows of `choice`, in order.
pub(crate) fn choice_actions(choice: Choice, f: &ChannelFacts) -> Vec<ChannelAction> {
    match choice {
        Choice::MuteFor => MuteFor::ALL
            .into_iter()
            .map(ChannelAction::MuteFor)
            .collect(),
        Choice::NotifyAbout => vec![
            ChannelAction::Notify(Notify::WithCount),
            ChannelAction::Notify(Notify::Mentions),
        ],
        Choice::Move => move_actions(f.arrange.as_ref()),
    }
}

/// The ways to move a channel, by what `arrange` says is there.
fn move_actions(arrange: Option<&Arrange>) -> Vec<ChannelAction> {
    use ChannelAction::*;
    let mut rows = Vec::new();
    if let Some(a) = arrange {
        rows.extend(a.up.then_some(MoveUp));
        rows.extend(a.down.then_some(MoveDown));
        if !a.sections.is_empty() {
            rows.push(MoveTo(None));
        }
        rows.extend(a.sections.iter().map(|(id, _)| MoveTo(Some(*id))));
        rows.push(MoveToNew);
    }
    rows
}

/// The submenu a row has, if it has one rather than doing something.
pub(crate) fn opens(action: ChannelAction, f: &ChannelFacts) -> Option<Choice> {
    match action {
        ChannelAction::Mute if f.timed_mute => Some(Choice::MuteFor),
        ChannelAction::NotifyAbout => Some(Choice::NotifyAbout),
        ChannelAction::Move => Some(Choice::Move),
        _ => None,
    }
}

/// The design's groups, in order; a line goes between two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Open,
    Everyday,
    /// Copy and settings share one group: two short groups of one row each would be
    /// more lines than rows.
    CopyAndSettings,
    Danger,
}

fn group(action: ChannelAction) -> Group {
    use ChannelAction::*;
    match action {
        KeepHere(_) | MarkRead | JoinVoice | JoinMuted | LeaveVoice => Group::Open,
        Mute | MuteFor(_) | Unmute | NotifyAbout | Notify(_) | InvitePeople => Group::Everyday,
        RoomBell | MoveUp | MoveDown => Group::Everyday,
        CopyLink | Edit | AddPanel | KeptOut | Move | MoveTo(_) | MoveToNew => {
            Group::CopyAndSettings
        }
        Leave | EndRoom => Group::Danger,
    }
}

/// The menu for the channel `f`; `now` is the wall clock, for when a mute for a while would
/// end.
pub(crate) fn channel_menu(f: &ChannelFacts, now: PrimitiveDateTime) -> Menu<ChannelAction> {
    let menu = Menu::new("channel-menu", f.name.clone());
    with_rows(menu, channel_actions(f), f, now)
}

/// The submenu `choice`.
fn choice_menu(choice: Choice, f: &ChannelFacts, now: PrimitiveDateTime) -> Menu<ChannelAction> {
    let (id, name) = match choice {
        Choice::MuteFor => ("mute-for", format!("Mute {}", f.name)),
        Choice::NotifyAbout => ("notify-about", format!("Notify about {}", f.name)),
        Choice::Move => ("move-channel", format!("Move {}", f.name)),
    };
    with_rows(Menu::new(id, name), choice_actions(choice, f), f, now)
}

/// Mute for `how_long`, with when that would end.
fn mute_for_row(how_long: MuteFor, now: PrimitiveDateTime) -> MenuItem<ChannelAction> {
    let row = MenuItem::new(ChannelAction::MuteFor(how_long), how_long.label());
    let row = row.icon(Icon::Pending);
    match how_long.duration() {
        Some(d) => {
            let ends = now + time::Duration::seconds(d.as_secs() as i64);
            row.detail(format!("Until {}", yapp_domain::when::describe(ends, now)))
        }
        None => row,
    }
}

fn keep_row(keep: bool) -> MenuItem<ChannelAction> {
    let (glyph, label) = match keep {
        true => KEEP_HERE,
        false => KEEP_NO_LONGER,
    };
    MenuItem::new(ChannelAction::KeepHere(keep), label).icon(glyph)
}

fn mark_read_row() -> MenuItem<ChannelAction> {
    MenuItem::new(ChannelAction::MarkRead, "Mark as read").icon(Icon::Check)
}

/// Unmute what's muted `until` then, if that ends by itself.
fn unmute_row(until: Option<&str>) -> MenuItem<ChannelAction> {
    let row = MenuItem::new(ChannelAction::Unmute, "Unmute").icon(Icon::Bell);
    match until {
        Some(until) => row.detail(format!("Muted until {until}")),
        None => row,
    }
}

fn with_rows(
    menu: Menu<ChannelAction>,
    rows: Vec<ChannelAction>,
    f: &ChannelFacts,
    now: PrimitiveDateTime,
) -> Menu<ChannelAction> {
    let mut menu = menu.width(WIDTH);
    let mut last: Option<Group> = None;
    for action in rows {
        let g = group(action);
        if last.is_some_and(|l| l != g) {
            menu = menu.separator();
        }
        last = Some(g);
        menu = menu.item(item(action, f, now));
    }
    menu
}

fn item(
    action: ChannelAction,
    f: &ChannelFacts,
    now: PrimitiveDateTime,
) -> MenuItem<ChannelAction> {
    use ChannelAction::*;
    let voice = f.voice();
    let (glyph, label): (Icon, String) = match action {
        KeepHere(keep) => return keep_row(keep),
        MarkRead => return mark_read_row(),
        JoinVoice => (Icon::Call, join_label(f.seat).into()),
        JoinMuted => (Icon::Muted, "Join muted".into()),
        LeaveVoice => (Icon::LeaveVoice, "Leave voice".into()),
        RoomBell => (Icon::Bell, "Tell me when someone's here".into()),
        Mute if f.timed_mute => (Icon::BellOff, "Mute…".into()),
        Mute => (Icon::BellOff, "Mute".into()),
        Unmute => return unmute_row(f.muted_until.as_deref()),
        MuteFor(m) => return mute_for_row(m, now),
        NotifyAbout => (Icon::Bell, "Notify about…".into()),
        Notify(n @ self::Notify::WithCount) => (Icon::Bell, n.label().into()),
        Notify(n @ self::Notify::Mentions) => (Icon::AtSign, n.label().into()),
        InvitePeople => (Icon::Invites, "Invite people".into()),
        CopyLink if voice => (Icon::Link, "Copy link to the call".into()),
        CopyLink => (Icon::Link, "Copy link to the channel".into()),
        Edit if f.room.is_some() => (Icon::Edit, "Rename the room".into()),
        Edit if voice => (Icon::Edit, "Edit voice channel".into()),
        Edit => (Icon::Edit, "Edit channel".into()),
        AddPanel => (Icon::Apps, "Add a panel…".into()),
        KeptOut => (Icon::Ban, "Who's kept out…".into()),
        Leave if f.room.is_some() => (Icon::SignOut, "Leave the room".into()),
        Leave => (Icon::SignOut, "Leave the channel".into()),
        EndRoom => (Icon::Delete, "End the room".into()),
        Move => (Icon::Channel, "Move…".into()),
        MoveUp => (Icon::Fold, "Up".into()),
        MoveDown => (Icon::Unfold, "Down".into()),
        MoveTo(section) => (Icon::Channel, section_label(section, f)),
        MoveToNew => (Icon::Add, "New section".into()),
    };
    let item = MenuItem::new(action, label).icon(glyph);
    let item = match opens(action, f) {
        Some(choice) => item.submenu(choice_menu(choice, f, now)),
        None => item,
    };
    match action {
        RoomBell => item.checked(f.bell).detail("Only you can see this"),
        NotifyAbout => item.detail(self::Notify::of(f.muted).label()),
        Notify(n) => item.checked(n == self::Notify::of(f.muted)),
        Leave | EndRoom => item.danger(),
        MoveUp => item.shortcut(keys::MOVE_UP.shown()),
        MoveDown => item.shortcut(keys::MOVE_DOWN.shown()),
        MoveTo(section) => item.checked(f.arrange.as_ref().is_some_and(|a| a.section == section)),
        _ => item,
    }
}

fn section_label(section: Option<SectionId>, f: &ChannelFacts) -> String {
    let sections = f.arrange.iter().flat_map(|a| &a.sections);
    let named = |id| sections.clone().find(|(s, _)| *s == id);
    match section {
        Some(id) => named(id).map(|(_, name)| name.clone()).unwrap_or_default(),
        None => "In no section".into(),
    }
}

/// What Join says, by where you are: as the call's own Join button does.
fn join_label(seat: Seat) -> &'static str {
    match seat {
        Seat::OtherDevice => "Join here",
        Seat::OtherCall => "Switch to this call",
        Seat::Here | Seat::None => "Join voice",
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Context, IntoElement, Render, TestAppContext, VisualTestContext, Window};
    use time::macros::datetime;

    use super::*;
    use crate::a11y_tree;
    use crate::theme::Theme;
    use crate::ui::menu::{MenuEvent, MenuState};
    use ChannelAction::*;
    use yapp_domain::Role;

    pub(super) const NOW: PrimitiveDateTime = datetime!(2026-12-18 14:10);

    fn text(role: Role, kind: ChannelKind) -> ChannelFacts {
        ChannelFacts {
            name: "#general".into(),
            kind,
            medium: ChannelMedium::Text,
            standing: Standing::before_roles(role),
            unread: 0,
            muted: false,
            muted_until: None,
            timed_mute: true,
            seat: Seat::None,
            may_join: true,
            bell: false,
            linkable: true,
            room: None,
            slows: false,
            panels: false,
            kept_out: false,
            arrange: None,
        }
    }

    fn voice(role: Role, seat: Seat) -> ChannelFacts {
        ChannelFacts {
            name: "Lounge".into(),
            medium: ChannelMedium::Voice,
            seat,
            ..text(role, ChannelKind::Public)
        }
    }

    #[test]
    fn a_member_of_a_public_channel_gets_mute_notify_and_copy_only() {
        let rows = channel_actions(&text(Role::Member, ChannelKind::Public));
        assert_eq!(rows, [Mute, NotifyAbout, CopyLink]);
    }

    #[test]
    fn someone_who_may_arrange_moves_it_up_down_or_to_a_section() {
        let [work, fun] = [SectionId::new(), SectionId::new()];
        let mut f = text(Role::Admin, ChannelKind::Public);
        assert!(!channel_actions(&f).contains(&Move), "no sections there");
        f.arrange = Some(Arrange {
            sections: vec![(work, "Work".into()), (fun, "Fun".into())],
            section: Some(work),
            up: false,
            down: true,
        });
        assert_eq!(channel_actions(&f).last(), Some(&Move));
        assert_eq!(opens(Move, &f), Some(Choice::Move));
        assert_eq!(
            choice_actions(Choice::Move, &f),
            [
                MoveDown,
                MoveTo(None),
                MoveTo(Some(work)),
                MoveTo(Some(fun)),
                MoveToNew
            ]
        );
        f.arrange.as_mut().unwrap().sections.clear();
        assert_eq!(choice_actions(Choice::Move, &f), [MoveDown, MoveToNew]);
    }

    #[test]
    fn mark_as_read_comes_first_and_only_with_unread_messages() {
        let f = ChannelFacts {
            unread: 3,
            ..text(Role::Member, ChannelKind::Public)
        };
        assert_eq!(channel_actions(&f)[0], MarkRead);
        assert!(!channel_actions(&text(Role::Member, ChannelKind::Public)).contains(&MarkRead));
    }

    #[test]
    fn an_admin_also_invites_and_edits_and_an_owner_the_same() {
        for role in [Role::Admin, Role::Owner] {
            assert_eq!(
                channel_actions(&text(role, ChannelKind::Public)),
                [Mute, NotifyAbout, InvitePeople, CopyLink, Edit],
                "{role:?}"
            );
        }
    }

    #[test]
    fn someone_who_only_sets_the_slow_mode_edits_a_channel_but_not_a_room() {
        let slows = |f| ChannelFacts { slows: true, ..f };
        let moderator = text(Role::Moderator, ChannelKind::Public);
        assert_eq!(
            channel_actions(&slows(moderator)),
            [Mute, NotifyAbout, CopyLink, Edit]
        );
        let lounge = voice(Role::Moderator, Seat::Here);
        assert_eq!(
            channel_actions(&slows(lounge.clone())),
            [LeaveVoice, RoomBell, CopyLink, Edit]
        );
        let room = ChannelFacts {
            room: Some(RoomPowers::of(false, lounge.standing)),
            ..slows(lounge)
        };
        assert_eq!(
            channel_actions(&room),
            [LeaveVoice, RoomBell, CopyLink, EndRoom],
            "Rename the room would be a promise it can't keep"
        );
    }

    #[test]
    fn anyone_in_a_private_channel_may_add_people_and_leave_last() {
        let rows = channel_actions(&text(Role::Member, ChannelKind::Private));
        assert_eq!(rows, [Mute, NotifyAbout, InvitePeople, CopyLink, Leave]);
        let admin = channel_actions(&text(Role::Admin, ChannelKind::Private));
        assert_eq!(admin.last(), Some(&Leave), "the danger row is always last");
    }

    #[test]
    fn those_who_may_see_who_is_kept_out() {
        let f = ChannelFacts {
            kept_out: true,
            ..text(Role::Moderator, ChannelKind::Public)
        };
        assert_eq!(channel_actions(&f), [Mute, NotifyAbout, CopyLink, KeptOut]);
    }

    #[test]
    fn a_room_is_renamed_and_ended_by_those_who_may() {
        let room = |role, kind, mine| ChannelFacts {
            kind,
            room: Some(RoomPowers::of(mine, Standing::before_roles(role))),
            ..voice(role, Seat::Here)
        };
        let rows = |role, kind, mine| channel_actions(&room(role, kind, mine));
        let public = ChannelKind::Public;
        assert_eq!(
            rows(Role::Member, public, true),
            [LeaveVoice, RoomBell, CopyLink, Edit, EndRoom]
        );
        assert_eq!(
            rows(Role::Member, public, false),
            [LeaveVoice, RoomBell, CopyLink]
        );
        assert_eq!(
            rows(Role::Moderator, public, false),
            [LeaveVoice, RoomBell, CopyLink, EndRoom]
        );
        assert_eq!(
            rows(Role::Admin, public, false),
            [LeaveVoice, RoomBell, CopyLink, Edit, EndRoom],
            "no invite of its own: it would outlive the room"
        );
        assert_eq!(
            rows(Role::Member, ChannelKind::Private, true),
            [
                LeaveVoice,
                RoomBell,
                InvitePeople,
                CopyLink,
                Edit,
                Leave,
                EndRoom
            ]
        );
    }

    #[test]
    fn a_muted_channel_offers_unmute_and_says_until_when() {
        let f = ChannelFacts {
            muted: true,
            muted_until: Some("today 17:00".into()),
            ..text(Role::Member, ChannelKind::Public)
        };
        assert_eq!(channel_actions(&f)[0], Unmute);
        assert_eq!(opens(Unmute, &f), None, "unmuting is one step");
    }

    #[test]
    fn mute_opens_how_long_only_where_the_server_mutes_for_a_while() {
        let timed = text(Role::Member, ChannelKind::Public);
        assert_eq!(opens(Mute, &timed), Some(Choice::MuteFor));
        assert_eq!(
            choice_actions(Choice::MuteFor, &timed),
            [
                MuteFor(super::MuteFor::Hour),
                MuteFor(super::MuteFor::EightHours),
                MuteFor(super::MuteFor::Day),
                MuteFor(super::MuteFor::Unmuted)
            ]
        );
        let older = ChannelFacts {
            timed_mute: false,
            ..timed
        };
        assert_eq!(
            opens(Mute, &older),
            None,
            "an older server: on and off only"
        );
        assert_eq!(channel_actions(&older)[0], Mute);
    }

    #[test]
    fn notify_about_offers_mentions_with_the_count_or_alone() {
        let f = text(Role::Member, ChannelKind::Public);
        assert_eq!(opens(NotifyAbout, &f), Some(Choice::NotifyAbout));
        assert_eq!(
            choice_actions(Choice::NotifyAbout, &f),
            [
                Notify(super::Notify::WithCount),
                Notify(super::Notify::Mentions)
            ]
        );
    }

    #[test]
    fn a_voice_channel_offers_join_and_join_muted_then_its_link() {
        let rows = channel_actions(&voice(Role::Member, Seat::None));
        assert_eq!(rows, [JoinVoice, JoinMuted, RoomBell, CopyLink]);
        let admin = channel_actions(&voice(Role::Admin, Seat::None));
        assert_eq!(
            admin,
            [JoinVoice, JoinMuted, RoomBell, InvitePeople, CopyLink, Edit]
        );
    }

    #[test]
    fn a_voice_channel_only_others_may_join_offers_neither_but_lets_you_leave() {
        let closed = |seat| ChannelFacts {
            may_join: false,
            ..voice(Role::Member, seat)
        };
        assert_eq!(channel_actions(&closed(Seat::None)), [RoomBell, CopyLink]);
        assert_eq!(
            channel_actions(&closed(Seat::Here)),
            [LeaveVoice, RoomBell, CopyLink]
        );
    }

    #[test]
    fn in_the_call_here_a_voice_channel_offers_leave_instead() {
        let rows = channel_actions(&voice(Role::Member, Seat::Here));
        assert_eq!(rows, [LeaveVoice, RoomBell, CopyLink]);
        assert_eq!(join_label(Seat::OtherDevice), "Join here");
        assert_eq!(join_label(Seat::OtherCall), "Switch to this call");
        assert_eq!(join_label(Seat::None), "Join voice");
    }

    #[test]
    fn without_a_link_the_app_can_open_copy_link_is_left_out() {
        let f = ChannelFacts {
            linkable: false,
            ..text(Role::Member, ChannelKind::Public)
        };
        assert!(!channel_actions(&f).contains(&CopyLink));
    }

    pub(super) type Heard = Rc<RefCell<Vec<MenuEvent<ChannelAction>>>>;

    struct Shown {
        keys: MenuState,
        menu: Box<dyn Fn() -> Menu<ChannelAction>>,
        heard: Heard,
    }

    impl Render for Shown {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            let heard = self.heard.clone();
            (self.menu)().build(
                &self.keys,
                |this: &mut Self| &mut this.keys,
                move |_, event, _, _| heard.borrow_mut().push(event),
                &t,
                cx,
            )
        }
    }

    fn shown(cx: &mut TestAppContext, facts: ChannelFacts) -> (&mut VisualTestContext, Heard) {
        shown_menu(cx, move || channel_menu(&facts, NOW))
    }

    /// `menu`, open, and what it hears.
    pub(super) fn shown_menu(
        cx: &mut TestAppContext,
        menu: impl Fn() -> Menu<ChannelAction> + 'static,
    ) -> (&mut VisualTestContext, Heard) {
        cx.update(crate::keys::bind_keys);
        let heard = Heard::default();
        let log = heard.clone();
        let (view, cx) = cx.add_window_view(move |_, cx| Shown {
            keys: MenuState::new(cx),
            menu: Box::new(menu),
            heard: log,
        });
        cx.update(|window, cx| view.update(cx, |v, cx| v.keys.opened(window, cx)));
        cx.run_until_parked();
        (cx, heard)
    }

    pub(super) fn items(cx: &mut VisualTestContext) -> Vec<String> {
        a11y_tree::tree(cx)
            .nodes
            .iter()
            .filter(|n| n.role == "MenuItem" || n.role == "MenuItemRadio")
            .filter_map(|n| n.label.clone())
            .collect()
    }

    pub(super) fn items_in(menu: &str, cx: &mut VisualTestContext) -> Vec<String> {
        let tree = a11y_tree::tree(cx);
        let items = tree.children_of(tree.labelled(menu)).into_iter();
        items.filter_map(|item| item.label.clone()).collect()
    }

    #[gpui::test]
    fn the_menu_is_named_for_the_channel_and_says_each_row(cx: &mut TestAppContext) {
        let f = ChannelFacts {
            unread: 2,
            ..text(Role::Admin, ChannelKind::Private)
        };
        let (cx, heard) = shown(cx, f);
        assert_eq!(
            a11y_tree::tree(cx).one("Menu").label.as_deref(),
            Some("#general")
        );
        assert_eq!(
            items(cx),
            [
                "Mark as read",
                "Mute…",
                "Notify about…",
                "Invite people",
                "Copy link to the channel",
                "Edit channel",
                "Leave the channel"
            ]
        );
        cx.simulate_keystrokes("end enter escape");
        assert_eq!(
            *heard.borrow(),
            [MenuEvent::Chose(Leave), MenuEvent::Dismissed]
        );
    }

    #[gpui::test]
    fn mute_has_a_submenu_of_how_long(cx: &mut TestAppContext) {
        let (cx, _) = shown(cx, text(Role::Member, ChannelKind::Public));
        cx.simulate_keystrokes("down right");
        assert_eq!(
            items_in("Mute #general", cx),
            [
                "For 1 hour",
                "For 8 hours",
                "For a day",
                "Until I turn it back on"
            ]
        );
    }

    /// Only mentions ever notify in a channel, so nothing may promise "All messages".
    #[gpui::test]
    fn notify_about_promises_only_what_happens(cx: &mut TestAppContext) {
        let f = text(Role::Member, ChannelKind::Public);
        let (cx, _) = shown(cx, f);
        cx.simulate_keystrokes("down down right");
        assert_eq!(
            items_in("Notify about #general", cx),
            ["Mentions and unread count", "Mentions only"]
        );
    }

    #[gpui::test]
    fn a_voice_channels_menu_names_the_call(cx: &mut TestAppContext) {
        let (cx, _) = shown(cx, voice(Role::Owner, Seat::OtherCall));
        assert_eq!(
            items(cx),
            [
                "Switch to this call",
                "Join muted",
                "Tell me when someone's here",
                "Invite people",
                "Copy link to the call",
                "Edit voice channel"
            ]
        );
    }
}
