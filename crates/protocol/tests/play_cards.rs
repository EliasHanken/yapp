//! The wire of asking people to a game (`games.card.v1`), frozen.
#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{ChannelId, ClientMessageId, GameId, GameLabel, GameTableId, MessageId};
use yapp_protocol::game_seats::SeatGameDto;
use yapp_protocol::games::GameKind;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::play_cards::{NewPlayCard, PlayCardChange, PlayCardDto, PlayResponse};

const A: &str = "00000000-0000-0000-0000-00000000000a";
const B: &str = "00000000-0000-0000-0000-00000000000b";
const C: &str = "00000000-0000-0000-0000-00000000000c";

fn id(text: &str) -> Uuid {
    text.parse().unwrap()
}

fn card() -> PlayCardDto {
    PlayCardDto {
        game: SeatGameDto {
            id: GameId::from_uuid(id(A)),
            name: GameLabel::parse("Chess").unwrap(),
            kind: GameKind::Web,
            places: Some(2),
        },
        table: Some(GameTableId::from_uuid(id(B))),
        until: datetime!(2026-12-30 17:00 UTC),
        began: true,
    }
}

fn wire() -> Value {
    json!({
        "game": { "id": A, "name": "Chess", "kind": "web", "places": 2 },
        "table": B, "until": "2026-12-30T17:00:00Z", "began": true,
    })
}

#[test]
fn a_card_as_it_goes_over_the_wire() {
    assert_eq!(serde_json::to_value(card()).unwrap(), wire());
    // A newer server may say more of it.
    let mut newer = wire();
    newer["asked"] = json!(C);
    assert_eq!(
        serde_json::from_value::<PlayCardDto>(newer).unwrap(),
        card()
    );
    let nobody = PlayCardDto {
        table: None,
        ..card()
    };
    assert_eq!(serde_json::to_value(nobody).unwrap().get("table"), None);
}

#[test]
fn a_change_of_one() {
    let change = PlayCardChange {
        channel_id: ChannelId::from_uuid(id(B)),
        message_id: MessageId::from_uuid(id(C)),
        rev: 7,
        card: card(),
    };
    let frame = ServerFrame::PlayCardChanged(Box::new(change));
    let expected = json!({
        "t": "play_card.changed",
        "d": { "channel_id": B, "message_id": C, "rev": 7, "card": wire() },
    });
    assert_eq!(serde_json::to_value(&frame).unwrap(), expected);
    let read = ServerFrame::decode(&expected.to_string()).unwrap();
    assert_eq!(read, Some(frame), "an app of today knows it");
}

#[test]
fn an_answer_without_a_seat_says_so_by_leaving_it_out() {
    let answer = PlayResponse {
        card: card(),
        rev: 7,
        seat: None,
    };
    let expected = json!({ "card": wire(), "rev": 7 });
    assert_eq!(serde_json::to_value(answer).unwrap(), expected);
}

#[test]
fn asking_names_the_game_and_nothing_of_the_card() {
    let mut asked = json!({ "client_message_id": B, "game_id": A, "words": "hi" });
    let read: NewPlayCard = serde_json::from_value(asked.clone()).unwrap();
    assert_eq!(read.client_message_id, ClientMessageId::from_uuid(id(B)));
    assert_eq!(serde_json::to_value(read).unwrap(), asked);
    asked["began"] = json!(true);
    assert!(serde_json::from_value::<NewPlayCard>(asked).is_err());
}
