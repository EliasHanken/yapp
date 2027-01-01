//! A private voice room stays private: what the bot says of it is in the room's own chat, or only
//! for the one who asked. A scripted server plays the bot API.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use yapp_bot::types::{AppId, DeliveryId, InstallationId, InteractionId, MessageId, WorkspaceId};
use yapp_bot::{BotToken, HearsVoice as _, VoiceNews};
use yapp_bot_voice::testing::Ears;

use super::*;

const ROOM: &str = "surprise party";
const SONG: &str = "Paper lanterns";

/// What was asked of the server: the first line and the JSON.
type Asked = Arc<Mutex<Vec<(String, Value)>>>;

/// How it is with the server.
type Is = Arc<Mutex<Being>>;

#[derive(Default)]
struct Being {
    /// Too many asked who is in a room.
    busy: bool,
    /// Somebody deleted the bot's messages.
    cards_gone: bool,
    /// Everybody sees the room where the bot may play.
    everyone: bool,
    /// Another room where it may play, which not everybody sees, has the same name.
    namesake: bool,
}

async fn read(tcp: &mut TcpStream) -> (String, Value) {
    let mut got = Vec::new();
    loop {
        let text = String::from_utf8_lossy(&got).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let lengths = head.lines().filter_map(|line| line.split_once(':'));
            let length = lengths
                .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map(|(_, n)| n.trim().parse().unwrap())
                .next();
            if body.len() >= length.unwrap_or(0) {
                let line = head.lines().next().unwrap_or_default().to_owned();
                return (line, serde_json::from_str(body).unwrap_or(Value::Null));
            }
        }
        let mut some = [0; 4096];
        let n = tcp.read(&mut some).await.unwrap();
        assert_ne!(n, 0, "closed early");
        got.extend_from_slice(&some[..n]);
    }
}

/// A server where the bot may play in `room` alone, and `inside` is in it.
async fn serve(listener: TcpListener, room: ChannelId, inside: UserId, asked: Asked, is: Is) {
    loop {
        let (mut tcp, _) = listener.accept().await.unwrap();
        let (line, body) = read(&mut tcp).await;
        let in_room = format!("/v1/bot/voice/{room}");
        let (status, answer) = if line.starts_with("GET /v1/bot/voice ") {
            let is = is.lock().unwrap();
            let named = |id, everyone| json!({ "channel_id": id, "name": ROOM, "anyone": true, "everyone": everyone });
            let mut rooms = vec![named(room, is.everyone)];
            rooms.extend(is.namesake.then(|| named(ChannelId::new(), false)));
            ("200 OK", json!({ "rooms": rooms }))
        } else if line.contains("/here") && is.lock().unwrap().busy {
            let error = json!({ "code": "rate_limited", "message": "too many" });
            ("429 Too Many Requests", json!({ "error": error }))
        } else if line.starts_with("PATCH ") && is.lock().unwrap().cards_gone {
            let error = json!({ "code": "not_found", "message": "no such message" });
            ("404 Not Found", json!({ "error": error }))
        } else if line.contains(&format!("{in_room}/here")) {
            let ids = body["ids"].as_array().unwrap().iter();
            let here: Vec<_> = ids.filter(|id| **id == json!(inside)).collect();
            ("200 OK", json!({ "ids": here }))
        } else if line.starts_with(&format!("PUT {in_room} ")) {
            // Only what plays: the place is the same.
            ("200 OK", json!({ "since": "2026-12-31T00:00:00Z" }))
        } else if line.starts_with(&format!("PUT {in_room}")) {
            let pass = json!({ "url": "ws://media.invalid", "token": "a pass" });
            (
                "201 Created",
                json!({ "since": "2026-12-31T00:00:00Z", "pass": pass }),
            )
        } else if line.contains("/v1/bot/voice/") {
            // Any other channel is no voice room, or one it can't see.
            let error = json!({ "code": "not_found", "message": "no such room" });
            ("404 Not Found", json!({ "error": error }))
        } else if line.starts_with("GET /v1/bot/me ") {
            let me = include_str!("../../../crates/protocol/tests/golden/app_bot_self.json");
            ("200 OK", serde_json::from_str(me).unwrap())
        } else {
            let message = json!({
                "id": MessageId::new(),
                "channel_id": room,
                "author": { "id": UserId::new(), "bot": true },
                "body": body["body"],
                "created_at": "2026-12-31T00:00:00Z",
            });
            match line.contains("/interactions/") {
                // Only that it was taken.
                true if body["body"].is_null() => ("200 OK", json!({})),
                true => ("200 OK", json!({ "message": message })),
                false => ("200 OK", message),
            }
        };
        asked.lock().unwrap().push((line, body));
        let answer = answer.to_string();
        let head = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\nconnection: close\r\n\
             content-length: {}\r\n\r\n",
            answer.len()
        );
        let _ = tcp.write_all((head + &answer).as_bytes()).await;
    }
}

