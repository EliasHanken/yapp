//! Trying out a role, against the real server: you see what someone with it would, nothing
//! you do meanwhile gets there or waits to, and it's all back after.

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::cache::DeliveryState;
use yapp_client_core::{ClientError, ClientHandle, ConnectionState, SendOptions};
use yapp_domain::{ChannelKind, Level, Power, Role, RoleIcon, Standing, Switch, Switches};
use yapp_protocol::roles::CreateRoleRequest;

fn channels(c: &ClientHandle, kind: ChannelKind) -> usize {
    let all = c.workspaces().unwrap();
    let channels = all.iter().flat_map(|w| &w.channels);
    channels.filter(|c| c.kind == kind).count()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn you_see_what_they_would_and_nothing_you_do_counts(pool: PgPool) {
    let env = Env::new(pool.clone()).await;
    let alice = env.client("alice").await;
    let there = || async { alice.connection() == ConnectionState::Online };
    assert!(eventually(support::PATIENCE, there).await);
    let (ws, general) = (env.s.ws_a, env.s.a_general);
    let standing = |c: &ClientHandle| {
        let all = c.workspaces().unwrap();
        all.into_iter().find(|w| w.id == ws).unwrap().standing
    };
    let (yours, private) = (standing(&alice), channels(&alice, ChannelKind::Private));
    assert!(private > 0 && yours.level() == Level::Owner);
    let messages = async || -> i64 {
        let count = sqlx::query_scalar("SELECT count(*) FROM messages WHERE channel_id = $1");
        count
            .bind(general.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    let before = messages().await;
    assert!(alice.may_start_rooms(ws));

    let helper = Switches::of(&[Switch::TimeOut]);
    let helper = Standing::said(Role::Member, Level::Staff, helper);
    alice.try_out(ws, helper, Vec::new());
    assert_eq!(standing(&alice), helper);
    assert!(alice.may_start_rooms(ws), "everyone may");
    assert!(alice.may_make_events(ws), "everyone may");
    assert!(alice.is_trying_out() && !standing(&alice).may(Power::ManageRoles));
    assert_eq!(channels(&alice, ChannelKind::Private), 0);
    assert!(channels(&alice, ChannelKind::Public) > 0);
    let role = CreateRoleRequest {
        name: "Host".into(),
        icon: RoleIcon::Smile,
        colour: None,
        mentionable: false,
        switches: Vec::new(),
    };
    let refused = alice.create_role(ws, &role).await;
    assert!(
        matches!(refused, Err(ClientError::Refused(_))),
        "{refused:?}"
    );
    let refused = alice.send_message(general, "hello").await;
    assert!(
        matches!(refused, Err(ClientError::Refused(_))),
        "{refused:?}"
    );
    let refused = alice.create_section(ws, "Work").await;
    assert!(matches!(refused, Err(ClientError::Refused(_))));
    // What shows on the click otherwise doesn't look done either.
    let mutes = alice.set_muted(general, true);
    let all = alice.workspaces().unwrap();
    assert!(!all.iter().flat_map(|w| &w.channels).any(|c| c.muted));
    assert!(matches!(mutes.await, Err(ClientError::Refused(_))));
    let message = yapp_domain::MessageId::new();
    let pins = alice.pin_message(general, message, true);
    let saves = alice.save_message(general, message, true);
    assert!(!alice.is_pinned(general, message) && !alice.is_saved(message));
    assert!(matches!(pins.await, Err(ClientError::Refused(_))));
    assert!(matches!(saves.await, Err(ClientError::Refused(_))));
    let follows = alice.set_thread_following(general, message, true);
    assert!(!alice.follows_thread(message));
    assert!(matches!(follows.await, Err(ClientError::Refused(_))));
    let refused = alice.retry(1).await;
    assert!(
        matches!(refused, Err(ClientError::Refused(_))),
        "{refused:?}"
    );
    alice.roles(ws).await.expect("looking is fine");

    alice.stop_trying_out();
    assert_eq!(standing(&alice), yours);
    assert_eq!(channels(&alice, ChannelKind::Private), private);
    let roles = alice.roles(ws).await.unwrap();
    assert!(roles.iter().all(|r| r.name != "Host"));
    alice.send_message(general, "back").await.unwrap();
    let sent = || async { messages().await > before };
    assert!(eventually(support::PATIENCE, sent).await);
    assert_eq!(messages().await, before + 1, "nothing had waited");
}

/// What you wrote before is yours: it waits, and goes as soon as you stop.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_was_held_for_undo_waits_until_you_stop(pool: PgPool) {
    let env = Env::new(pool.clone()).await;
    let alice = env.client("alice").await;
    let there = || async { alice.connection() == ConnectionState::Online };
    assert!(eventually(support::PATIENCE, there).await);
    let options = SendOptions {
        hold: Some(Duration::from_secs(3)),
        ..SendOptions::default()
    };
    let queued = alice.send_with(env.s.a_general, "before", Vec::new(), options);
    let key = queued.await.unwrap().message;
    alice.try_out(env.s.ws_a, Standing::built_in(Role::Member), Vec::new());
    tokio::time::sleep(Duration::from_secs(6)).await;
    let state = || alice.sent_message(key).unwrap().unwrap().state;
    assert_eq!(state(), DeliveryState::Pending);

    alice.stop_trying_out();
    let went = || async { state() == DeliveryState::Sent };
    // Left alone, the outbox looks again only after a minute.
    assert!(
        eventually(Duration::from_secs(20), went).await,
        "by stopping"
    );
}

/// Where the workspace keeps rooms and events to moderators, someone without that isn't
/// shown them, though you may.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_only_moderators_may_isnt_offered_to_others(pool: PgPool) {
    let env = Env::new(pool.clone()).await;
    let ws = env.s.ws_a;
    let kept = "UPDATE workspaces SET room_makers = 'moderators', event_makers = 'moderators' \
                WHERE id = $1";
    (sqlx::query(kept).bind(ws.as_uuid()).execute(&pool))
        .await
        .unwrap();
    let alice = env.client("alice").await;
    let may = |as_who: &str, rooms: bool, events: bool| {
        let now = (alice.may_start_rooms(ws), alice.may_make_events(ws));
        assert_eq!(now, (rooms, events), "{as_who}");
    };
    let there = || async { alice.may_start_rooms(ws) && alice.may_make_events(ws) };
    assert!(eventually(support::PATIENCE, there).await);
    alice.try_out(ws, Standing::built_in(Role::Member), Vec::new());
    may("a member", false, false);
    let host = Switches::of(&[Switch::HostRooms]);
    alice.try_out(
        ws,
        Standing::said(Role::Member, Level::Staff, host),
        Vec::new(),
    );
    may("a host", true, false);
    alice.stop_trying_out();
    may("yourself", true, true);
}
