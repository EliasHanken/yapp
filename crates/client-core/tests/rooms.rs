//! Temporary voice rooms in the app's core (`rooms.v1`,
//! docs/plans/2026-12-22-temporary-rooms.md), against the real server: a member makes one
//! and joins it, everyone's list has it and loses it, and only its maker's app knows it
//! as theirs.

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually, server_config};
use yapp_client_core::cache::Timeline;
use yapp_client_core::{ClientError, ClientHandle, ConnectionState, SearchScope};
use yapp_domain::{
    ChannelId, ChannelKind, ChannelMedium, ClientMessageId, MessageBody, RoomMakers,
};
use yapp_protocol::rooms::RoomSettingsDto;

async fn online(c: &ClientHandle) {
    assert!(
        eventually(support::PATIENCE, || async {
            c.connection() == ConnectionState::Online
        })
        .await
    );
}

fn name_of(c: &ClientHandle, channel: ChannelId) -> Option<String> {
    let all = c.workspaces().unwrap();
    let mut channels = all.into_iter().flat_map(|w| w.channels);
    channels.find(|ch| ch.id == channel).map(|ch| ch.name)
}

async fn sees(c: &ClientHandle, channel: ChannelId, there: bool) {
    let ok = eventually(support::PATIENCE, || async {
        name_of(c, channel).is_some() == there
    });
    assert!(ok.await, "{}", if there { "listed" } else { "gone" });
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_room_comes_and_goes_in_everyones_list(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ws = env.s.ws_a;
    assert!(bob.server_has_rooms() && bob.may_start_rooms(ws));
    assert_eq!(bob.my_room(ws), None);

    let room = bob.start_room(ws, false).await.unwrap();
    assert_eq!(name_of(&bob, room).as_deref(), Some("bobs-room"));
    assert_eq!(bob.my_room(ws), Some(room));
    assert_eq!(bob.room(room).unwrap().made_by, Some(bob.user_id()));
    assert!(bob.room(env.s.a_general).is_none(), "a channel that stays");
    bob.join_voice(room).await.unwrap();

    sees(&alice, room, true).await;
    assert_eq!(alice.my_room(ws), None, "bob's, not alice's");
    let there = eventually(support::PATIENCE, || async {
        alice.voice_in(room).len() == 1
    });
    assert!(there.await, "who's in it");

    bob.rename_room(room, "movie-night").await.unwrap();
    assert_eq!(name_of(&bob, room).as_deref(), Some("movie-night"));
    let renamed = eventually(support::PATIENCE, || async {
        name_of(&alice, room).as_deref() == Some("movie-night")
    });
    assert!(renamed.await, "for alice too");
    let draft = Timeline::Channel(room);
    alice.save_draft(draft, "coming").await.unwrap();
    let held = yapp_client_core::SendOptions {
        hold: Some(Duration::from_secs(60)),
        ..Default::default()
    };
    let sent = alice.send_with(room, "oops", Vec::new(), held).await;
    let sent = sent.unwrap().message;

    bob.end_room(room).await.unwrap();
    assert_eq!(bob.my_room(ws), None);
    assert_eq!(name_of(&bob, room), None);
    let out = eventually(support::PATIENCE, || async {
        bob.my_voice_channel().is_none()
    });
    assert!(out.await, "out of it");
    sees(&alice, room, false).await;
    assert!(alice.room(room).is_none());
    assert!(alice.was_room(room), "still known for what it was");
    assert!(!alice.was_room(env.s.a_general));
    assert_eq!(alice.draft(draft).unwrap(), "", "nothing of it is kept");
    // Except to say what wasn't sent there.
    let [unsent] = &alice.take_unsent(|c| c == env.s.a_general)[..] else {
        panic!("one room went")
    };
    assert_eq!(unsent.name, "movie-night");
    assert_eq!(unsent.messages[0].text, "oops");
    assert_eq!(unsent.drafts, [(draft, "coming".to_owned())]);
    let undone = alice.take_back(room, sent).await.unwrap();
    assert_eq!(undone, yapp_client_core::TakeBack::ChannelGone);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_empty_one_leaves_the_list_by_itself(pool: PgPool) {
    let config = yapp_server::app::Config {
        room_empty_for: Duration::from_millis(600),
        rooms_every: Duration::from_millis(50),
        ..server_config()
    };
    let env = Env::with_config(pool, config).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    // It can't end before the test lets go of this lock.
    for sql in [
        "CREATE FUNCTION linger() RETURNS trigger LANGUAGE plpgsql \
         AS 'BEGIN PERFORM pg_advisory_xact_lock(1); RETURN OLD; END'",
        "CREATE TRIGGER linger BEFORE DELETE ON channels FOR EACH ROW EXECUTE FUNCTION linger()",
    ] {
        sqlx::query(sql).execute(&env.pool).await.unwrap();
    }
    let mut held = env.pool.begin().await.unwrap();
    let lock = sqlx::query("SELECT pg_advisory_xact_lock(1)");
    lock.execute(&mut *held).await.unwrap();
    let room = bob.start_room(env.s.ws_a, false).await.unwrap();
    sees(&alice, room, true).await;
    held.commit().await.unwrap();
    sees(&alice, room, false).await;
    sees(&bob, room, false).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn admins_set_who_makes_them_and_the_app_follows(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ws = env.s.ws_a;
    assert!(matches!(
        bob.room_settings(ws).await,
        Err(ClientError::Forbidden)
    ));
    let mut settings = alice.room_settings(ws).await.unwrap();
    assert_eq!(settings.who, RoomMakers::Everyone);
    settings.who = RoomMakers::Moderators;
    let kept: RoomSettingsDto = alice.set_room_settings(ws, settings).await.unwrap();
    assert_eq!(kept, settings);
    let off = eventually(support::PATIENCE, || async { !bob.may_start_rooms(ws) });
    assert!(off.await, "the button goes");
    assert!(matches!(
        bob.start_room(ws, false).await,
        Err(ClientError::Forbidden)
    ));

    let room = alice.start_room(ws, true).await.unwrap();
    let all = alice.workspaces().unwrap();
    let mut channels = all.iter().flat_map(|w| &w.channels);
    let private = channels.find(|c| c.id == room).unwrap();
    assert_eq!(private.kind, ChannelKind::Private);
}

/// Anyone may give a room a channel's name.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn searching_in_a_name_means_the_channel_before_a_room(pool: PgPool) {
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    // The room's workspace comes first in the list.
    let room = bob.start_room(env.s.ws_a, false).await.unwrap();
    let later = bob.create_workspace("Zoo").await.unwrap();
    let (kind, medium) = (ChannelKind::Public, ChannelMedium::Text);
    let plans = bob.create_channel(later, "plans", kind, medium).await;
    let plans = plans.unwrap();
    for channel in [room, plans] {
        let (key, body) = (ClientMessageId::new(), MessageBody::parse("the plan"));
        yapp_server::messaging::post_message(&env.pool, env.s.bob, channel, key, body.unwrap())
            .await
            .unwrap();
    }
    let find = async |query: &str| {
        let found = bob.search_messages(query, SearchScope::default(), None);
        let messages = found.await.unwrap().messages;
        messages.iter().map(|m| m.channel_id).collect::<Vec<_>>()
    };
    assert_eq!(find("plan in:bobs-room").await, [room], "a name of its own");
    bob.rename_room(room, "plans").await.unwrap();
    assert_eq!(find("plan in:plans").await, [plans]);
}
