//! Players on a panel (T132): the program names them by their numbers, and people read who it is.
//! Only of those who were told so as they said yes, and where they can read the channel.

use reqwest::Method;
use yapp_domain::GamePlayerId;
use yapp_protocol::apps::InstallAppResponse;
use yapp_protocol::panels::{PanelAnswer, PanelRow, SetPanelResponse};
use yapp_protocol::widgets::WidgetNode;
use yapp_server::testing::{add_channel_member, insert_channel};

use super::*;

const BEST: &str = "[[widgets]]\nid = \"best\"\nslot = \"channel.panel\"\ntitle = \"Best\"\n";
/// What an app says that told its person that a panel may name them.
const TOLD: &str = "games.program.v1, games.names.v1";

/// An evening with a game whose program has a panel too.
struct Best {
    e: Evening,
    alice: Player,
    bob: Player,
    app: InstallAppResponse,
}

impl Best {
    async fn new(pool: PgPool) -> Best {
        let config = Config {
            panel_told_every: Duration::ZERO,
            ..Config::default()
        };
        let e = Evening::with(pool, config).await;
        let (alice, bob) = (e.player("alice").await, e.player("bob").await);
        let app = Best::app(&e, &alice, "com.example.pong").await;
        e.names_program(e.game, Some(app.installation.app_id)).await;
        let best = Best { e, alice, bob, app };
        best.in_channel(best.e.general).await;
        best
    }

    async fn app(e: &Evening, alice: &Player, id: &str) -> InstallAppResponse {
        let scopes = ["games", "widgets"];
        e.c.bot_app(&alice.token, id, &scopes, BEST).await
    }

