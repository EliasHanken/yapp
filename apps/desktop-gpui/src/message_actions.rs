//! What you may do to a message: edit your own sent messages; delete your own, or, in a
//! workspace channel you moderate, those of people you outrank; pin in a conversation,
//! or in a workspace channel you own or administer. The server enforces the same rules.

use yapp_client_core::cache::{DeliveryState, MessageView};
use yapp_domain::{Power, Standing, UserId};

use crate::member_roles::LevelHere;

/// Is row `row`'s toolbar shown: while the pointer is on the row (`hovered_row`) or on
/// the toolbar itself (`over_toolbar`, which reaches above the row), or while the
/// keyboard is on it in a list that has focus (`keyboard_row`, #238)? While the keyboard
/// is on a row, the row under the resting pointer doesn't show its bar too: one bar,
/// the one the keys act on. Only a shown toolbar is drawn, so a hidden one never blocks
/// the pointer. See docs/design/hover.md.
pub fn toolbar_shown(
    row: i64,
    hovered_row: Option<i64>,
    over_toolbar: Option<i64>,
    keyboard_row: Option<i64>,
) -> bool {
    let hovered = hovered_row.filter(|_| keyboard_row.is_none());
    [hovered, over_toolbar, keyboard_row].contains(&Some(row))
}

/// May `me` edit `row`? Not a forwarded copy: its words are someone else's. Nor an
/// event's message, which says what the event does: that's changed instead; nor one that asks
/// people to a game, whose text is the server's. Nor while they
/// may not write there (`may_post`): an edit is new words.
pub fn can_edit(row: &MessageView, me: UserId, may_post: bool) -> bool {
    may_post
        && row.author.id == me
        && is_on_server(row)
        && !row.deleted
        && row.forwarded.is_none()
        && row.event.is_none()
        && row.play.is_none()
}

/// Sent, so the server knows it (pending and failed rows aren't there yet). A deleted
/// root (shown for its thread) is neither edited nor deleted again.
fn is_on_server(row: &MessageView) -> bool {
    row.state == DeliveryState::Sent && row.id.is_some()
}

/// May `me` delete `row`? `standing` is yours in the channel's workspace, or `None` in a
/// conversation; `author` is how high its author stands there. Someone else's message needs
/// being above its author, so it waits until that's known.
pub fn can_delete(
    row: &MessageView,
    me: UserId,
    standing: Option<Standing>,
    author: LevelHere,
) -> bool {
    let theirs_allowed = |s: Standing| match author {
        LevelHere::Known(author) => s.may_on(Power::DeleteOthersMessages, author),
        LevelHere::Unknown => false,
    };
    is_on_server(row)
        && !row.deleted
        && (row.author.id == me || standing.is_some_and(theirs_allowed))
}

/// May `me` report `row` to the moderators: someone else's message, on the server.
pub fn can_report(row: &MessageView, me: UserId) -> bool {
    is_on_server(row) && !row.deleted && row.author.id != me
}

/// The message Up in an empty composer edits: your newest editable one among `rows`
/// (oldest first).
pub fn last_editable(rows: &[MessageView], me: UserId, may_post: bool) -> Option<&MessageView> {
    rows.iter().rev().find(|r| can_edit(r, me, may_post))
}

/// Can `row` be forwarded, on a server that forwards (`server_forwards`)? A sent
/// message with text, a GIF or stickers, and nothing else: no other files, poll or
/// call record. The server holds the same rule.
pub fn can_forward(row: &MessageView, server_forwards: bool) -> bool {
    server_forwards
        && is_on_server(row)
        && !row.deleted
        && row.call.is_none()
        && row.poll.is_none()
        && row.event.is_none()
        && row.play.is_none()
        && row.attachments.iter().all(|a| a.sticker)
        && (!row.body.trim().is_empty() || row.gif.is_some() || !row.attachments.is_empty())
}

/// Can you be reminded of `row`? Any message the server has and that isn't deleted.
pub fn can_remind(row: &MessageView) -> bool {
    is_on_server(row) && !row.deleted
}

