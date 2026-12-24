//! How a workspace looks from the client: changing it, everyone hearing of it, and its look
//! being there at once when the app opens again.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{
    ClientError, ClientHandle, ConnectionState, LookPlace, LooksShown, OwnLook,
};
use yapp_domain::{ICON_SIDE, ProfileColour};
use yapp_picture_notes::Kind;
use yapp_picture_notes::samples::{cut_off, png_chunk};
use yapp_protocol::look::{BannerDto, IconDto, LookDto};

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

/// A still picture of an icon's size.
fn icon() -> Vec<u8> {
    let side = ICON_SIDE.to_be_bytes();
    let header = [side.as_slice(), side.as_slice(), &[8, 2, 0, 0, 0]].concat();
    [
        b"\x89PNG\r\n\x1a\n".to_vec(),
        png_chunk(b"IHDR", &header),
        png_chunk(b"IDAT", b"pixels"),
        png_chunk(b"IEND", b""),
    ]
    .concat()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_new_look_reaches_everyone_and_can_be_put_back(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ws = env.s.ws_a;
    assert!(bob.server_has_looks() && bob.look(ws).is_made_up());

    let page = alice.look_page(ws).await.unwrap();
    let picture = alice
        .send_look_picture(ws, LookPlace::Icon, icon())
        .await
        .unwrap();
    let look = LookDto {
        colour: Some(ProfileColour::Rose),
        icon: IconDto::Picture { picture },
        ..LookDto::default()
    };
    let page = alice
        .set_look(ws, look.clone(), page.version)
        .await
        .unwrap();
    assert_eq!(alice.look(ws), look, "known at once");
    assert!(eventually(T, || async { bob.look(ws) == look }).await);
    let file = bob.look_picture_file(picture).await.unwrap();
    assert_eq!(tokio::fs::read(&file).await.unwrap(), icon());

    let old = alice.set_look(ws, LookDto::default(), 0).await;
    assert!(
        old.is_err(),
        "changed from a look that isn't there any more"
    );
    alice.put_look_back(ws, page.version).await.unwrap();
    assert!(alice.look(ws).is_made_up());
    assert!(eventually(T, || async { bob.look(ws).is_made_up() }).await);

    let refused = bob.rename_workspace(ws, "Bob's").await;
    assert!(refused.is_err(), "not his to name");
    let empty = alice.rename_workspace(ws, "  ").await;
    assert!(matches!(empty, Err(ClientError::InvalidName(_))));
    alice.rename_workspace(ws, "Night Owls").await.unwrap();
    let named = |c: &ClientHandle| {
        c.workspaces()
            .unwrap()
            .iter()
            .any(|w| w.name == "Night Owls")
    };
    assert!(named(&alice));
    assert!(eventually(T, || async { named(&bob) }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_you_choose_for_yourself_goes_first_and_reaches_nobody(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ws = env.s.ws_a;
    let sent = alice.send_look_picture(ws, LookPlace::Icon, icon()).await;
    let look = LookDto {
        colour: Some(ProfileColour::Rose),
        icon: IconDto::Picture {
            picture: sent.unwrap(),
        },
        ..LookDto::default()
    };
    alice.set_look(ws, look.clone(), 0).await.unwrap();
    assert!(eventually(T, || async { bob.look_for_you(ws) == look }).await);

    let own = OwnLook {
        colour: Some(ProfileColour::Teal),
        hides_picture: true,
        ..OwnLook::default()
    };
    bob.set_own_look(ws, own).unwrap();
    let seen = bob.look_for_you(ws);
    assert_eq!(seen.colour, Some(ProfileColour::Teal));
    assert_eq!(seen.icon, IconDto::Name);
    assert_eq!(bob.look(ws), look, "what it is stays known");
    assert_eq!(alice.look_for_you(ws), look);

    // Theirs to change meanwhile: your colour still goes first.
    let letters = IconDto::Letters {
        letters: "GG".into(),
    };
    let next = LookDto {
        icon: letters.clone(),
        ..look
    };
    alice.set_look(ws, next, 1).await.unwrap();
    assert!(eventually(T, || async { bob.look_for_you(ws).icon == letters }).await);
    assert_eq!(bob.look_for_you(ws).colour, Some(ProfileColour::Teal));
    bob.set_own_look(ws, OwnLook::default()).unwrap();
    assert_eq!(bob.look_for_you(ws).colour, Some(ProfileColour::Rose));

    // Its banner: away for this one, or for all of them.
    let drawn = LookDto {
        banner: BannerDto::Drawn,
        ..bob.look(ws)
    };
    alice.set_look(ws, drawn, 2).await.unwrap();
    let sees = || bob.look_for_you(ws).banner;
    assert!(eventually(T, || async { sees() == BannerDto::Drawn }).await);
    let without = OwnLook {
        hides_banner: true,
        ..OwnLook::default()
    };
    bob.set_own_look(ws, without).unwrap();
    assert_eq!(sees(), BannerDto::None);
    bob.set_own_look(ws, OwnLook::default()).unwrap();
    let none = LooksShown {
        hides_banners: true,
        ..LooksShown::default()
    };
    bob.set_looks_shown(none).unwrap();
    assert_eq!(sees(), BannerDto::None);
    assert_eq!(bob.look(ws).banner, BannerDto::Drawn);
    bob.set_looks_shown(LooksShown::default()).unwrap();
    assert_eq!(sees(), BannerDto::Drawn);
}

/// Whatever a server sends: one that's damaged isn't shown, just downloaded or kept before.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_damaged_picture_isnt_shown(pool: PgPool) {
    let env = Env::new(pool.clone()).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let send = async || {
        let sent = alice.send_look_picture(env.s.ws_a, LookPlace::Icon, icon());
        sent.await.unwrap()
    };
    let (good, bad) = (send().await, send().await);
    let kept = alice.look_picture_file(good).await.unwrap();
    std::fs::write(
        kept.with_file_name(format!("look-{bad}")),
        cut_off(Kind::Gif),
    )
    .unwrap();
    let shown = alice.look_picture_file(bad).await;
    assert!(matches!(shown, Err(ClientError::NotShown)), "kept before");

    std::fs::write(env.state.objects.path(&bad.to_string()), cut_off(Kind::Gif)).unwrap();
    sqlx::query("UPDATE look_pictures SET size = $2 WHERE id = $1")
        .bind(bad.as_uuid())
        .bind(cut_off(Kind::Gif).len() as i64)
        .execute(&pool)
        .await
        .unwrap();
    let look = LookDto {
        icon: IconDto::Picture { picture: bad },
        ..LookDto::default()
    };
    let version = alice.look_page(env.s.ws_a).await.unwrap().version;
    alice.set_look(env.s.ws_a, look, version).await.unwrap();
    let shown = bob.look_picture_file(bad).await;
    assert!(matches!(shown, Err(ClientError::NotShown)), "downloaded");
}