    /// Alice puts the panel in `channel`.
    async fn in_channel(&self, channel: ChannelId) {
        let body = json!({ "installation_id": self.app.installation.id, "panel_id": "best",
                           "state": "shown" });
        let path = format!("/v1/channels/{channel}/panels");
        let r = self.e.c.post_json(&self.alice.token, &path, &body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
    }

    /// `who` says yes, in an app that names `features`. Their number.
    async fn yes(&self, who: &Player, features: &str) -> GamePlayerId {
        let app = self.app.installation.app_id;
        let path = format!("/v1/workspaces/{}/apps/{app}/player", self.e.c.s.ws_a);
        let asks = self.e.c.http.put(self.e.c.url(&path));
        let asks = asks.bearer_auth(&who.token);
        let r = asks.header("Yapp-Features", features).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let number = "SELECT id FROM game_players WHERE user_id = $1";
        let number = sqlx::query_scalar(number).bind(who.user.as_uuid());
        GamePlayerId::from_uuid(number.fetch_one(&self.e.c.pool).await.unwrap())
    }

    /// The program's page names `player` in each place that takes a person.
    async fn sends(&self, channel: ChannelId, player: GamePlayerId) -> SetPanelResponse {
        let path = format!("/v1/bot/channels/{channel}/panels/best");
        let cheer = json!({ "custom_id": "cheer", "label": "Cheer", "on": [player] });
        let page = json!({ "content": [
            { "type": "rows", "rows": [
                { "id": "1", "person": player, "value": "12 lamps", "button": cheer }
            ] },
            { "type": "list", "items": [{ "type": "people", "ids": [player] }] }
        ] });
        let asks = self.e.c.http.request(Method::PUT, self.e.c.url(&path));
        let asks = asks.bearer_auth(&self.app.token).json(&page);
        let r = asks.send().await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    /// What `who` is sent of it, if it isn't the page of `rev`.
    async fn reads(&self, who: &Player, channel: ChannelId, rev: u64) -> String {
        let app = self.app.installation.id;
        let path = format!("/v1/channels/{channel}/panels/{app}/best?rev={rev}");
        let r = self.e.c.get(&who.token, &path).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.text().await.unwrap()
    }

    /// Whether Alice reads that it's `who`, in all three places.
    async fn names(&self, who: &Player, channel: ChannelId) -> bool {
        let page = self.reads(&self.alice, channel, 0).await;
        let PanelAnswer::Page { content, .. } = serde_json::from_str(&page).unwrap() else {
            panic!("{page}");
        };
        let [WidgetNode::Rows { rows }, WidgetNode::List { items }] = content.as_slice() else {
            panic!("{page}");
        };
        let [PanelRow { person, button, .. }] = rows.as_slice() else {
            panic!("{page}");
        };
        let [WidgetNode::People { ids, .. }] = items.as_slice() else {
            panic!("{page}");
        };
        let on = &button.as_ref().unwrap().on;
        let all = [*person, on.first().copied(), ids.first().copied()];
        let named = all.map(|id| id == Some(who.user));
        assert!(named == [true; 3] || named == [false; 3], "{page}");
        named[0]
    }
}

#[sqlx::test]
async fn a_panel_names_a_player_until_they_take_it_back(pool: PgPool) {
    let b = Best::new(pool).await;
    let number = b.yes(&b.bob, TOLD).await;
    let sent = b.sends(b.e.general, number).await;
    assert!(b.names(&b.bob, b.e.general).await);
    let page = b.reads(&b.alice, b.e.general, 0).await;
    assert!(!page.contains(&number.to_string()), "nobody reads a number");
    let same = b.reads(&b.alice, b.e.general, sent.rev).await;
    assert!(same.contains("unchanged"), "{same}");

    let (ws, app) = (b.e.c.s.ws_a, b.app.installation.app_id);
    b.e.takes_back(&b.bob, ws, app).await;
    // Whoever has the page is to ask again, though its program sent no other.
    let again = b.reads(&b.alice, b.e.general, sent.rev).await;
    assert!(!again.contains("unchanged"), "{again}");
    assert!(!again.contains(&b.bob.user.to_string()), "{again}");
    assert!(!b.names(&b.bob, b.e.general).await);
    // Another yes is another number.
    b.yes(&b.bob, TOLD).await;
    assert!(!b.names(&b.bob, b.e.general).await);
}

/// The question didn't say so then.
#[sqlx::test]
async fn whoever_wasnt_told_that_a_panel_may_name_them_isnt_named(pool: PgPool) {
    let b = Best::new(pool).await;
    let number = b.yes(&b.bob, "games.program.v1").await;
    b.sends(b.e.general, number).await;
    assert!(!b.names(&b.bob, b.e.general).await);
    // They're asked in an app that does, and keep their number.
    assert_eq!(b.yes(&b.bob, TOLD).await, number);
    assert!(b.names(&b.bob, b.e.general).await);
    // Said once more in the older one, it isn't taken back.
    b.yes(&b.bob, "games.program.v1").await;
    assert!(b.names(&b.bob, b.e.general).await);
}

#[sqlx::test]
async fn nobody_is_named_where_they_cant_read(pool: PgPool) {
    let b = Best::new(pool).await;
    let number = b.yes(&b.bob, TOLD).await;
    let (pool, ws) = (&b.e.c.pool, b.e.c.s.ws_a);
    let private = insert_channel(pool, ws, "secret", "private").await;
    let bot = b.app.installation.bot.id;
    for who in [b.alice.user, bot] {
        add_channel_member(pool, private, who).await;
    }
    b.in_channel(private).await;
    b.sends(private, number).await;
    assert!(!b.names(&b.bob, private).await, "he isn't in it");
    add_channel_member(pool, private, b.bob.user).await;
    assert!(b.names(&b.bob, private).await);
}

#[sqlx::test]
async fn another_apps_number_names_nobody(pool: PgPool) {
    let b = Best::new(pool).await;
    let others = Best::app(&b.e, &b.alice, "com.example.other").await;
    let number = b.yes(&b.bob, TOLD).await;
    b.sends(b.e.general, number).await;
    assert!(b.names(&b.bob, b.e.general).await);
    sqlx::query("UPDATE game_players SET installation_id = $1")
        .bind(others.installation.id.as_uuid())
        .execute(&b.e.c.pool)
        .await
        .unwrap();
    assert!(!b.names(&b.bob, b.e.general).await);
}

/// Or whoever has the page open would keep the name, as the next try finds no number any more.
#[sqlx::test]
async fn it_isnt_taken_back_unless_open_pages_are_read_anew(pool: PgPool) {
    let b = Best::new(pool).await;
    let number = b.yes(&b.bob, TOLD).await;
    let sent = b.sends(b.e.general, number).await;
    let (pool, ws) = (&b.e.c.pool, b.e.c.s.ws_a);
    let app = b.app.installation.app_id;
    let fails = "CREATE FUNCTION fails() RETURNS trigger LANGUAGE plpgsql \
         AS $$ BEGIN RAISE EXCEPTION 'made up'; END $$; \
         CREATE TRIGGER fails BEFORE UPDATE ON app_panels EXECUTE FUNCTION fails()";
    sqlx::raw_sql(fails).execute(pool).await.unwrap();
    let path = format!("/v1/workspaces/{ws}/apps/{app}/player");
    let asks =
        b.e.c
            .http
            .delete(b.e.c.url(&path))
            .bearer_auth(&b.bob.token);
    let r = asks.header("Yapp-Features", TOLD).send().await.unwrap();
    assert!(r.status().is_server_error());
    assert_eq!(b.yes(&b.bob, TOLD).await, number, "it's still theirs");

    let mended = "DROP TRIGGER fails ON app_panels";
    sqlx::raw_sql(mended).execute(pool).await.unwrap();
    b.e.takes_back(&b.bob, ws, app).await;
    let again = b.reads(&b.alice, b.e.general, sent.rev).await;
    assert!(!again.contains("unchanged"), "{again}");
    assert!(!again.contains(&b.bob.user.to_string()), "{again}");
}