/// May you pin in the open channel? `standing` as for [`can_delete`].
pub fn may_pin(standing: Option<Standing>) -> bool {
    standing.is_none_or(|s| s.may(Power::ManageChannels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::{Level, Role};

    fn as_a(role: Role) -> Option<Standing> {
        Some(Standing::before_roles(role))
    }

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
        assert!(
            toolbar_shown(row, None, None, Some(row)),
            "the keyboard is on the row (#238)"
        );
        assert!(!toolbar_shown(row, None, None, Some(other)));
        assert!(
            !toolbar_shown(row, Some(row), None, Some(other)),
            "one bar: the keyboard's, not the resting pointer's too"
        );
        assert!(
            toolbar_shown(row, None, Some(row), Some(other)),
            "the pointer on a bar keeps it"
        );
    }

    #[test]
    fn owners_and_admins_pin_in_channels_and_anyone_in_a_conversation() {
        assert!(may_pin(None), "a conversation");
        assert!(may_pin(as_a(Role::Owner)));
        assert!(may_pin(as_a(Role::Admin)));
        assert!(!may_pin(as_a(Role::Member)));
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
                bot: false,
            },
            body: body.into(),
            created_at_ms: 0,
            state,
            held_until_ms: None,
            edited: false,
            attachments: Vec::new(),
            reply_to: None,
            reactions: Vec::new(),
            reactions_wait: Vec::new(),
            gif: None,
            call: None,
            thread_root: None,
            thread_seq: None,
            thread: None,
            poll: None,
            event: None,
            play: None,
            silent: false,
            deleted: false,
            forwarded: None,
            link_cards: Vec::new(),
        }
    }

    const MEMBER: LevelHere = LevelHere::Known(Some(Level::Member));

    #[test]
    fn text_gifs_and_stickers_are_forwarded_and_nothing_else() {
        let me = UserId::new();
        let text = row(me, DeliveryState::Sent, "x");
        assert!(can_forward(&text, true));
        assert!(!can_forward(&text, false), "a server without forward.v1");
        assert!(!can_forward(&row(me, DeliveryState::Pending, "x"), true));
        let file = |sticker| yapp_protocol::http::AttachmentDto {
            id: yapp_domain::AttachmentId::new(),
            name: "f.png".into(),
            size: 1,
            content_type: "image/png".into(),
            image: None,
            sticker,
            voice: None,
            video: None,
        };
        let sticker = MessageView {
            attachments: vec![file(true)],
            ..row(me, DeliveryState::Sent, "")
        };
        assert!(can_forward(&sticker, true));
        let with_file = MessageView {
            attachments: vec![file(true), file(false)],
            ..row(me, DeliveryState::Sent, "x")
        };
        assert!(!can_forward(&with_file, true));
        let gone = MessageView {
            deleted: true,
            ..text.clone()
        };
        assert!(!can_forward(&gone, true));
    }

    #[test]
    fn any_message_on_the_server_can_remind_you() {
        let me = UserId::new();
        assert!(can_remind(&row(UserId::new(), DeliveryState::Sent, "x")));
        assert!(
            !can_remind(&row(me, DeliveryState::Pending, "x")),
            "not sent yet"
        );
        let gone = MessageView {
            deleted: true,
            ..row(me, DeliveryState::Sent, "x")
        };
        assert!(!can_remind(&gone));
    }

    /// Its text is made of the game's name, and Play is for where it was asked.
    #[test]
    fn a_message_that_asks_to_a_game_is_only_deleted() {
        let me = UserId::new();
        let asks = MessageView {
            play: Some(yapp_client_core::play_cards::testing::a_card(
                "Chess",
                Some(2),
            )),
            ..row(me, DeliveryState::Sent, "Wants to play Chess.")
        };
        assert!(!can_edit(&asks, me, true));
        assert!(!can_forward(&asks, true));
        assert!(can_delete(&asks, me, None, LevelHere::Unknown));
    }

    #[test]
    fn a_forwarded_copy_isnt_edited() {
        let me = UserId::new();
        let copy = MessageView {
            forwarded: Some(yapp_protocol::forward::ForwardedDto { from: None }),
            ..row(me, DeliveryState::Sent, "x")
        };
        assert!(!can_edit(&copy, me, true));
        assert!(
            can_delete(&copy, me, None, LevelHere::Unknown),
            "but taken down as any"
        );
    }

    #[test]
    fn you_edit_only_your_own_sent_messages() {
        let (me, other) = (UserId::new(), UserId::new());
        let member = MEMBER;
        assert!(can_edit(&row(me, DeliveryState::Sent, "x"), me, true));
        assert!(
            !can_edit(&row(me, DeliveryState::Sent, "x"), me, false),
            "where you may only read"
        );
        assert!(
            !can_edit(&row(me, DeliveryState::Pending, "x"), me, true),
            "not yet on the server"
        );
        assert!(!can_edit(&row(other, DeliveryState::Sent, "x"), me, true));
        let gone = MessageView {
            deleted: true,
            ..row(me, DeliveryState::Sent, "x")
        };
        assert!(!can_edit(&gone, me, true), "a deleted root (#237 review)");
        assert_eq!(last_editable(std::slice::from_ref(&gone), me, true), None);
        assert!(
            !can_delete(&gone, me, as_a(Role::Owner), member),
            "it's gone already"
        );
    }

    #[test]
    fn owners_admins_and_moderators_delete_messages_of_those_they_outrank() {
        let (me, other) = (UserId::new(), UserId::new());
        let theirs = row(other, DeliveryState::Sent, "x");
        let mine = row(me, DeliveryState::Sent, "x");
        assert!(can_delete(&mine, me, None, LevelHere::Unknown));
        assert!(
            !can_delete(&theirs, me, None, MEMBER),
            "a conversation: only the author"
        );
        assert!(!can_delete(&theirs, me, as_a(Role::Member), MEMBER));
        assert!(can_delete(&theirs, me, as_a(Role::Admin), MEMBER));
        assert!(can_delete(&theirs, me, as_a(Role::Owner), MEMBER));
        // Beta slice 5a: moderators too, on those they outrank, as the server checks.
        assert!(can_delete(&theirs, me, as_a(Role::Moderator), MEMBER));
        let admin = LevelHere::Known(Some(Level::Admin));
        assert!(!can_delete(&theirs, me, as_a(Role::Moderator), admin));
        assert!(!can_delete(&theirs, me, as_a(Role::Admin), admin));
        assert!(can_delete(&theirs, me, as_a(Role::Owner), admin));
        assert!(
            can_delete(&theirs, me, as_a(Role::Moderator), LevelHere::Known(None)),
            "someone who left"
        );
        assert!(
            !can_delete(&theirs, me, as_a(Role::Owner), LevelHere::Unknown),
            "not until their role is known"
        );
        assert!(
            can_delete(&mine, me, as_a(Role::Member), LevelHere::Unknown),
            "your own, always"
        );
        assert!(!can_delete(
            &row(other, DeliveryState::Pending, "x"),
            me,
            as_a(Role::Owner),
            MEMBER
        ));
    }

    #[test]
    fn others_sent_messages_can_be_reported() {
        let (me, other) = (UserId::new(), UserId::new());
        assert!(can_report(&row(other, DeliveryState::Sent, "x"), me));
        assert!(
            !can_report(&row(me, DeliveryState::Sent, "x"), me),
            "your own"
        );
        assert!(!can_report(&row(other, DeliveryState::Pending, "x"), me));
        let gone = MessageView {
            deleted: true,
            ..row(other, DeliveryState::Sent, "x")
        };
        assert!(!can_report(&gone, me), "deleted");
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
        assert_eq!(
            last_editable(&rows, me, true).unwrap().body,
            "newest of mine"
        );
        assert!(last_editable(&rows[2..], me, true).is_none());
    }

    /// In a thread, Up edits your newest reply there: a reply only in the thread has no
    /// channel seq and is still yours to edit (threads slice 4).
    #[test]
    fn up_edits_your_last_reply_in_the_thread() {
        let (me, other) = (UserId::new(), UserId::new());
        let root = MessageId::new();
        let reply = |author, n: i64, body: &str| MessageView {
            thread_root: Some(root),
            thread_seq: Some(yapp_domain::Seq::try_from(n).unwrap()),
            ..row(author, DeliveryState::Sent, body)
        };
        let replies = vec![reply(me, 1, "mine"), reply(other, 2, "theirs")];
        let found = last_editable(&replies, me, true).unwrap();
        assert_eq!((found.body.as_str(), found.seq), ("mine", None));
    }
}