/// The bot, which may play in one private room.
struct Trial {
    bot: Bot,
    music: Music,
    voice: Voice,
    asked: Asked,
    is: Is,
    room: ChannelId,
    inside: UserId,
    folder: PathBuf,
}

impl Drop for Trial {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

impl Trial {
    async fn new(name: &str, room_of_page: Option<&str>) -> Trial {
        Trial::with(name, room_of_page, Vec::new(), |_| {}).await
    }

    /// With `stations`, and what `more` puts into the folder.
    async fn with(
        name: &str,
        room_of_page: Option<&str>,
        stations: Vec<settings::Station>,
        more: impl FnOnce(&Path),
    ) -> Trial {
        let folder = format!("yapp-music-private-{name}-{}", std::process::id());
        let folder = std::env::temp_dir().join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(format!("{SONG}.wav")), silence()).unwrap();
        more(&folder);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let (room, inside, asked) = (ChannelId::new(), UserId::new(), Asked::default());
        let is = Is::default();
        let served = serve(listener, room, inside, Arc::clone(&asked), Arc::clone(&is));
        tokio::spawn(served);

        let client = Client::new(&server, BotToken::new("yapp_b_music-test").unwrap()).unwrap();
        let voice = Ears::default().voice(&client);
        let settings = Settings {
            folder: Some(folder.clone()),
            room: room_of_page.map(str::to_owned),
            stations,
        };
        let (bot, music) = made(client, &voice, settings).unwrap();
        Trial {
            bot,
            music,
            voice,
            asked,
            is,
            room,
            inside,
            folder,
        }
    }

    /// `who` does `what` in `channel`.
    async fn does(&self, who: UserId, channel: ChannelId, what: Value) {
        let soon = OffsetDateTime::now_utc() + Duration::from_secs(60);
        let mut data = json!({
            "interaction_id": InteractionId::new(),
            "channel_id": channel,
            "user": { "id": who, "username": "ada", "display_name": "Ada", "bot": false },
            "expires_at": soon.format(&Rfc3339).unwrap(),
        });
        let more = what.as_object().unwrap().clone();
        data.as_object_mut().unwrap().extend(more);
        let event = json!({
            "version": 1,
            "delivery_id": DeliveryId::new(),
            "app_id": AppId::new(),
            "installation_id": InstallationId::new(),
            "workspace_id": WorkspaceId::new(),
            "occurred_at": "2026-12-31T00:00:00Z",
            "type": "interaction",
            "data": data,
        });
        let event = serde_json::from_value(event).unwrap();
        self.bot.dispatch(event).await.unwrap();
    }

