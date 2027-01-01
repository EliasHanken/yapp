//! What a message row offers, decided without GPUI: which hover tools it shows on its
//! bar and which wait under More (which a right-click opens too), their shortcuts, which row the keys act on, and where
//! a hairline separates one group of messages from the next.

use crate::file_menu::FileAction;
use crate::icons::Icon;
use crate::keys;
use crate::reminders::menu::RemindAction;

/// Which hover actions a message row offers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowActions {
    pub react: bool,
    pub reply: bool,
    pub save: bool,
    pub pin: bool,
    /// Reply in a thread under it (ADR-0015).
    pub thread: bool,
    pub edit: bool,
    pub delete: bool,
    /// It has link cards you may take off, for everyone.
    pub only_links: bool,
    /// It has words to copy.
    pub copy: bool,
    /// It can be forwarded (`forward.v1`).
    pub forward: bool,
    /// Tell the moderators about it (someone else's, on a server that takes reports).
    pub report: bool,
    /// You can be reminded of it (`reminders.v1`).
    pub remind: bool,
    /// Mark unread from it (in a channel's own list, on a server that can).
    pub mark_unread: bool,
    /// It has a `yapp://` link to copy.
    pub link: bool,
}

impl RowActions {
    pub fn any(&self) -> bool {
        !tools(self, false, false).is_empty() || !more(self).is_empty()
    }
}

/// One tool on a row's bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    React,
    Reply,
    Thread,
    /// Save, or Unsave when it's saved.
    Save {
        saved: bool,
    },
    /// Pin, or Unpin when it's pinned.
    Pin {
        pinned: bool,
    },
}

impl Tool {
    /// Its icon and its name.
    pub fn look(self) -> (Icon, &'static str) {
        match self {
            Tool::React => (Icon::React, "React"),
            Tool::Reply => (Icon::Reply, "Reply"),
            Tool::Thread => (Icon::Thread, "Open the thread"),
            Tool::Save { saved: false } => (Icon::Save, "Save"),
            Tool::Save { saved: true } => (Icon::Saved, "Unsave"),
            Tool::Pin { pinned: false } => (Icon::Pin, "Pin"),
            Tool::Pin { pinned: true } => (Icon::Unpin, "Unpin"),
        }
    }

    /// The message key that presses it.
    pub fn key(self) -> ToolKey {
        match self {
            Tool::React => ToolKey::React,
            Tool::Reply => ToolKey::Reply,
            Tool::Thread => ToolKey::Thread,
            Tool::Save { .. } => ToolKey::Save,
            Tool::Pin { .. } => ToolKey::Pin,
        }
    }

    /// Its key while the message list has the keys, as GPUI writes key bindings.
    pub fn keys(self) -> &'static str {
        self.key().keys()
    }
}

/// A key that presses a tool on the row whose bar is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKey {
    React,
    Reply,
    Thread,
    Save,
    Pin,
}

impl ToolKey {
    #[cfg(test)]
    pub const ALL: [ToolKey; 5] = [
        ToolKey::React,
        ToolKey::Reply,
        ToolKey::Thread,
        ToolKey::Save,
        ToolKey::Pin,
    ];

    /// As GPUI writes key bindings.
    pub fn keys(self) -> &'static str {
        match self {
            ToolKey::React => keys::REACT,
            ToolKey::Reply => keys::REPLY,
            ToolKey::Thread => keys::THREAD,
            ToolKey::Save => keys::SAVE,
            ToolKey::Pin => keys::PIN,
        }
        .shown()
    }
}

/// The tool `key` presses on a row offering `tools`, if it offers one.
pub fn pressed(key: ToolKey, tools: &[Tool]) -> Option<Tool> {
    tools.iter().copied().find(|t| t.key() == key)
}

/// Whether `tool` is drawn on the bar. Not the thread: Reply asks where the answer goes
/// once you're writing it (`reply_place.rs`), and T still opens the thread.
pub fn on_bar(tool: Tool) -> bool {
    tool != Tool::Thread
}

