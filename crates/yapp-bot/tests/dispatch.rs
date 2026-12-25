//! Routing and at-least-once: commands, buttons (on messages and in widgets) and selects
//! reach their handlers by name and route; a webhook replayed inside the replay window
//! runs once; a failed handler answers 500 and runs again on the retry.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use yapp_bot::types::{DeliveryId, EventEnvelope};
use yapp_bot::webhook::sign;
use yapp_bot::{
    Bot, BotToken, Client, Dispatched, Error, WebhookRequest, WebhookSecret, WebhookVerifier,
};

fn golden(name: &str) -> EventEnvelope {
    let path = format!(
        "{}/../protocol/tests/golden/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut e: EventEnvelope =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    e.delivery_id = DeliveryId::new();
    e
}

fn client() -> Client {
    // Nothing listens on port 9; these handlers never call the API.
    Client::new(
        "http://127.0.0.1:9",
        BotToken::new("yapp_b_dispatch-test").unwrap(),
    )
    .unwrap()
}

type Log = Arc<Mutex<Vec<String>>>;

fn recording_bot(log: &Log) -> Bot {
    let note = |log: &Log, what: &'static str| {
        let log = Arc::clone(log);
        move |i: yapp_bot::Interaction| {
            let log = Arc::clone(&log);
            async move {
                log.lock()
                    .unwrap()
                    .push(format!("{what} {}{}", i.text(), i.custom_data()));
                Ok(())
            }
        }
    };
    let events = Arc::clone(log);
    Bot::new(client())
        .command("poll", note(log, "command"))
        .button("vote", note(log, "button"))
        .select("pick", note(log, "select"))
        .on_event(move |_c, e| {
            let events = Arc::clone(&events);
            async move {
                events
                    .lock()
                    .unwrap()
                    .push(format!("event {}", e.event.type_name()));
                Ok(())
            }
        })
}

#[tokio::test]
async fn interactions_reach_their_routes_and_other_events_the_fallback() {
    let log = Log::default();
    let bot = recording_bot(&log);
    for name in [
        "event_interaction_command",
        "event_interaction_button",
        "event_interaction_widget_button",
        "event_message_created",
    ] {
        assert_eq!(
            bot.dispatch(golden(name)).await.unwrap(),
            Dispatched::Handled
        );
    }
    let log = log.lock().unwrap().clone();
    assert_eq!(log[0], "command Lunch? | Pizza | Sushi");
    assert!(log[1].starts_with("button "), "{log:?}");
    assert_eq!(
        log[2], "button pizza",
        "widget buttons route like message buttons"
    );
    assert_eq!(log[3], "event message.created");
}

/// `name`'s golden event with `change` made to its JSON: what a newer server sends.
fn newer(name: &str, change: impl FnOnce(&mut serde_json::Value)) -> EventEnvelope {
    let mut v = serde_json::to_value(golden(name)).unwrap();
    change(&mut v);
    serde_json::from_value(v).unwrap()
}

#[tokio::test]
async fn events_and_interactions_a_newer_server_sends_go_to_the_fallback() {
    let log = Log::default();
    let bot = recording_bot(&log);
    let event = newer("event_app_installed", |v| {
        v["type"] = "channel.created".into()
    });
    assert_eq!(bot.dispatch(event).await.unwrap(), Dispatched::Handled);
    let click = newer("event_interaction_button", |v| {
        v["data"]["kind"] = "modal_submit".into();
    });
    assert_eq!(bot.dispatch(click).await.unwrap(), Dispatched::Handled);
    assert_eq!(
        *log.lock().unwrap(),
        ["event unknown", "event interaction"],
        "no route claims them"
    );

    // With no fallback, an unknown event is ignored, which still acknowledges it.
    let plain = Bot::new(client());
    let event = newer("event_app_installed", |v| {
        v["type"] = "channel.created".into()
    });
    assert_eq!(plain.dispatch(event).await.unwrap(), Dispatched::Ignored);
}

#[tokio::test]
async fn a_replayed_webhook_runs_once_and_a_failed_one_runs_again() {
    let secret = WebhookSecret::new("yapp_whsec_dispatch").unwrap();
    let verifier = WebhookVerifier::new(secret.clone());
    let runs = Arc::new(Mutex::new(0_u32));
    let count = Arc::clone(&runs);
    let bot = Bot::new(client()).on_event(move |_c, _e| {
        let count = Arc::clone(&count);
        async move {
            let mut n = count.lock().unwrap();
            *n += 1;
            if *n == 1 {
                Err(Error::Network("first try fails".into()))
            } else {
                Ok(())
            }
        }
    });

    let body = serde_json::to_vec(&golden("event_message_created")).unwrap();
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let ts = now.to_string();
    let sig = sign(&secret, now, &body);
    let request = WebhookRequest {
        timestamp: Some(&ts),
        signature: Some(&sig),
        body: &body,
    };

    assert_eq!(bot.handle_webhook(&verifier, &request).await, 500, "failed");
    assert_eq!(
        bot.handle_webhook(&verifier, &request).await,
        200,
        "retried"
    );
    assert_eq!(
        bot.handle_webhook(&verifier, &request).await,
        200,
        "replayed"
    );
    assert_eq!(*runs.lock().unwrap(), 2, "the replay didn't run");

    let forged = WebhookRequest {
        signature: Some("v1=0000"),
        ..request
    };
    assert_eq!(bot.handle_webhook(&verifier, &forged).await, 401);
}

#[tokio::test]
async fn buttons_nobody_named_have_a_handler_of_their_own() {
    let log = Log::default();
    let others = Arc::clone(&log);
    let bot = recording_bot(&log).other_buttons(move |i| {
        others
            .lock()
            .unwrap()
            .push(format!("other {}", i.custom_data()));
        async { Ok(()) }
    });
    for name in [
        "event_interaction_button",
        "event_interaction_widget_button",
    ] {
        for route in ["vote", "wave"] {
            let mut event = serde_json::to_value(golden(name)).unwrap();
            let custom_id = &mut event["data"]["custom_id"];
            assert!(custom_id.is_string());
            *custom_id = format!("{route}:1").into();
            bot.dispatch(serde_json::from_value(event).unwrap())
                .await
                .unwrap();
        }
    }
    let log = log.lock().unwrap();
    assert_eq!(*log, ["button 1", "other 1", "button 1", "other 1"]);
}