    /// Somebody in the room plays the song, in the room's own chat.
    async fn plays(&self) {
        self.does(self.inside, self.room, play(SONG)).await;
        let desk = self.music.jukebox.desk(self.room).unwrap();
        for _ in 0..200 {
            if desk.shown().now.is_some() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("it never played");
    }

    /// As the bot does when it stops.
    async fn over(self) {
        self.music.jukebox.leave().await;
    }

    /// The server says whether anybody is in the room, and listens.
    fn says(&self, anyone: bool, listened: bool) {
        self.voice.heard(VoiceNews::Room {
            channel: self.room,
            allowed: true,
            anyone,
            listened,
            everyone: false,
        });
    }

    /// What was asked since the last time.
    fn asked(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
}

/// A minute of nothing.
fn silence() -> Vec<u8> {
    let sound = vec![0; 48_000 * 2 * 60];
    let mut file = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
    file.extend(48_000_u32.to_le_bytes());
    file.extend(96_000_u32.to_le_bytes());
    file.extend(b"\x02\0\x10\0data");
    file.extend((sound.len() as u32).to_le_bytes());
    file.extend(sound);
    file
}

fn command(name: &str) -> Value {
    json!({ "kind": "command", "name": name, "text": "" })
}

fn play(what: &str) -> Value {
    json!({ "kind": "command", "name": "play", "text": what })
}

/// A press on the card.
fn on_card(button: &str) -> Value {
    json!({ "kind": "button", "message_id": MessageId::new(), "custom_id": button })
}

/// What was said in answer to commands and presses, and whether only to the one who asked.
fn said(asked: &[(String, Value)]) -> Vec<(String, bool)> {
    let answers = asked
        .iter()
        .filter(|(line, _)| line.contains("/interactions/"));
    let answers = answers.filter(|(_, body)| body["body"].is_string());
    answers
        .map(|(_, body)| {
            (
                body["body"].as_str().unwrap().to_owned(),
                body["ephemeral"] == true,
            )
        })
        .collect()
}

fn songs(folder: &Path, names: impl IntoIterator<Item = String>) {
    for name in names {
        std::fs::write(folder.join(format!("{name}.wav")), silence()).unwrap();
    }
}

/// Waits until `is` says yes, for at most this long. Whether it did.
async fn within(time: Duration, mut is: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + time;
    while !is() {
        if Instant::now() > end {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    true
}

fn press(button: &str, row: &str) -> Value {
    json!({ "kind": "widget_button", "widget_id": PANEL, "custom_id": button, "row": row })
}

/// Whether `text` tells of the room.
fn tells(text: &str) -> bool {
    text.contains(ROOM) || text.contains(SONG)
}

#[tokio::test]
async fn the_page_names_only_a_room_that_the_owner_named_and_everybody_sees() {
    // Not named, it isn't chosen either, though it's the only one; and a private one isn't shown,
    // also if it got the name later.
    for (name, of_page, everyone) in [("page", None, true), ("private", Some(ROOM), false)] {
        let trial = Trial::new(name, of_page).await;
        trial.is.lock().unwrap().everyone = everyone;
        trial.plays().await;
        nothing_on_the_page_tells(&trial).await;
        trial.over().await;
    }

    let trial = Trial::new("page-named", Some(ROOM)).await;
    trial.is.lock().unwrap().everyone = true;
    trial.plays().await;
    let shows = async || {
        let page = format!("{:?}", trial.music.page().await.unwrap());
        page.contains(ROOM) && page.contains(SONG)
    };
    assert!(shows().await);
    // A private one with the same name neither takes its place nor hides it.
    trial.is.lock().unwrap().namesake = true;
    assert!(shows().await);
    // And it may be closed later.
    trial.is.lock().unwrap().everyone = false;
    nothing_on_the_page_tells(&trial).await;
    trial.over().await;
}

/// Neither the page nor the answer to a press on it says anything of the room.
async fn nothing_on_the_page_tells(trial: &Trial) {
    let page = format!("{:?}", trial.music.page().await.unwrap());
    assert!(!tells(&page), "{page}");
    assert!(page.contains("Only a room that everybody"), "{page}");
    trial.asked();
    let elsewhere = ChannelId::new();
    for button in [page::PAUSE, page::SKIP, page::CHOOSE] {
        trial
            .does(trial.inside, elsewhere, press(button, "folder-0"))
            .await;
    }
    let asked = trial.asked();
    let answers = asked
        .iter()
        .filter(|(line, _)| line.contains("/interactions/"));
    let answers: Vec<_> = answers.map(|(_, body)| body).collect();
    assert_eq!(answers.len(), 3, "{asked:?}");
    for answer in answers {
        assert_eq!(answer["ephemeral"], true, "{answer}");
        assert!(!tells(&answer.to_string()), "{answer}");
    }
}

#[test]
fn a_stations_address_is_in_nothing_that_people_see() {
    let key = "never-shown-7b3e";
    let station = Arc::new(settings::Station {
        name: "Harbour FM".into(),
        address: format!("https://me:{key}@radio.example/{key}"),
        at_home: false,
    });
    let shelf = Shelf {
        library: Library::default(),
        stations: vec![Arc::clone(&station)],
        room: None,
    };
    let chosen = Chosen {
        tune: Tune::Station(station),
        by: UserId::new(),
    };
    let shown = jukebox::Shown {
        now: Some(jukebox::Now {
            number: 1,
            chosen: chosen.clone(),
            said: None,
            length: None,
            position: Duration::ZERO,
            paused: false,
            listened: true,
        }),
        next: vec![chosen],
        trouble: None,
    };
    let page = page::page(ROOM, Some(&shown), &shelf.choices());
    let seen = format!("{:?} {page:?} {}", page::card(&shown), shelf.names());
    assert!(seen.contains("Harbour FM") && !seen.contains(key), "{seen}");
    assert!(!format!("{shown:?}").contains(key));
}

#[tokio::test]
async fn the_card_of_a_private_room_is_in_its_own_chat_only() {
    let trial = Trial::new("card", None).await;
    trial.plays().await;
    // The card is the answer to /play, and changes where it is.
    for _ in 0..300 {
        let changed = |(line, _): &(String, Value)| line.starts_with("PATCH");
        if trial.asked.lock().unwrap().iter().any(changed) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let asked = trial.asked();
    let own = format!("/v1/bot/channels/{}/messages/", trial.room);
    let mut changed = 0;
    for (line, body) in &asked {
        if line.contains("/v1/bot/channels/") {
            assert!(line.contains(&own), "{line} {body}");
            changed += 1;
        }
    }
    assert!(changed > 0, "{asked:?}");
    trial.over().await;
}

#[tokio::test]
async fn who_isnt_in_a_private_room_learns_nothing_of_it_from_a_command() {
    let trial = Trial::new("commands", None).await;
    trial.plays().await;
    trial.asked();
    let (outsider, elsewhere) = (UserId::new(), ChannelId::new());
    // In another chat, somebody who is in the room too: others read along there.
    for (who, channel) in [
        (outsider, elsewhere),
        (trial.inside, elsewhere),
        (outsider, trial.room),
    ] {
        for name in ["play", "pause", "skip", "queue"] {
            trial.does(who, channel, command(name)).await;
        }
    }
    let asked = trial.asked();
    let answers = asked
        .iter()
        .filter(|(line, _)| line.contains("/interactions/"));
    let answers: Vec<_> = answers.map(|(_, body)| body).collect();
    assert_eq!(answers.len(), 12, "{asked:?}");
    for answer in answers {
        assert_eq!(answer["ephemeral"], true, "{answer}");
        assert!(!tells(&answer.to_string()), "{answer}");
    }
    assert!(!trial.music.jukebox.desk(trial.room).unwrap().is_paused());
    trial.over().await;
}

#[tokio::test]
async fn a_room_where_nobody_listens_is_left_with_its_queue() {
    let trial = Trial::new("unheard", None).await;
    trial.plays().await;
    trial.says(true, false);
    let desk = || trial.music.jukebox.desk(trial.room);
    let was = desk().unwrap();
    assert!(within(Duration::from_secs(4), || desk().is_none()).await);
    let left = || {
        let asked = trial.asked.lock().unwrap();
        asked
            .iter()
            .any(|(line, _)| line.starts_with("DELETE /v1/bot/voice/"))
    };
    assert!(within(Duration::from_secs(4), left).await);
    // Somebody listens again: it doesn't come back by itself.
    trial.says(true, true);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(desk().is_none());
    // The song ended after that, and the card still says why.
    let why = was.shown().trouble;
    assert_eq!(
        why.as_deref(),
        Some("Nobody listened, so the music stopped.")
    );
    // But when it's asked to.
    trial.plays().await;
    trial.over().await;
}

#[tokio::test]
async fn skip_is_for_the_song_it_was_pressed_for() {
    let trial = Trial::with("skip", None, Vec::new(), |folder| {
        songs(folder, ["Low tide".to_owned()]);
    })
    .await;
    trial.plays().await;
    trial.does(trial.inside, trial.room, play("low tide")).await;
    let desk = trial.music.jukebox.desk(trial.room).unwrap();
    let title = || desk.shown().now.map(|now| now.chosen.tune.title());
    trial
        .does(trial.inside, trial.room, on_card("skip:1"))
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(title().as_deref(), Some(SONG), "that was another song's");
    let card = serde_json::to_string(&page::card(&desk.shown()).components).unwrap();
    let (_, own) = card.split_once("\"skip").unwrap();
    let own = format!("skip{}", own.split_once('"').unwrap().0);
    // Two presses for the same song skip one.
    for _ in 0..2 {
        trial.does(trial.inside, trial.room, on_card(&own)).await;
    }
    let low_tide = || title().as_deref() == Some("Low tide");
    assert!(within(Duration::from_secs(2), low_tide).await, "{own}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(low_tide());
    trial.over().await;
}

#[tokio::test]
async fn a_skip_while_a_song_opens_counts() {
    let trial = Trial::with("opens", None, Vec::new(), |folder| {
        // Nothing, for so long that it takes a while to find no sound in it.
        let slow = std::fs::File::create(folder.join("Slow one.mp3")).unwrap();
        slow.set_len(200_000_000).unwrap();
    })
    .await;
    trial.does(trial.inside, trial.room, play("slow one")).await;
    trial.does(trial.inside, trial.room, play(SONG)).await;
    trial.does(trial.inside, trial.room, command("skip")).await;
    let desk = trial.music.jukebox.desk(trial.room).unwrap();
    let title = || desk.shown().now.map(|now| now.chosen.tune.title());
    let next = || title().as_deref() == Some(SONG);
    assert!(within(Duration::from_secs(20), next).await);
    assert_eq!(desk.shown().trouble, None, "it was skipped, not broken");
    trial.over().await;
}

#[tokio::test]
async fn one_person_cant_ask_for_everybody() {
    let trial = Trial::new("asks", None).await;
    trial.plays().await;
    trial.asked();
    let outsider = UserId::new();
    for _ in 0..20 {
        trial.does(outsider, trial.room, command("queue")).await;
        trial
            .does(outsider, ChannelId::new(), command("queue"))
            .await;
    }
    let asked = trial.asked();
    let asks = |of: UserId| {
        let ids = json!([of]);
        let here = asked.iter().filter(|(line, _)| line.contains("/here"));
        here.filter(|(_, body)| body["ids"] == ids).count()
    };
    assert!((1..=6).contains(&asks(outsider)), "{}", asks(outsider));
    assert!(said(&asked).iter().all(|(_, private)| *private));
    // Whoever is in the room is still heard.
    trial.does(trial.inside, trial.room, command("pause")).await;
    assert!(trial.music.jukebox.desk(trial.room).unwrap().is_paused());
    trial.over().await;
}

#[tokio::test]
async fn that_the_server_is_busy_has_its_own_words() {
    let trial = Trial::new("busy", None).await;
    trial.is.lock().unwrap().busy = true;
    trial.does(trial.inside, trial.room, play(SONG)).await;
    let said = said(&trial.asked());
    let [(words, true)] = said.as_slice() else {
        panic!("{said:?}")
    };
    assert!(
        words.contains("in a moment") && !words.contains("admin"),
        "{words}"
    );
}

#[tokio::test]
async fn a_deleted_card_comes_again_with_the_next_song() {
    let trial = Trial::new("deleted", None).await;
    trial.plays().await;
    trial.is.lock().unwrap().cards_gone = true;
    let desk = trial.music.jukebox.desk(trial.room).unwrap();
    trial.does(trial.inside, trial.room, command("pause")).await;
    assert!(within(Duration::from_secs(4), || !desk.has_card()).await);
    trial.is.lock().unwrap().cards_gone = false;
    trial.asked();
    trial.does(trial.inside, trial.room, play(SONG)).await;
    let said = said(&trial.asked());
    assert!(matches!(said.as_slice(), [(_, false)]), "{said:?}");
    trial.over().await;
}

#[tokio::test]
async fn the_queue_takes_the_card_along() {
    let trial = Trial::new("moves", None).await;
    trial.plays().await;
    trial.does(trial.inside, trial.room, command("queue")).await;
    let own = format!("DELETE /v1/bot/channels/{}/messages/", trial.room);
    let deleted = || {
        let asked = trial.asked.lock().unwrap();
        asked
            .iter()
            .filter(|(line, _)| line.starts_with(&own))
            .count()
    };
    assert!(within(Duration::from_secs(4), || deleted() == 1).await);
    assert!(trial.music.jukebox.desk(trial.room).unwrap().has_card());
    trial.over().await;
}

#[tokio::test]
async fn play_alone_asks_what_and_adds_nothing() {
    let trial = Trial::new("alone", None).await;
    for what in ["", " ", "???", "\u{200b}"] {
        trial.does(trial.inside, trial.room, play(what)).await;
        let said = said(&trial.asked());
        assert!(
            matches!(said.as_slice(), [(words, true)] if words.contains("/songs")),
            "{said:?}"
        );
        assert!(trial.music.jukebox.desk(trial.room).is_none(), "{what:?}");
    }
    // With something paused, it goes on.
    trial.plays().await;
    trial.does(trial.inside, trial.room, command("pause")).await;
    trial.does(trial.inside, trial.room, command("play")).await;
    assert!(!trial.music.jukebox.desk(trial.room).unwrap().is_paused());
    trial.over().await;
}

#[tokio::test]
async fn one_person_has_twenty_songs_waiting_at_most() {
    let trial = Trial::with("twenty", None, Vec::new(), |folder| {
        songs(folder, (0..30).map(|n| format!("Tide {n:02}")));
    })
    .await;
    trial.plays().await;
    let desk = trial.music.jukebox.desk(trial.room).unwrap();
    for _ in 0..2 {
        trial.does(trial.inside, trial.room, play("tide")).await;
        assert_eq!(desk.shown().next.len(), 20);
    }
    let said = said(&trial.asked());
    assert!(
        said.iter().any(|(words, _)| words == "Added: 20 songs."),
        "{said:?}"
    );
    let (last, private) = said.last().unwrap();
    assert!(*private && last.contains("20 songs waiting"), "{last}");
    trial.over().await;
}

#[tokio::test]
async fn stop_ends_it_for_whoever_is_in_the_room() {
    let trial = Trial::new("stop", None).await;
    trial.plays().await;
    trial.does(UserId::new(), trial.room, command("stop")).await;
    let desk = || trial.music.jukebox.desk(trial.room);
    assert!(desk().is_some());
    trial.does(trial.inside, trial.room, command("stop")).await;
    assert!(desk().is_none());
    let left = || {
        let asked = trial.asked.lock().unwrap();
        asked
            .iter()
            .any(|(line, _)| line.starts_with("DELETE /v1/bot/voice/"))
    };
    assert!(within(Duration::from_secs(3), left).await);
    trial.over().await;
}

/// A station that says something new all the time.
async fn talkative() -> settings::Station {
    let song = include_bytes!("../../../crates/media-livekit/src/soundboard/samples/plain.mp3");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        read(&mut tcp).await;
        let head = "HTTP/1.1 200 OK\r\ncontent-type: audio/mpeg\r\nicy-metaint: 1000\r\n\r\n";
        tcp.write_all(head.as_bytes()).await.unwrap();
        let pieces = song.as_chunks::<1_000>().0.iter().cycle();
        for (n, piece) in pieces.enumerate() {
            let mut words = format!("StreamTitle='Tune {n}';").into_bytes();
            words.resize(32, 0);
            let all = [piece.as_slice(), &[2], &words].concat();
            if tcp.write_all(&all).await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
    });
    settings::Station {
        name: "Harbour FM".into(),
        address,
        at_home: true,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_station_says_changes_the_card_only_now_and_then() {
    let stations = vec![talkative().await];
    let trial = Trial::with("titles", None, stations, |_| {}).await;
    trial
        .does(trial.inside, trial.room, play("Harbour FM"))
        .await;
    let desk = trial.music.jukebox.desk(trial.room).unwrap();
    let says = || desk.shown().now.is_some_and(|now| now.said.is_some());
    assert!(within(Duration::from_secs(5), says).await);
    tokio::time::sleep(Duration::from_secs(2)).await;
    trial.asked();
    tokio::time::sleep(Duration::from_secs(5)).await;
    let asked = trial.asked();
    let edits = asked.iter().filter(|(line, _)| line.starts_with("PATCH"));
    let edits: Vec<_> = edits.map(|(_, body)| body.to_string()).collect();
    assert!(edits.len() <= 1, "in five seconds: {edits:#?}");
    trial.over().await;
}