/// What a row's keys may do and its bar shows ([`on_bar`]), in order: react, reply,
/// thread, save, pin.
pub fn tools(can: &RowActions, saved: bool, pinned: bool) -> Vec<Tool> {
    [
        (can.react, Tool::React),
        (can.reply, Tool::Reply),
        (can.thread, Tool::Thread),
        (can.save, Tool::Save { saved }),
        (can.pin, Tool::Pin { pinned }),
    ]
    .into_iter()
    .filter_map(|(on, tool)| on.then_some(tool))
    .collect()
}

/// What waits under a row's More (⋯), which a right-click on the row opens too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MoreAction {
    /// With the file in it that the menu was opened on.
    File(FileAction),
    /// With the link in it that the menu was opened on.
    OpenLink,
    CopyAddress,
    /// Mark unread from here.
    MarkUnread,
    CopyText,
    Forward,
    /// Opens the submenu of when to.
    RemindMe,
    /// Something in that.
    Remind(RemindAction),
    Report,
    /// Copy link to the message.
    CopyLink,
    /// Show only the link: take its cards off.
    OnlyLinks,
    Edit,
    Delete,
}

/// The menu's groups (docs/design/right-click.md): a line goes between two.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoreGroup {
    /// The file's or the link's own rows: first, or last where a key opened the menu.
    Inside,
    Everyday,
    Copy,
    Settings,
    Danger,
}

impl MoreAction {
    pub fn group(self) -> MoreGroup {
        match self {
            MoreAction::File(_) | MoreAction::OpenLink | MoreAction::CopyAddress => {
                MoreGroup::Inside
            }
            MoreAction::MarkUnread
            | MoreAction::Forward
            | MoreAction::RemindMe
            | MoreAction::Remind(_) => MoreGroup::Everyday,
            MoreAction::CopyText | MoreAction::CopyLink => MoreGroup::Copy,
            MoreAction::Edit | MoreAction::OnlyLinks => MoreGroup::Settings,
            MoreAction::Report | MoreAction::Delete => MoreGroup::Danger,
        }
    }
}

/// More's items, in the design's order: everyday, copy, settings, then Report and
/// Delete last.
pub(crate) fn more(can: &RowActions) -> Vec<MoreAction> {
    [
        (can.mark_unread, MoreAction::MarkUnread),
        (can.forward, MoreAction::Forward),
        (can.remind, MoreAction::RemindMe),
        (can.copy, MoreAction::CopyText),
        (can.link, MoreAction::CopyLink),
        (can.edit, MoreAction::Edit),
        (can.only_links, MoreAction::OnlyLinks),
        (can.report, MoreAction::Report),
        (can.delete, MoreAction::Delete),
    ]
    .into_iter()
    .filter_map(|(on, action)| on.then_some(action))
    .collect()
}

/// The row the message keys act on: the one whose bar the pointer is on, else the
/// keyboard's row (#238), else the row under the pointer.
pub fn key_target(
    cursor: Option<i64>,
    hovered_row: Option<i64>,
    over_toolbar: Option<i64>,
) -> Option<i64> {
    over_toolbar.or(cursor).or(hovered_row)
}

