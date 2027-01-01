//! Every door into a channel: each route that reads it, writes in it or lists what's in it,
//! for the tests that shut someone out. Included with `#[path]`, next to `support/voice.rs`,
//! whose `ask` it uses.
#![allow(dead_code)]

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;
use yapp_domain::{ChannelId, ClientMessageId, MessageId};
use yapp_protocol::channel_events::EventDto;
use yapp_protocol::http::{AttachmentDto, MessageDto};

use super::support::{Ctx, day_ahead};

/// The lists something in the channel is in, and what each answer calls them.
const LISTS: [(&str, &str); 5] = [
    ("/v1/search?q=zebra", "messages"),
    ("/v1/inbox", "items"),
    ("/v1/account/saved", "messages"),
    ("/v1/reminders", "reminders"),
    ("/v1/events", "events"),
];

pub struct Doors(Vec<(Method, String, Value)>);

impl Doors {
    /// The doors to `here`, a channel `alice` and `bob` can both read and pin in, and to the
    /// voice room `lounge`; `elsewhere` is one bob keeps. Going through them all as bob puts
    /// something of `here` in each of the [`LISTS`]. His app has to be connected.
    pub async fn of(
        c: &Ctx,
        (alice, bob): (&str, &str),
        here: ChannelId,
        elsewhere: ChannelId,
        lounge: ChannelId,
    ) -> Doors {
        let r = (c.http)
            .post(c.url(&format!("/v1/channels/{here}/attachments")))
            .query(&[("name", "notes.txt")])
            .bearer_auth(alice)
            .body("a file")
            .send()
            .await
            .unwrap();
        let file: AttachmentDto = r.json().await.unwrap();
        let said = json!({ "body": "@bob the zebra file", "attachment_ids": [file.id] });
        let said = c.says_this(alice, here, said).await;
        let mine = c.says_this(bob, here, json!({ "body": "my zebra" })).await;
        let reply = json!({ "body": "in a thread", "thread_root": said.id });
        c.says_this(alice, here, reply).await;
        let poll = json!({ "question": "Which?", "options": ["this", "that"] });
        let poll = c
            .says_this(alice, here, json!({ "body": "", "poll": poll }))
            .await;
        let option = poll.poll.as_ref().unwrap().options[0].id;
        let evening = an_evening();
        let event = c.holds_event(alice, here, evening.clone()).await;
        let bobs = c.holds_event(bob, here, evening.clone()).await;
        let key = ClientMessageId::new;
        let game = a_game(c).await;
        let ask = json!({ "client_message_id": key(), "game_id": game });
        let path = format!("/v1/channels/{here}/play-cards");
        let play = c.ask(alice, Method::POST, &path, &ask).await;
        let play: MessageDto = play.json().await.unwrap();
        let nearby = c
            .says_this(bob, elsewhere, json!({ "body": "nearby" }))
            .await;
        let later = format!("{}T12:00:00Z", day_ahead());

        let (at, m) = (format!("/v1/channels/{here}"), said.id);
        let day = day_ahead();
        let forward = |from: ChannelId, message: MessageId| json!({ "client_message_id": key(), "channel_id": from, "message_id": message });
        let doors = vec![
            (Method::GET, format!("{at}/messages"), json!({})),
            (
                Method::POST,
                format!("{at}/messages"),
                json!({ "client_message_id": key(), "body": "hi" }),
            ),
            (
                Method::PATCH,
                format!("{at}/messages/{}", mine.id),
                json!({ "body": "mine, edited" }),
            ),
            (Method::GET, format!("{at}/members"), json!({})),
            (Method::PUT, format!("{at}/read"), json!({ "seq": 1 })),
            (Method::PUT, format!("{at}/unread"), json!({ "from": 1 })),
            (Method::POST, format!("{at}/typing"), json!({})),
            (Method::PUT, format!("{at}/mute"), json!({})),
            (Method::PUT, format!("{at}/place"), json!({})),
            (
                Method::PUT,
                format!("/v1/channels/{elsewhere}/place"),
                json!({ "before": here }),
            ),
            (Method::GET, format!("{at}/pins"), json!({})),
            (Method::GET, format!("{at}/files-and-links"), json!({})),
            (Method::GET, format!("{at}/commands"), json!({})),
            (Method::GET, format!("{at}/widgets"), json!({})),
            (Method::GET, format!("{at}/panels"), json!({})),
            (
                Method::PUT,
                format!("{at}/messages/{m}/reactions/%F0%9F%91%8D"),
                json!({}),
            ),
            (Method::PUT, format!("{at}/messages/{m}/pin"), json!({})),
            (Method::PUT, format!("{at}/messages/{m}/saved"), json!({})),
            (
                Method::PUT,
                format!("{at}/messages/{m}/reminder"),
                json!({ "remind_at": later }),
            ),
            (Method::GET, format!("{at}/threads/{m}/messages"), json!({})),
            (Method::PUT, format!("{at}/threads/{m}/follow"), json!({})),
            (
                Method::PUT,
                format!("{at}/threads/{m}/read"),
                json!({ "seq": 1 }),
            ),
            (
                Method::PUT,
                format!("{at}/messages/{}/poll/votes/{option}", poll.id),
                json!({}),
            ),
            (
                Method::GET,
                format!("{at}/messages/{}/poll/voters", poll.id),
                json!({}),
            ),
            (
                Method::POST,
                format!("{at}/play-cards"),
                json!({ "client_message_id": key(), "game_id": game }),
            ),
            (
                Method::POST,
                format!("{at}/messages/{}/play", play.id),
                json!({}),
            ),
            (
                Method::POST,
                format!("{at}/scheduled"),
                json!({ "client_message_id": key(), "body": "hi", "send_at": later }),
            ),
            (
                Method::POST,
                format!("{at}/forwards"),
                forward(elsewhere, nearby.id),
            ),
            (
                Method::POST,
                format!("/v1/channels/{elsewhere}/forwards"),
                forward(here, mine.id),
            ),
            (
                Method::POST,
                format!("{at}/attachments?name=a.txt"),
                json!({}),
            ),
            (
                Method::GET,
                format!("/v1/attachments/{}", file.id),
                json!({}),
            ),
            (
                Method::POST,
                "/v1/reports".into(),
                json!({ "message": { "channel_id": here, "message_id": m }, "reason": "spam" }),
            ),
            (
                Method::POST,
                format!("{at}/events"),
                json!({ "client_message_id": key(), "event": evening }),
            ),
            (
                Method::GET,
                format!("{at}/events/{}/going/{day}", event.id),
                json!({}),
            ),
            (
                Method::PUT,
                format!("{at}/events/{}/going/{day}", event.id),
                json!({ "going": true, "starts_at": format!("{day}T18:00:00Z") }),
            ),
            (
                Method::PUT,
                format!("{at}/events/{}/interest", event.id),
                json!({ "interested": true }),
            ),
            (
                Method::PUT,
                format!("{at}/events/{}", bobs.id),
                json!({ "version": bobs.version, "event": evening }),
            ),
            (
                Method::POST,
                format!("{at}/events/{}/cancel", bobs.id),
                json!({}),
            ),
            (
                Method::PUT,
                format!("/v1/channels/{lounge}/voice"),
                json!({}),
            ),
        ];
        Doors(doors)
    }

