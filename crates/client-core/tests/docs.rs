//! Docs in the app's core (`docs.v1`, `docs.tree.v1`, docs/plans/2026-12-27-docs.md), against
//! the real server.

#[path = "support/mod.rs"]
mod support;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ConnectionState, DocSaved};
use yapp_domain::DocKind;

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn docs_are_made_in_each_other_renamed_and_deleted_together(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    for c in [&alice, &bob] {
        let up = eventually(support::PATIENCE, || async {
            c.connection() == ConnectionState::Online
        });
        assert!(up.await);
        assert!(c.server_has_docs() && c.server_has_doc_trees());
    }
    let ws = env.s.ws_a;
    let raids = alice.new_doc_folder(ws, None, "Raids").await.unwrap();
    let raids = raids.summary.id;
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
}
