//! What you may do to a message: edit your own sent messages; delete your own, or any in
//! a workspace channel you own or administer; pin in a conversation, or in a workspace
//! channel you own or administer. The server enforces the same rules.

use yapp_client_core::cache::{DeliveryState, MessageView};
use yapp_domain::{Role, UserId};

/// Is row `row`'s toolbar shown: while the pointer is on the row (`hovered_row`) or on
/// the toolbar itself (`over_toolbar`, which reaches above the row), or while its delete
/// waits for a second click (`confirming`)? Only a shown toolbar is drawn, so a hidden one
/// never blocks the pointer. See docs/design/hover.md.
pub fn toolbar_shown(
    row: i64,
    hovered_row: Option<i64>,
    over_toolbar: Option<i64>,
    confirming: Option<i64>,
) -> bool {
    [hovered_row, over_toolbar, confirming].contains(&Some(row))
}

/// May `me` edit `row`?
pub fn can_edit(row: &MessageView, me: UserId) -> bool {
    row.author.id == me && is_on_server(row)
}

/// Sent, so the server knows it (pending and failed rows aren't there yet).
fn is_on_server(row: &MessageView) -> bool {
    row.state == DeliveryState::Sent && row.id.is_some()
}

/// May `me` delete `row`? `moderator_role` is your role in the channel's workspace, or
/// `None` in a conversation.
pub fn can_delete(row: &MessageView, me: UserId, moderator_role: Option<Role>) -> bool {
    is_on_server(row)
        && (row.author.id == me || moderator_role.is_some_and(|r| r.manages_channels()))
}

/// The message Up in an empty composer edits: your newest editable one among `rows`
/// (oldest first).
pub fn last_editable(rows: &[MessageView], me: UserId) -> Option<&MessageView> {
    rows.iter().rev().find(|r| can_edit(r, me))
}

/// May you pin in the open channel? `moderator_role` as for [`can_delete`].
pub fn may_pin(moderator_role: Option<Role>) -> bool {
    moderator_role.is_none_or(|r| r.manages_channels())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_toolbar_shows_while_its_row_needs_it() {
        let (row, other) = (7, 8);
        assert!(!toolbar_shown(row, None, None, None), "not drawn otherwise");
        assert!(
            toolbar_shown(row, Some(row), None, None),
            "the pointer is on the row"
        );
        assert!(
            !toolbar_shown(row, Some(other), None, None),
            "on another row"
        );
        assert!(
            toolbar_shown(row, None, Some(row), None),
            "on the toolbar, above the row"
        );
        assert!(
            !toolbar_shown(row, None, Some(other), None),
            "another row's toolbar"
        );
        assert!(toolbar_shown(row, None, None, Some(row)), "a delete waits");
        assert!(!toolbar_shown(row, None, None, Some(other)));
    }

    #[test]
    fn owners_and_admins_pin_in_channels_and_anyone_in_a_conversation() {
        assert!(may_pin(None), "a conversation");
        assert!(may_pin(Some(Role::Owner)));
        assert!(may_pin(Some(Role::Admin)));
        assert!(!may_pin(Some(Role::Member)));
    }

    use yapp_domain::MessageId;
    use yapp_protocol::http::UserDto;

    fn row(author: UserId, state: DeliveryState, body: &str) -> MessageView {
        MessageView {
            components: Vec::new(),
            local_id: 1,
            id: matches!(state, DeliveryState::Sent).then(MessageId::new),
            seq: None,
            author: UserDto {
                id: author,
                username: "u".into(),
                display_name: "U".into(),
                avatar: None,
            },
            body: body.into(),
            created_at_ms: 0,
            state,
            edited: false,
            attachments: Vec::new(),
            reply_to: None,
            reactions: Vec::new(),
            gif: None,
            call: None,
            thread_root: None,
            thread_seq: None,
            thread: None,
        }
    }

    #[test]
    fn you_edit_only_your_own_sent_messages() {
        let (me, other) = (UserId::new(), UserId::new());
        assert!(can_edit(&row(me, DeliveryState::Sent, "x"), me));
        assert!(
            !can_edit(&row(me, DeliveryState::Pending, "x"), me),
            "not yet on the server"
        );
        assert!(!can_edit(&row(other, DeliveryState::Sent, "x"), me));
    }

    #[test]
    fn owners_and_admins_delete_others_messages_outside_conversations() {
        let (me, other) = (UserId::new(), UserId::new());
        let theirs = row(other, DeliveryState::Sent, "x");
        assert!(can_delete(&row(me, DeliveryState::Sent, "x"), me, None));
        assert!(
            !can_delete(&theirs, me, None),
            "a conversation: only the author"
        );
        assert!(!can_delete(&theirs, me, Some(Role::Member)));
        assert!(can_delete(&theirs, me, Some(Role::Admin)));
        assert!(can_delete(&theirs, me, Some(Role::Owner)));
        assert!(!can_delete(
            &row(other, DeliveryState::Pending, "x"),
            me,
            Some(Role::Owner)
        ));
    }

    #[test]
    fn up_edits_your_newest_sent_message() {
        let (me, other) = (UserId::new(), UserId::new());
        let rows = vec![
            row(me, DeliveryState::Sent, "old"),
            row(me, DeliveryState::Sent, "newest of mine"),
            row(other, DeliveryState::Sent, "theirs"),
            row(me, DeliveryState::Pending, "unsent"),
        ];
        assert_eq!(last_editable(&rows, me).unwrap().body, "newest of mine");
        assert!(last_editable(&rows[2..], me).is_none());
    }
}