    pub async fn are_open(&self, c: &Ctx, token: &str) {
        let closed = self
            .other_than(c, token, |answer| answer.is_success())
            .await;
        assert!(closed.is_empty(), "{closed:#?}");
        for (path, key) in LISTS {
            assert_ne!(found(c, token, path, key).await, 0, "before: {path}");
        }
    }

    /// As if there were no such channel, for each of them.
    pub async fn are_shut(&self, c: &Ctx, token: &str) {
        let shut = |answer| answer == StatusCode::NOT_FOUND;
        let still_open = self.other_than(c, token, shut).await;
        assert!(still_open.is_empty(), "{still_open:#?}");
        for (path, key) in LISTS {
            assert_eq!(found(c, token, path, key).await, 0, "{path}");
        }
    }

    /// Each door that doesn't answer as `wanted`.
    async fn other_than(
        &self,
        c: &Ctx,
        token: &str,
        wanted: fn(StatusCode) -> bool,
    ) -> Vec<String> {
        let mut other = Vec::new();
        for (method, path, body) in &self.0 {
            let r = c.ask(token, method.clone(), path, body).await;
            let status = r.status();
            if !wanted(status) {
                other.push(format!("{method} {path}: {status} {:?}", r.text().await));
            }
        }
        other
    }
}

/// A game on the server's list.
async fn a_game(c: &Ctx) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO games (id, name, maker, version, licence, kind, by_keyboard, package, size, \
             digest) \
         VALUES (gen_random_uuid(), 'Zebras', 'Ada', '1', 'MIT', 'web', true, gen_random_uuid(), \
             1, repeat('0f', 32)) RETURNING id",
    )
    .fetch_one(&c.pool)
    .await
    .unwrap()
}

async fn found(c: &Ctx, token: &str, path: &str, key: &str) -> usize {
    let answer = c.ask(token, Method::GET, path, &json!({})).await;
    assert_eq!(answer.status(), StatusCode::OK, "{path}");
    let answer: Value = answer.json().await.unwrap();
    let list = answer[key].as_array();
    list.unwrap_or_else(|| panic!("{path}: {answer}")).len()
}

/// What an event is made of, on [`day_ahead`].
pub fn an_evening() -> Value {
    json!({
        "name": "Zebra evening",
        "starts": { "day": day_ahead().to_string(), "clock": "18:00", "zone": "Etc/UTC" },
        "minutes": 60,
    })
}

impl Ctx {
    /// `token` makes an event in `ch`.
    pub async fn holds_event(&self, token: &str, ch: ChannelId, event: Value) -> EventDto {
        let body = json!({ "client_message_id": ClientMessageId::new(), "event": event });
        let path = format!("/v1/channels/{ch}/events");
        let r = self.ask(token, Method::POST, &path, &body).await;
        assert_eq!(r.status(), StatusCode::CREATED, "{:?}", r.text().await);
        *r.json::<MessageDto>().await.unwrap().event.unwrap()
    }

    pub async fn says_this(&self, token: &str, ch: ChannelId, body: Value) -> MessageDto {
        let mut body = body;
        body["client_message_id"] = json!(ClientMessageId::new());
        let path = format!("/v1/channels/{ch}/messages");
        let r = self.ask(token, Method::POST, &path, &body).await;
        assert_eq!(r.status(), StatusCode::CREATED, "{:?}", r.text().await);
        r.json().await.unwrap()
    }
}
