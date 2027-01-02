//! Docs in the app's core (`docs.v1`, `docs.tree.v1`, docs/plans/2026-12-27-docs.md), against
//! the real server.

#[path = "support/mod.rs"]
mod support;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ConnectionState, DocSaved};
use yapp_domain::{DocChangers, DocKind};
use yapp_protocol::docs::SetDocAccessRequest;

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn docs_are_made_in_each_other_renamed_and_deleted_together(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    for c in [&alice, &bob] {
        let up = eventually(support::PATIENCE, || async {
            c.connection() == ConnectionState::Online
        });
        assert!(up.await);
        assert!(c.server_has_docs() && c.server_has_doc_trees() && c.server_has_doc_access());
        assert!(c.server_deletes_comments());
    }
    let ws = env.s.ws_a;
    let raids = alice.new_doc_folder(ws, None, "Raids").await.unwrap();
    let raids = raids.summary.id;
    env.for_managers(raids).await;
    let page = alice
        .new_doc(ws, Some(raids), "Bosses", "The *first*")
        .await;
    let page = page.unwrap().summary.id;

    let DocSaved::Saved(named) = alice.rename_doc(page, "All bosses").await.unwrap() else {
        panic!("nobody else saved it");
    };
    assert_eq!(
        (&named.summary.title[..], &named.text[..]),
        ("All bosses", "The *first*")
    );
    alice.rename_doc(raids, "Raiding").await.unwrap();
    let docs = bob.docs(ws).await.unwrap().docs;
    let seen = docs.iter().map(|d| (&d.title[..], d.kind, d.parent));
    assert_eq!(
        seen.collect::<Vec<_>>(),
        [
            ("All bosses", DocKind::Page, Some(raids)),
            ("Raiding", DocKind::Folder, None),
        ]
    );

    alice.move_doc(page, None).await.unwrap();
    let at = |docs: Vec<yapp_protocol::docs::DocSummaryDto>| docs[0].parent;
    assert_eq!(at(bob.docs(ws).await.unwrap().docs), None);
    alice.move_doc(page, Some(raids)).await.unwrap();
    assert_eq!(at(bob.docs(ws).await.unwrap().docs), Some(raids));

    let refused = bob.new_doc(ws, Some(raids), "Mine", "").await;
    assert!(
        matches!(refused, Err(ClientError::Forbidden)),
        "{refused:?}"
    );
    let untold = alice.delete_doc(raids, 0).await;
    assert!(untold.is_err(), "one is inside");
    alice.delete_doc(raids, 1).await.unwrap();
    assert!(bob.docs(ws).await.unwrap().docs.is_empty());
    let bin = alice.docs_in_bin(ws).await.unwrap();
    let bin: Vec<_> = bin.iter().map(|b| (b.doc.id, b.inside)).collect();
    assert_eq!(bin, [(raids, 1)]);
    let his = bob.docs_in_bin(ws).await.unwrap();
    assert!(his.is_empty(), "he couldn't restore it");
    let refused = bob.take_out_of_bin(raids).await;
    assert!(
        matches!(refused, Err(ClientError::Forbidden)),
        "{refused:?}"
    );
    alice.take_out_of_bin(raids).await.unwrap();
    assert_eq!(bob.docs(ws).await.unwrap().docs.len(), 2);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_closed_doc_is_gone_for_the_others(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    let ws = env.s.ws_a;
    let plans = alice.new_doc(ws, None, "Plans", "Friday").await.unwrap();
    let plans = plans.summary.id;
    assert_eq!(bob.docs(ws).await.unwrap().docs.len(), 1);
    let now = alice.doc_access(plans).await.unwrap();
    assert!(now.everyone);
    let closed = SetDocAccessRequest {
        from: now.version,
        everyone: false,
        roles: Vec::new(),
        people: Vec::new(),
        changers: DocChangers::AsAbove,
        change_roles: Vec::new(),
        change_people: Vec::new(),
    };
    let set = alice.set_doc_access(plans, &closed).await.unwrap();
    assert!(!set.everyone && set.version > now.version);
    assert!(bob.docs(ws).await.unwrap().docs.is_empty());
    let read = bob.doc(plans).await;
    assert!(matches!(read, Err(ClientError::NotFound)), "{read:?}");
    let theirs = bob.doc_access(plans).await;
    assert!(matches!(theirs, Err(ClientError::NotFound)), "{theirs:?}");
}

/// `docs.search.v1`.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn words_are_found_in_the_pages_you_see(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    for c in [&alice, &bob] {
        let up = eventually(support::PATIENCE, || async {
            c.connection() == ConnectionState::Online
        });
        assert!(up.await);
        assert!(c.server_has_doc_search());
    }
    let ws = env.s.ws_a;
    let text = "Blåbær & fløte\n\nBring **both**.";
    let page = alice.new_doc(ws, None, "Food", text).await.unwrap();
    let page = page.summary.id;
    let found = bob.search_docs(ws, "both fløt").await.unwrap();
    assert_eq!((found.hits.len(), found.has_more), (1, false));
    assert_eq!((found.hits[0].doc_id, found.hits[0].at), (page, 9));
    let refused = bob.search_docs(ws, "a").await;
    assert!(
        matches!(refused, Err(ClientError::Refused(_))),
        "{refused:?}"
    );
}
