//! One YAPP per data folder (beta slice 4): a later start hands its links to the first
//! and ends. Both starts are in this one process here; the lock and the channel behave
//! as they do between two.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use tokio::time::timeout;
use yapp_single_instance::{MAX_LINK, MAX_LINKS, Primary, Start, start};

const LINK: &str = "yapp://invite/chat.example.org/yapp_i_abc";

fn links(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

async fn first(dir: &std::path::Path) -> Primary {
    match start(dir, &[]).await.unwrap() {
        Start::First(p) => p,
        Start::HandedOver => panic!("nothing was running"),
    }
}

/// The next hand-over, or a failed test rather than a hang.
async fn next(primary: &mut Primary) -> Vec<String> {
    timeout(Duration::from_secs(10), primary.next())
        .await
        .expect("a hand-over")
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_start_runs_and_a_later_one_hands_its_links_over() {
    let dir = tempfile::tempdir().unwrap();
    let mut primary = first(dir.path()).await;
    let got = tokio::spawn(async move { (next(&mut primary).await, primary) });
    let later = start(
        dir.path(),
        &links(&[LINK, "yapp://invite/b.example/yapp_i_d"]),
    )
    .await
    .unwrap();
    assert!(matches!(later, Start::HandedOver));
    let (got, mut primary) = got.await.unwrap();
    assert_eq!(got, links(&[LINK, "yapp://invite/b.example/yapp_i_d"]));

    // A start with no link still reaches the running app (to come to the front).
    let got = tokio::spawn(async move { next(&mut primary).await });
    assert!(matches!(
        start(dir.path(), &[]).await.unwrap(),
        Start::HandedOver
    ));
    assert_eq!(got.await.unwrap(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn once_the_first_has_ended_the_next_start_runs() {
    let dir = tempfile::tempdir().unwrap();
    drop(first(dir.path()).await);
    // What the first left behind (its socket, its pipe's name) doesn't stop this one.
    let mut primary = first(dir.path()).await;
    let got = tokio::spawn(async move { next(&mut primary).await });
    assert!(matches!(
        start(dir.path(), &links(&[LINK])).await.unwrap(),
        Start::HandedOver
    ));
    assert_eq!(got.await.unwrap(), links(&[LINK]));
}

#[tokio::test(flavor = "multi_thread")]
async fn other_folders_run_side_by_side() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let _a = first(a.path()).await;
    let _b = first(b.path()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_so_many_links_of_so_much_text_are_handed_over() {
    let dir = tempfile::tempdir().unwrap();
    let mut primary = first(dir.path()).await;
    let got = tokio::spawn(async move { next(&mut primary).await });
    let long = format!("yapp://invite/chat.example.org/{}", "a".repeat(MAX_LINK));
    let mut sent = links(&[
        "",
        "yapp://invite/a.example/x\nyapp://invite/evil.example/y",
    ]);
    sent.push(long);
    sent.extend((0..MAX_LINKS + 5).map(|i| format!("{LINK}{i}")));
    assert!(matches!(
        start(dir.path(), &sent).await.unwrap(),
        Start::HandedOver
    ));
    let got = got.await.unwrap();
    // Empty, multi-line and over-long ones are left out, then the first MAX_LINKS.
    let wanted: Vec<String> = (0..MAX_LINKS).map(|i| format!("{LINK}{i}")).collect();
    assert_eq!(got, wanted);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_socket_and_the_lock_are_this_users_only() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let _primary = first(dir.path()).await;
    for name in ["instance.sock", "instance.lock"] {
        let mode = std::fs::metadata(dir.path().join(name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{name}");
    }
}
