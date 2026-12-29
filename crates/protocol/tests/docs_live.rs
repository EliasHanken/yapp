#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Typing together in a doc (docs/plans/2026-12-27-docs.md): what's asked, answered and told.
//! Regenerate the golden files with `UPDATE_GOLDEN=1 cargo test -p yapp-protocol`, then review
//! the diff.

use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use uuid::Uuid;
use yapp_domain::{DocEdit, DocEditId, DocId, DocKind, UserId, WorkspaceId};
use yapp_protocol::docs::DocSummaryDto;
use yapp_protocol::docs_live::*;
use yapp_protocol::gateway::ServerFrame;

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

fn two_places() -> DocEdit {
    let first = DocEdit::replacing(3, 2, "🙂");
    first.then(&DocEdit::replacing(20, 0, "\n- crisps"))
}

fn edited() -> DocEditedDto {
    DocEditedDto {
        number: 42,
        id: DocEditId::from_uuid(uid(30)),
        user_id: Some(UserId::from_uuid(uid(1))),
        edit: two_places(),
    }
}

fn people() -> DocPeople {
    let person = |n, may_change| DocPersonDto {
        user_id: UserId::from_uuid(uid(n)),
        may_change,
    };
    DocPeople {
        people: vec![person(1, true), person(2, false)],
        more: 0,
        beat_ms: 150,
    }
}

fn cursor() -> DocCursorDto {
    DocCursorDto {
        device: 7,
        user_id: UserId::from_uuid(uid(1)),
        at: DocSelection { from: 9, to: 4 },
    }
}

#[test]
fn golden_what_a_device_with_a_doc_open_asks_and_is_told() {
    let at = DocSelection { from: 9, to: 4 };
    check("open_doc_request", &OpenDocRequest { have: Some(41) });
    let opened = OpenDocResponse {
        doc: DocSummaryDto {
            id: DocId::from_uuid(uid(9)),
            workspace_id: WorkspaceId::from_uuid(uid(4)),
            kind: DocKind::Page,
            parent: None,
            closed: false,
            may_change: Some(true),
            may_delete: None,
            title: "House rules".into(),
            version: 2,
            changed_by: None,
            changed_at: time::macros::datetime!(2026-12-27 18:00 UTC),
            authors: Vec::new(),
            more_authors: 0,
        },
        number: 42,
        text: Some("- snacks\n".into()),
        edits: Vec::new(),
        device: 7,
        people: people(),
        cursors: vec![cursor()],
    };
    check("open_doc_response", &opened);
    let since = OpenDocResponse {
        text: None,
        edits: vec![edited()],
        ..opened
    };
    check("open_doc_response_since", &since);
    let request = EditDocRequest {
        id: DocEditId::from_uuid(uid(30)),
        on: 40,
        edit: two_places(),
        cursor: Some(at),
    };
    check("edit_doc_request", &request);
    let answer = DocEditsResponse {
        edits: vec![edited()],
    };
    check("doc_edits_response", &answer);
    check("doc_cursor_request", &DocCursorRequest { on: 42, at });
}

#[test]
fn golden_frames() {
    let (doc_id, workspace_id) = (DocId::from_uuid(uid(9)), WorkspaceId::from_uuid(uid(4)));
    let frames = [
        (
            "frame_doc_edited",
            ServerFrame::DocEdited(DocEdited {
                doc_id,
                number: 42,
                edits: vec![edited()],
            }),
        ),
        (
            "frame_doc_cursors",
            ServerFrame::DocCursors(DocCursors {
                doc_id,
                number: 42,
                cursors: vec![cursor()],
                gone: vec![3],
            }),
        ),
        (
            "frame_doc_people",
            ServerFrame::DocPeople(DocPeopleChanged {
                doc_id,
                people: people(),
            }),
        ),
        ("frame_doc_over", ServerFrame::DocOver { doc_id }),
        (
            "frame_docs_open",
            ServerFrame::DocsOpen(DocsOpen {
                workspace_id,
                docs: vec![DocOpenDto {
                    doc_id,
                    people: vec![UserId::from_uuid(uid(1))],
                    more: 0,
                }],
            }),
        ),
        (
            "frame_doc_people_many",
            ServerFrame::DocPeople(DocPeopleChanged {
                doc_id,
                people: DocPeople {
                    more: 70,
                    ..people()
                },
            }),
        ),
        (
            "frame_docs_open_many",
            ServerFrame::DocsOpen(DocsOpen {
                workspace_id,
                docs: vec![DocOpenDto {
                    doc_id,
                    people: vec![UserId::from_uuid(uid(1))],
                    more: 119,
                }],
            }),
        ),
        (
            "frame_doc_changed",
            ServerFrame::DocChanged {
                workspace_id,
                doc_id,
                title: Some("House rules".into()),
            },
        ),
        (
            "frame_docs_changed",
            ServerFrame::DocsChanged { workspace_id },
        ),
    ];
    for (name, frame) in frames {
        check(name, &frame);
        let text = serde_json::to_string(&frame).unwrap();
        assert_eq!(ServerFrame::decode(&text).unwrap(), Some(frame));
        let older = ServerFrame::decode_knowing(&text, &["ready"]).unwrap();
        assert_eq!(older, None, "an older app skips it");
    }
}

#[test]
fn an_edit_that_makes_no_sense_is_no_request() {
    let id = uid(30);
    let read = |edit| {
        let body = json!({ "id": id, "on": 1, "edit": edit });
        serde_json::from_value::<EditDocRequest>(body)
    };
    assert!(read(json!([{ "at": 1, "text": "x" }])).is_ok());
    assert!(read(json!([{ "at": 4, "removed": 2 }, { "at": 5, "text": "x" }])).is_err());
    assert!(read(json!([{ "at": 60_000, "text": "x" }])).is_err());
    assert!(read(json!("x")).is_err());
}
