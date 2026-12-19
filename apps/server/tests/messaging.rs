#![allow(clippy::unwrap_used, clippy::expect_used)]

use sqlx::PgPool;
use yapp_domain::{ChannelKind, ClientMessageId, MessageBody, Seq};
use yapp_server::error::AppError;
use yapp_server::messaging::{Page, PostOutcome, history, list_workspaces, post_message};
use yapp_server::testing::seed_basic;

fn body(s: &str) -> MessageBody {
    MessageBody::parse(s).unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn post_assigns_seq_and_is_idempotent(pool: PgPool) {
    let s = seed_basic(&pool).await;
    let k = ClientMessageId::new();
    let a = post_message(&pool, s.alice, s.a_general, k, body("hi"))
        .await
        .unwrap();
    let b = post_message(&pool, s.alice, s.a_general, k, body("hi again"))
        .await
        .unwrap();
    assert!(matches!(a, PostOutcome::Created(ref p) if p.message.seq.map(|s| s.get()) == Some(1)));
    assert!(
        matches!(b, PostOutcome::Replayed(ref p) if p.message.seq.map(|s| s.get()) == Some(1) && p.message.body.as_str() == "hi")
    );
    let c = post_message(
        &pool,
        s.bob,
        s.a_general,
        ClientMessageId::new(),
        body("yo"),
    )
    .await
    .unwrap();
    assert!(matches!(c, PostOutcome::Created(ref p) if p.message.seq.map(|s| s.get()) == Some(2)));
}

#[sqlx::test(migrations = "./migrations")]
async fn concurrent_posts_get_gap_free_unique_seqs(pool: PgPool) {
    let s = seed_basic(&pool).await;
    let mut tasks = Vec::new();
    for t in 0..8 {
        let pool = pool.clone();
        let author = if t % 2 == 0 { s.alice } else { s.bob };
        let ch = s.a_general;
        tasks.push(tokio::spawn(async move {
            for i in 0..25 {
                post_message(
                    &pool,
                    author,
                    ch,
                    ClientMessageId::new(),
                    body(&format!("t{t} m{i}")),
                )
                .await
                .unwrap();
            }
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    let mut seqs: Vec<i64> = sqlx::query_scalar("SELECT seq FROM messages WHERE channel_id = $1")
        .bind(s.a_general.as_uuid())
        .fetch_all(&pool)
        .await
        .unwrap();
    seqs.sort_unstable();
    assert_eq!(seqs, (1..=200).collect::<Vec<i64>>());
    let last: i64 = sqlx::query_scalar("SELECT last_seq FROM channels WHERE id = $1")
        .bind(s.a_general.as_uuid())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(last, 200);
}

#[sqlx::test(migrations = "./migrations")]
async fn non_member_cannot_read_or_post(pool: PgPool) {
    let s = seed_basic(&pool).await;
    assert!(matches!(
        post_message(
            &pool,
            s.carol,
            s.a_general,
            ClientMessageId::new(),
            body("x")
        )
        .await,
        Err(AppError::NotFound)
    ));
    assert!(matches!(
        history(&pool, s.carol, s.a_general, Page::Latest, 50).await,
        Err(AppError::NotFound)
    ));
    assert!(matches!(
        history(&pool, s.bob, s.a_private, Page::Latest, 50).await,
        Err(AppError::NotFound)
    ));
    assert!(matches!(
        post_message(&pool, s.bob, s.a_private, ClientMessageId::new(), body("x")).await,
        Err(AppError::NotFound)
    ));
    // Alice is in the private channel.
    assert!(
        post_message(
            &pool,
            s.alice,
            s.a_private,
            ClientMessageId::new(),
            body("x")
        )
        .await
        .is_ok()
    );
    // Nonexistent channel looks the same as forbidden.
    assert!(matches!(
        history(
            &pool,
            s.alice,
            yapp_domain::ChannelId::new(),
            Page::Latest,
            50
        )
        .await,
        Err(AppError::NotFound)
    ));
}

#[sqlx::test(migrations = "./migrations")]
async fn list_workspaces_hides_foreign_and_private(pool: PgPool) {
    let s = seed_basic(&pool).await;
    let bob = list_workspaces(&pool, s.bob, Default::default())
        .await
        .unwrap();
    assert_eq!(bob.len(), 1);
    assert_eq!(bob[0].id, s.ws_a);
    let names: Vec<_> = bob[0].channels.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, vec!["general"]);
    let alice = list_workspaces(&pool, s.alice, Default::default())
        .await
        .unwrap();
    assert_eq!(alice[0].channels.len(), 2);
    assert!(
        alice[0]
            .channels
            .iter()
            .any(|c| c.kind == ChannelKind::Private)
    );
    let carol = list_workspaces(&pool, s.carol, Default::default())
        .await
        .unwrap();
    assert_eq!(carol.len(), 1);
    assert_eq!(carol[0].id, s.ws_b);
}

#[sqlx::test(migrations = "./migrations")]
async fn reused_key_in_other_channel_is_rejected(pool: PgPool) {
    let s = seed_basic(&pool).await;
    let k = ClientMessageId::new();
    post_message(&pool, s.alice, s.a_general, k, body("a"))
        .await
        .unwrap();
    assert!(matches!(
        post_message(&pool, s.alice, s.a_private, k, body("a")).await,
        Err(AppError::InvalidRequest(_))
    ));
}

#[sqlx::test(migrations = "./migrations")]
async fn history_pages_both_directions(pool: PgPool) {
    let s = seed_basic(&pool).await;
    for i in 1..=120 {
        post_message(
            &pool,
            s.alice,
            s.a_general,
            ClientMessageId::new(),
            body(&format!("m{i}")),
        )
        .await
        .unwrap();
    }
    let seqs = |v: &Vec<yapp_protocol::http::MessageDto>| {
        v.iter()
            .filter_map(|m| m.seq)
            .map(|s| s.get())
            .collect::<Vec<_>>()
    };
    let (latest, more) = history(&pool, s.bob, s.a_general, Page::Latest, 50)
        .await
        .unwrap();
    assert_eq!(seqs(&latest), (71..=120).collect::<Vec<_>>());
    assert!(more);
    let (before, more) = history(
        &pool,
        s.bob,
        s.a_general,
        Page::Before(Seq::try_from(71).unwrap()),
        50,
    )
    .await
    .unwrap();
    assert_eq!(seqs(&before), (21..=70).collect::<Vec<_>>());
    assert!(more);
    let (first, more) = history(
        &pool,
        s.bob,
        s.a_general,
        Page::Before(Seq::try_from(21).unwrap()),
        50,
    )
    .await
    .unwrap();
    assert_eq!(seqs(&first), (1..=20).collect::<Vec<_>>());
    assert!(!more);
    let (after, more) = history(
        &pool,
        s.bob,
        s.a_general,
        Page::After(Seq::try_from(100).unwrap()),
        50,
    )
    .await
    .unwrap();
    assert_eq!(seqs(&after), (101..=120).collect::<Vec<_>>());
    assert!(!more);
    assert_eq!(after[0].author.username, "alice");
    // limit is clamped to 100
    let (big, _) = history(&pool, s.bob, s.a_general, Page::Latest, 1000)
        .await
        .unwrap();
    assert_eq!(big.len(), 100);
}
