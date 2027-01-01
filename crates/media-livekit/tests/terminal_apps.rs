//! A terminal shared from one app to another through a real LiveKit: only after the yes,
//! only to who watches, in a hurry and in large pieces, and off every screen after Stop.
//! crates/client-core/tests/terminals.rs has the rest, without one.
//!
//! Skipped unless a LiveKit is running; see tests/calls.rs's header.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::support;

use std::time::Instant;

use sqlx::PgPool;
use support::{Stack, eventually, livekit};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{TerminalStop, TerminalWatch, YourTerminal};
use yapp_domain::UserId;
use yapp_terminal::local::{App, Listener, Tell, Told};
use yapp_terminal::wire::{Row, Run, Update};

/// Screens sent one after the other, as fast as the app takes them.
const MANY: u64 = 60;

/// Picture `n` of a screen of 200 by 60 full of letters, its number at the top: the first
/// whole, for who needs that, and then every row anew, as `yapp-term` tells them.
fn picture(n: u64) -> Vec<Told> {
    let row = |text: String| Row {
        runs: vec![Run {
            text,
            look: Default::default(),
        }],
        wraps: false,
    };
    let letters = |i: u64| {
        let letter = |c: u64| char::from(b'a' + ((c * 7 + i * 3 + n) % 26) as u8);
        (0..200).map(letter).collect::<String>()
    };
    let mut lines = vec![(0, row(format!("screen {n}")))];
    lines.extend((1..60).map(|i| (i as u16, row(letters(i)))));
    let (epoch, part, cursor) = (1, [1, 1], None);
    if n == 1 {
        let (size, past) = ([200, 60], Vec::new());
        let screen = Update::Screen {
            epoch,
            n,
            part,
            size,
            cursor,
            lines,
            past,
        };
        return screen.packets().into_iter().map(Told::Fresh).collect();
    }
    let rows = Update::Rows {
        epoch,
        n,
        part,
        cursor,
        shift: 0,
        skipped: 0,
        scrolled: Vec::new(),
        lines,
    };
    rows.packets().into_iter().map(Told::Update).collect()
}

/// The first line of `whose` terminal as `c` sees it.
fn top(c: &ClientHandle, whose: UserId) -> Option<String> {
    c.with_terminal(whose, |view| Some(view.screen().first()?.text()))
        .flatten()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_terminal_goes_from_app_to_app_and_is_gone_after_stop(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    let stack = Stack::start(pool, &lk).await;
    let a = stack.sign_in("alice", 440.0).await;
    let b = stack.sign_in("bob", 660.0).await;
    let k = stack.sign_in("kim", 880.0).await;
    let lounge = stack.everyone_joins(&a, &[&a, &b, &k]).await;
    let (alice, bob) = (&a.client, &b.client);

    let data = tempfile::tempdir().unwrap();
    let listener = Listener::bind(data.path()).unwrap();
    let app = App::connect(data.path()).unwrap();
    alice.offer_terminal(listener.accept().unwrap());
    assert!(eventually(|| async { alice.your_terminal() == YourTerminal::Asking }).await);
    let seen = |c: &ClientHandle| {
        let seats = c.voice_in(lounge);
        seats
            .iter()
            .any(|s| s.user_id == a.id && s.terminal.is_some())
    };
    assert!(!seen(bob), "nothing before the yes");
    alice.share_terminal();
    assert!(
        eventually(|| async { seen(bob) }).await,
        "bob sees that she shares"
    );

    bob.watch_terminal(a.id);
    let watched = || async {
        alice.your_terminal()
            == YourTerminal::On {
                watchers: vec![b.id],
            }
    };
    assert!(eventually(watched).await, "alice sees that bob watches");
    // What `yapp-term` does, which blocks.
    let playing = tokio::task::spawn_blocking(move || {
        while app.next().unwrap().expect("the app is there") != Tell::Fresh {}
        let began = Instant::now();
        let mut bytes = 0;
        for n in 1..=MANY {
            for told in picture(n) {
                let (Told::Fresh(packet) | Told::Update(packet)) = &told;
                bytes += packet.len();
                app.send(&told).unwrap();
            }
        }
        (app, bytes, began)
    });
    let (_app, bytes, began) = playing.await.unwrap();
    let last = format!("screen {MANY}");
    assert!(
        eventually(|| async { top(bob, a.id).as_deref() == Some(last.as_str()) }).await,
        "{:?} {:?}",
        top(bob, a.id),
        bob.terminal_watch(a.id)
    );
    eprintln!(
        "{MANY} full screens, {} KB in all, were there after {:?}",
        bytes / 1000,
        began.elapsed()
    );
    assert_eq!(bob.terminal_watch(a.id), Some(TerminalWatch::Live));
    assert_eq!(top(&k.client, a.id), None, "kim doesn't watch");

    alice.stop_terminal();
    let gone = || async { bob.watched_terminals().is_empty() && !seen(bob) };
    assert!(eventually(gone).await, "nothing is left at bob's");
    assert_eq!(top(bob, a.id), None);
    let stopped = YourTerminal::Stopped(TerminalStop::You);
    assert!(eventually(|| async { alice.your_terminal() == stopped }).await);
    stack.shutdown(vec![a, b, k]).await;
}
