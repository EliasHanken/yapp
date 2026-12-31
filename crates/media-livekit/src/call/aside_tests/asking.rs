//! While something on your computer has your voice ([`crate::call::asking`]) nobody in the call
//! hears a piece of it: not the room, nor those you talk aside to, nor a changed app. Nor of what
//! you say while nothing listens any more and it's still kept from the call.

use super::*;

/// The tones the ear got, 10 ms at a time.
fn tones(sound: &[f32]) -> Vec<usize> {
    let (pieces, _) = sound.as_chunks::<{ SAMPLE_RATE as usize / 100 }>();
    let whole = pieces.iter().map(|piece| {
        let piece: Vec<i16> = piece.iter().map(|s| (s * 32_767.0) as i16).collect();
        tone_in(&piece)
    });
    whole.flatten().collect()
}

/// One of them: how it stands with the call meanwhile, and that nobody hears anything of it.
async fn asks(scene: &mut Scene, what: &str) {
    scene.said.pause().await;
    let kept = scene.you.call.own_voice().unwrap().withhold();
    let mut before = kept.listen().expect("your voice");
    let mut taken = kept.listen().expect("your voice");
    // For nobody in the call.
    scene.said.is_for(&BTreeSet::new());
    let mut sound = Vec::new();
    let until = Instant::now() + Duration::from_millis(800);
    let mut rate = None;
    while Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(20)).await;
        rate = taken.said(&mut sound).or(rate);
        assert_eq!(before.said(&mut Vec::new()), None, "only the newest hears");
    }
    drop(before);
    assert_eq!(rate, Some(SAMPLE_RATE), "{what}");
    let heard = tones(&sound);
    let words = heard.iter().filter(|tone| **tone != TO_ALL).count();
    // A muted microphone takes its time to open.
    assert!(words >= 40, "{what}: {words} pieces of it");
    assert!(
        !heard.contains(&TO_ALL),
        "{what}: nothing of what was for the call"
    );
    // It's over, and you hold the key still.
    drop(taken);
    tokio::time::sleep(AGAIN + ON_ITS_WAY).await;
    scene.no_leaks();
    // The end of it slips out nowhere either.
    let nearly = AGAIN - Duration::from_millis(100);
    scene.said.is_for_all_from(Instant::now() + nearly);
    drop(kept);
    tokio::time::sleep(AGAIN + ON_ITS_WAY).await;
    scene.no_leaks();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_you_ask_is_heard_here_and_by_nobody_in_the_call() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    asks(&mut scene, "to the room").await;
    let since = Instant::now();
    for (who, heard) in scene.all() {
        assert!(heard.comes(since, false).await.is_some(), "{who} again");
    }

    // Holding the other key: those you chose hear nothing of it, and what you say after it.
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    scene.hold().await;
    scene.is(AsideWay::Open).await;
    let voice = scene.you.call.own_voice().unwrap();
    scene.said.pause().await;
    let kept = voice.withhold();
    scene.said.is_for(&BTreeSet::new());
    tokio::time::sleep(Duration::from_millis(500)).await;
    scene.said.pause().await;
    drop(kept);
    tokio::time::sleep(AGAIN + A_PIECE).await;
    let bo = BTreeSet::from([scene.listeners[0].name.clone()]);
    scene.said.is_for(&bo);
    let since = Instant::now();
    assert!(scene.heard("Bo").comes(since, true).await.is_some());
    scene.let_go().await;
    scene.is(AsideWay::Ready).await;

    // Muted you ask all the same, and stay muted.
    scene.mute(true);
    tokio::time::sleep(ON_ITS_WAY).await;
    asks(&mut scene, "muted").await;
    let since = Instant::now();
    tokio::time::sleep(Duration::from_secs(1)).await;
    for (who, heard) in scene.all() {
        assert_eq!(heard.first(since, |_| true), None, "{who} hears nothing");
    }
    scene.no_leaks();
    scene.ends().await;
}
