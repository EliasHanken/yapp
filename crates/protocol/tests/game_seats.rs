#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Golden fixtures for playing together in a channel (docs/plans/2026-12-25-play-together.md,
//! section 1): server and app are built against these.
//! Regenerate with `UPDATE_GOLDEN=1 cargo test -p yapp-protocol`, then review the diff.

use std::path::PathBuf;

use serde::Serialize;
use serde_json::{Value, json};
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{ChannelId, GameId, GameLabel, UserId};
use yapp_protocol::game_seats::{
    GameSeatDto, GameSeatResponse, SeatGameDto, SetGamesRequest, TakeGameSeatRequest,
};
use yapp_protocol::games::GameKind;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, RateLimitKind, WorkspaceDto};

fn uid(n: u128) -> Uuid {
    Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000 | n)
}

fn path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/{name}.json"))
}

fn golden(name: &str) -> Value {
    let text = std::fs::read_to_string(path(name));
    serde_json::from_str(&text.unwrap_or_else(|_| panic!("missing golden {name}"))).unwrap()
}

fn check<T: Serialize>(name: &str, value: &T) {
    let actual = serde_json::to_value(value).unwrap();
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        let mut text = serde_json::to_string_pretty(&actual).unwrap();
        text.push('\n');
        std::fs::write(path(name), text).unwrap();
        return;
    }
    assert_eq!(actual, golden(name), "golden mismatch for {name}");
}

fn channel() -> ChannelId {
    ChannelId::from_uuid(uid(3))
}

fn seat() -> GameSeatDto {
    GameSeatDto {
        user_id: UserId::from_uuid(uid(1)),
        channel_id: channel(),
        game: SeatGameDto {
            id: GameId::from_uuid(uid(9)),
            name: GameLabel::parse("2048").unwrap(),
            kind: GameKind::Web,
        },
        since: datetime!(2026-12-25 11:20:00 UTC),
    }
}

fn frames() -> [(&'static str, ServerFrame); 3] {
    [
        (
            "frame_game_snapshot",
            ServerFrame::GameSnapshot {
                seats: vec![
                    seat(),
                    GameSeatDto {
                        user_id: UserId::from_uuid(uid(6)),
                        since: datetime!(2026-12-25 11:21:30 UTC),
                        ..seat()
                    },
                ],
            },
        ),
        ("frame_game_joined", ServerFrame::GameJoined(seat())),
        (
            "frame_game_left",
            ServerFrame::GameLeft {
                user_id: UserId::from_uuid(uid(1)),
                channel_id: channel(),
            },
        ),
    ]
}

#[test]
fn golden_game_seats() {
    check("game_seat_response", &GameSeatResponse { seat: seat() });
    check(
        "take_game_seat_request",
        &TakeGameSeatRequest {
            channel_id: channel(),
            game_id: GameId::from_uuid(uid(9)),
        },
    );
    check("set_games_request", &SetGamesRequest { enabled: false });
    for (name, frame) in frames() {
        check(name, &frame);
        let text = golden(name).to_string();
        assert_eq!(ServerFrame::decode(&text).unwrap(), Some(frame), "{name}");
    }
    check("rate_limit_games", &RateLimitKind::Games);
    check(
        "audit_actions_games",
        &[AuditAction::GamesEnabled, AuditAction::GamesDisabled],
    );
}

#[test]
fn an_app_from_before_passes_over_the_frames() {
    let before = ["ready", "voice.snapshot", "voice.joined", "voice.left"];
    for (name, frame) in frames() {
        let text = serde_json::to_string(&frame).unwrap();
        let read = ServerFrame::decode_knowing(&text, &before).unwrap();
        assert_eq!(read, None, "{name}");
    }
}

/// The fields games for two will bring (the plan's table "Then"): today's app still shows
/// who plays what, and doesn't lose a whole frame over one of them.
#[test]
fn a_seat_at_a_later_game_for_two_still_reads() {
    let mut later = golden("frame_game_joined");
    let seat_later = later.pointer_mut("/d").unwrap();
    seat_later["part"] = json!("watch");
    seat_later["away"] = json!(true);
    seat_later["table"] = json!(uid(20).to_string());
    seat_later["game"]["places"] = json!(2);
    seat_later["game"]["kind"] = json!("box");
    let read = ServerFrame::decode(&later.to_string()).unwrap().unwrap();
    let mut game = seat().game;
    game.kind = GameKind::Unknown;
    assert_eq!(
        read,
        ServerFrame::GameJoined(GameSeatDto { game, ..seat() })
    );

    let mut answer = golden("game_seat_response");
    answer["way"] = json!({"url": "wss://play.example.org"});
    let read: GameSeatResponse = serde_json::from_value(answer).unwrap();
    assert_eq!(read.seat, seat());
}

#[test]
fn a_request_with_a_field_the_server_doesnt_know_is_refused() {
    let mut take = golden("take_game_seat_request");
    take["part"] = json!("watch");
    assert!(serde_json::from_value::<TakeGameSeatRequest>(take).is_err());
    let set = json!({"enabled": true, "for": "admins"});
    assert!(serde_json::from_value::<SetGamesRequest>(set).is_err());
}

/// Left out while on, as an older server leaves it out: only "off" is news.
#[test]
fn a_community_says_games_are_off_only_when_they_are() {
    let mut place = golden("list_workspaces_response")["workspaces"][0].clone();
    let on: WorkspaceDto = serde_json::from_value(place.clone()).unwrap();
    assert!(!on.games_off);
    assert_eq!(serde_json::to_value(&on).unwrap().get("games_off"), None);
    place["games_off"] = json!(true);
    let off: WorkspaceDto = serde_json::from_value(place).unwrap();
    assert!(off.games_off);
}