/// Whether a group of messages starting here is set off from the one before by a
/// hairline: a new group, not the list's first row, and not right under a day line or
/// the "New messages" line, which already separate it.
pub fn hairline_above(header: bool, first: bool, day_line: bool, new_line: bool) -> bool {
    header && !first && !day_line && !new_line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> RowActions {
        RowActions {
            react: true,
            reply: true,
            save: true,
            pin: true,
            thread: true,
            edit: true,
            delete: true,
            only_links: true,
            copy: true,
            forward: true,
            report: true,
            remind: true,
            mark_unread: true,
            link: true,
        }
    }

    #[test]
    fn the_bar_shows_the_frequent_tools_in_order_with_one_reply() {
        let bar: Vec<_> = (tools(&all(), false, false).into_iter())
            .filter(|t| on_bar(*t))
            .collect();
        assert_eq!(
            bar,
            [
                Tool::React,
                Tool::Reply,
                Tool::Save { saved: false },
                Tool::Pin { pinned: false }
            ]
        );
        let reply_only = RowActions {
            reply: true,
            ..Default::default()
        };
        assert_eq!(tools(&reply_only, true, true), [Tool::Reply]);
        let member = RowActions {
            pin: false,
            ..all()
        };
        assert!(
            !tools(&member, false, false).contains(&Tool::Pin { pinned: false }),
            "a member who may save but not pin"
        );
    }

    #[test]
    fn save_and_pin_say_what_pressing_them_does_now() {
        assert_eq!(Tool::Save { saved: true }.look().1, "Unsave");
        assert_eq!(Tool::Pin { pinned: true }.look().1, "Unpin");
        assert_eq!(Tool::Pin { pinned: false }.look().1, "Pin");
    }

    #[test]
    fn each_tool_has_its_own_key() {
        let keys: Vec<_> = ToolKey::ALL.iter().map(|k| k.keys()).collect();
        let mut unique = keys.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(keys.len(), unique.len(), "{keys:?}");
        for tool in tools(&all(), false, false) {
            assert_eq!(pressed(tool.key(), &[tool]), Some(tool));
        }
    }

    #[test]
    fn a_key_presses_only_a_tool_the_row_offers() {
        let saved = tools(&all(), true, false);
        assert_eq!(
            pressed(ToolKey::Save, &saved),
            Some(Tool::Save { saved: true })
        );
        let reply_only = tools(
            &RowActions {
                reply: true,
                ..Default::default()
            },
            false,
            false,
        );
        assert_eq!(pressed(ToolKey::Reply, &reply_only), Some(Tool::Reply));
        assert_eq!(pressed(ToolKey::Pin, &reply_only), None);
    }

    #[test]
    fn more_follows_the_menu_order_with_delete_last() {
        assert_eq!(
            more(&all()),
            [
                MoreAction::MarkUnread,
                MoreAction::Forward,
                MoreAction::RemindMe,
                MoreAction::CopyText,
                MoreAction::CopyLink,
                MoreAction::Edit,
                MoreAction::OnlyLinks,
                MoreAction::Report,
                MoreAction::Delete
            ]
        );
        let theirs = RowActions {
            copy: true,
            ..Default::default()
        };
        assert_eq!(more(&theirs), [MoreAction::CopyText]);
        let in_a_thread = RowActions {
            mark_unread: false,
            ..all()
        };
        assert!(!more(&in_a_thread).contains(&MoreAction::MarkUnread));
    }

    #[test]
    fn a_line_parts_everyday_copy_settings_and_delete() {
        let lines: Vec<bool> = more(&all())
            .windows(2)
            .map(|w| w[0].group() != w[1].group())
            .collect();
        assert_eq!(
            lines,
            [false, false, true, false, true, false, true, false],
            "everyday, the copies, Edit with the links, then Report with Delete"
        );
    }

    #[test]
    fn a_row_offering_only_a_link_still_has_more() {
        let link_only = RowActions {
            link: true,
            ..Default::default()
        };
        assert!(link_only.any());
        assert_eq!(more(&link_only), [MoreAction::CopyLink]);
    }

    #[test]
    fn a_row_with_nothing_to_offer_shows_no_bar() {
        assert!(!RowActions::default().any());
        let copy_only = RowActions {
            copy: true,
            ..Default::default()
        };
        assert!(copy_only.any());
    }

    #[test]
    fn the_keys_act_on_the_row_whose_bar_is_shown() {
        assert_eq!(key_target(None, None, None), None);
        assert_eq!(key_target(None, Some(3), None), Some(3));
        assert_eq!(
            key_target(None, Some(3), Some(2)),
            Some(2),
            "on row 2's bar, over row 3"
        );
        // #238: the keyboard's row wins over the one the pointer merely rests on.
        assert_eq!(key_target(Some(5), Some(3), None), Some(5));
        assert_eq!(
            key_target(Some(5), Some(3), Some(2)),
            Some(2),
            "but not over a bar the pointer is on"
        );
    }

    #[test]
    fn a_hairline_sets_off_a_new_group_unless_a_line_already_does() {
        assert!(hairline_above(true, false, false, false));
        assert!(!hairline_above(false, false, false, false), "same group");
        assert!(!hairline_above(true, true, false, false), "the first row");
        assert!(
            !hairline_above(true, false, true, false),
            "under a day line"
        );
        assert!(
            !hairline_above(true, false, false, true),
            "under New messages"
        );
    }
}
