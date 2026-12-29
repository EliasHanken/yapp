#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Comments on docs and mentions in them (docs/plans/2026-12-27-docs.md): what's asked, answered
//! and told. Regenerate the golden files with `UPDATE_GOLDEN=1 cargo test -p yapp-protocol`,
//! then review the diff.

use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{DocCommentId, DocId, DocMentionId, UserId, WorkspaceId};
use yapp_protocol::docs_comments::*;
use yapp_protocol::docs_live::DocSelection;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::UserDto;

fn uid(n: u128) -> Uuid {
    Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000 | n)
}

fn check<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(name: &str, value: &T) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/{name}.json"));
    let actual = serde_json::to_value(value).unwrap();
    if std::env::var_os("UPDATE_GOLDEN").is_none() {
        let text = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("no golden {name}"));
        let expected: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(actual, expected, "golden mismatch for {name}");
    } else {
        let mut text = serde_json::to_string_pretty(&actual).unwrap();
        text.push('\n');
        std::fs::write(&path, text).unwrap();
    }
    let back: T = serde_json::from_value(actual).unwrap();
    assert_eq!(&back, value, "{name} round-trips");
}

fn ann() -> UserDto {
    // As short as a server may send one.
    let id = UserId::from_uuid(uid(1));
    serde_json::from_value(json!({ "id": id, "username": "ann", "display_name": "Ann" })).unwrap()
}

#[test]
fn golden_comments_and_mentions() {
    let thread = DocCommentId::from_uuid(uid(40));
    let at = datetime!(2026-12-28 09:00 UTC);
    let comment = DocCommentDto {
        id: thread,
        author: Some(ann()),
        text: "Which one?".into(),
        at,
        may_delete: true,
    };
    let open = DocThreadDto {
        id: thread,
        at: Some(DocSelection { from: 6, to: 11 }),
        words: "bread".into(),
        done_at: None,
        done_by: None,
        comments: vec![comment.clone()],
    };
    let closed = DocThreadDto {
        at: None,
        words: String::new(),
        done_at: Some(at),
        done_by: Some(ann()),
        ..open.clone()
    };
    let said = DocCommentsResponse {
        number: 7,
        threads: vec![open, closed],
    };
    check("doc_comments_response", &said);
    let about = NewDocCommentRequest {
        id: thread,
        text: "Which one?".into(),
        thread: None,
        about: Some(DocWords {
            on: 7,
            from: 6,
            to: 11,
        }),
    };
    check("new_doc_comment_request", &about);
    let answer = NewDocCommentRequest {
        id: DocCommentId::from_uuid(uid(41)),
        thread: Some(thread),
        about: None,
        ..about
    };
    check("new_doc_comment_request_answer", &answer);
    let cant_see = NewDocCommentResponse {
        cant_see: vec![ann()],
    };
    check("new_doc_comment_response", &cant_see);
    check(
        "doc_thread_done_request",
        &DocThreadDoneRequest { done: true },
    );
    check(
        "cant_see_response",
        &CantSeeResponse {
            people: vec![ann()],
        },
    );
    let mention = DocMentionDto {
        id: DocMentionId::from_uuid(uid(50)),
        doc_id: DocId::from_uuid(uid(9)),
        workspace_id: WorkspaceId::from_uuid(uid(4)),
        title: "Plan".into(),
        thread: Some(thread),
        by: Some(ann()),
        line: "@bob which one?".into(),
        at,
        done: false,
    };
    let mentions = DocMentionsResponse {
        mentions: vec![mention],
    };
    check("doc_mentions_response", &mentions);
    let doc_id = DocId::from_uuid(uid(9));
    check("frame_doc_comments", &ServerFrame::DocComments { doc_id });
    check("frame_doc_mentions", &ServerFrame::DocMentions);
}

#[test]
fn requests_with_something_unknown_are_refused() {
    let id = DocCommentId::from_uuid(uid(40));
    let new = json!({ "id": id, "text": "x", "colour": "red" });
    assert!(serde_json::from_value::<NewDocCommentRequest>(new).is_err());
    let done = json!({ "done": true, "x": 1 });
    assert!(serde_json::from_value::<DocThreadDoneRequest>(done).is_err());
}
