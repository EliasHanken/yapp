//! Lines that come live (docs/plans/2026-12-25-lines-and-charts.md, section 3): the bot hears
//! that somebody looks, sends, and those who may look hear it. Nobody else does, nothing is kept,
//! and what somebody loses stops at once, before the next line.

use yapp_protocol::bot_gateway::BotServerFrame;
use yapp_protocol::gateway::MAX_FRAME_BYTES;
use yapp_protocol::live_lines::{LINES_HELD, LinesAnswer, LinesPart};

use super::support::{Ws, comes_true};
use super::*;

const LIVE: &str = "lines.live.v1";
const FOLLOWS: [&str; 3] = ["directory.v1", "panels.v1", LIVE];
const SECRET: &str = "hunter2-correct-horse";

fn log_page() -> Value {
    json!({ "content": [{ "type": "lines", "sheets": [
        { "id": "log", "title": "Game log", "live": true },
        { "id": "news", "title": "News", "lines": ["We moved"] }
    ] }] })
}

/// What an app hears of a live sheet.
#[derive(Debug, PartialEq, Eq)]
enum Heard {
    Lines(LinesPart),
    Watching(Vec<UserId>),
}

fn words(part: &LinesPart) -> Vec<String> {
    part.lines.iter().map(|line| line.words()).collect()
}

fn sorted(mut people: Vec<UserId>) -> Vec<UserId> {
    people.sort_unstable();
    people
}

impl Game {
    /// With a panel whose page has a live sheet, `log`.
    async fn with_log(pool: PgPool) -> Game {
        Game::with_log_and(pool, quick()).await
    }

    async fn with_log_and(pool: PgPool, config: Config) -> Game {
        let g = Game::with(pool, config).await;
        g.added("shown").await;
        g.sent(&log_page()).await;
        g
    }

    async fn asks(&self, token: &str, method: Method, rest: &str) -> Response {
        let ask = (self.c.http).request(method, self.c.url(&self.path(rest)));
        let ask = ask.bearer_auth(token).header("yapp-features", LIVE);
        ask.send().await.unwrap()
    }

    /// `token` looks at the live sheet, and has the lines `query` says.
    async fn looks(&self, token: &str, query: &str) -> LinesAnswer {
        let r = self
            .asks(token, Method::GET, &format!("/lines/log{query}"))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn sees(&self, token: &str, query: &str) -> (u64, Vec<LinesPart>, Vec<UserId>) {
        match self.looks(token, query).await {
            LinesAnswer::Live {
                run,
                parts,
                watching,
                ..
            } => (run, parts, watching),
            other => panic!("{other:?}"),
        }
    }

    async fn turns_away(&self, token: &str) {
        let r = self.asks(token, Method::DELETE, "/lines/log").await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn opens_lines(&self, token: &str, everyone: bool) -> Response {
        self.opens(token, "log", everyone).await
    }

    async fn opens(&self, token: &str, sheet: &str, everyone: bool) -> Response {
        let path = self.path(&format!("/lines/{sheet}"));
        let ask = self.c.http.put(self.c.url(&path));
        let ask = ask.bearer_auth(token).header("yapp-features", LIVE);
        let ask = ask.json(&json!({ "everyone": everyone }));
        ask.send().await.unwrap()
    }

    /// The bot sends `body` for the sheet.
    async fn posts(&self, body: Value) -> Response {
        let path = format!("{}/lines/log", self.bot_path(self.c.s.a_general, "scores"));
        self.ask(&self.app.token, Method::POST, &path, Some(body))
            .await
    }

    async fn posted(&self, body: Value) {
        assert_eq!(self.posts(body).await.status(), StatusCode::NO_CONTENT);
    }

    async fn follows(&self, token: &str) -> Ws {
        self.c.gateway_with(token, &FOLLOWS).await
    }

    /// The next thing `ws` hears of the sheet.
    async fn hears(&self, ws: &mut Ws) -> Heard {
        let of_ours = |channel, installation, panel: &str, sheet: &str| {
            let at = (channel, installation, panel, sheet);
            let ours = (
                self.c.s.a_general,
                self.app.installation.id,
                "scores",
                "log",
            );
            assert_eq!(at, ours);
        };
        next_matching(ws, "a live sheet's frame", |f| match f {
            ServerFrame::PanelLines {
                channel_id,
                installation_id,
                panel_id,
                sheet,
                part,
                ..
            } => {
                of_ours(channel_id, installation_id, &panel_id, &sheet);
                Some(Heard::Lines(part))
            }
            ServerFrame::PanelWatching {
                channel_id,
                installation_id,
                panel_id,
                sheet,
                watching,
                ..
            } => {
                of_ours(channel_id, installation_id, &panel_id, &sheet);
                Some(Heard::Watching(sorted(watching)))
            }
            _ => None,
        })
        .await
    }

    /// `ws` hears that these look, and nobody else.
    async fn hears_that_look(&self, ws: &mut Ws, people: Vec<UserId>) {
        let people = Heard::Watching(sorted(people));
        while self.hears(ws).await != people {}
    }

    /// The lines `ws` hears next, whoever came or went before them.
    async fn hears_lines(&self, ws: &mut Ws) -> LinesPart {
        loop {
            if let Heard::Lines(part) = self.hears(ws).await {
                return part;
            }
        }
    }

    /// `ws` heard nothing more of the sheet, up to a message.
    async fn heard_no_more(&self, ws: &mut Ws) {
        let body = json!({ "client_message_id": uuid::Uuid::now_v7(), "body": "well" });
        let r = self.c.post(&self.alice, self.c.s.a_general, body).await;
        let last = r.json::<MessageDto>().await.unwrap().id;
        next_matching(ws, "the message", |f| match f {
            ServerFrame::PanelLines { .. } | ServerFrame::PanelWatching { .. } => {
                panic!("heard {f:?}")
            }
            ServerFrame::MessageCreated { message } => (message.id == last).then_some(()),
            _ => None,
        })
        .await;
    }

    /// Whether the bot hears next that somebody looks, or that nobody does.
    async fn bot_hears(&self, ws: &mut Ws) -> bool {
        loop {
            match bot_ws::next(ws, Duration::from_secs(5)).await {
                Some(BotServerFrame::Watching {
                    channel_id,
                    panel_id,
                    sheet,
                    on,
                }) => {
                    let at = (channel_id, panel_id.as_str(), sheet.as_str());
                    assert_eq!(at, (self.c.s.a_general, "scores", "log"));
                    return on;
                }
                Some(BotServerFrame::Event { event }) => ack(ws, event.delivery_id).await,
                other => panic!("expected a sheet, got {other:?}"),
            }
        }
    }

    async fn role(&self, who: UserId, role: &str) {
        let path = format!("/v1/workspaces/{}/members/{who}/role", self.c.s.ws_a);
        let body = json!({ "role": role });
        let r = self.c.put_json(&self.alice, &path, &body).await;
        assert!(r.status().is_success(), "{}", r.status());
    }
}

// ---- Looking and sending ----

#[sqlx::test(migrations = "./migrations")]
async fn lines_reach_those_who_look_and_the_next_one_gets_what_is_held(pool: PgPool) {
    let g = Game::with_log(pool).await;
    let admin = g.c.s.bob;
    g.role(admin, "admin").await;
    let r = g.posts(json!({ "lines": ["for nobody"] })).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);

    let mut alice = g.follows(&g.alice).await;
    let (run, parts, watching) = g.sees(&g.alice, "").await;
    assert_eq!((parts, watching), (vec![], vec![g.c.s.alice]));
    g.posted(json!({ "start": true, "lines": ["one", { "text": "two", "mark": "fine" }] }))
        .await;
    let part = g.hears_lines(&mut alice).await;
    assert_eq!((part.first, part.skipped), (1, 0));
    assert_eq!(words(&part), ["one", "two"]);
    g.posted(json!({ "skipped": 40, "lines": ["forty-three"] }))
        .await;
    let part = g.hears_lines(&mut alice).await;
    assert_eq!((part.first, part.skipped), (43, 40));

    // Bob comes later: he gets what's held, and she hears that he looks.
    let (newer, parts, watching) = g.sees(&g.bob, "").await;
    assert!(newer > run, "it began anew");
    let numbers: Vec<_> = parts.iter().map(|p| (p.first, p.skipped)).collect();
    assert_eq!(numbers, [(1, 0), (43, 40)]);
    let both = sorted(vec![g.c.s.alice, admin]);
    assert_eq!(sorted(watching), both);
    assert_eq!(g.hears(&mut alice).await, Heard::Watching(both));
    // Only what came after the line an app has, unless that was another run's.
    let (_, parts, _) = g.sees(&g.bob, &format!("?run={newer}&after=2")).await;
    assert_eq!((parts.len(), parts[0].first), (1, 43));
    let (_, parts, _) = g.sees(&g.bob, &format!("?run={newer}&after=43")).await;
    assert_eq!(parts, []);
    let (_, parts, _) = g.sees(&g.bob, &format!("?run={run}&after=43")).await;
    assert_eq!(parts.len(), 2);

    // A new run: what was there is gone.
    g.posted(json!({ "start": true, "lines": ["again"] })).await;
    assert_eq!(g.hears_lines(&mut alice).await.first, 1);
    let (last, parts, _) = g.sees(&g.alice, &format!("?run={newer}&after=43")).await;
    assert!(last > newer && words(&parts[0]) == ["again"]);

    g.turns_away(&g.bob).await;
    let left = Heard::Watching(vec![g.c.s.alice]);
    assert_eq!(g.hears(&mut alice).await, left);
    g.turns_away(&g.alice).await;
    let r = g.posts(json!({ "lines": ["for nobody"] })).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
}

/// Lists come out of order, or not at all: their numbers tell which one is the newest, and
/// whether one is missing.
#[sqlx::test(migrations = "./migrations")]
async fn a_later_list_of_who_looks_has_a_higher_number(pool: PgPool) {
    let g = Game::with_log(pool).await;
    let (ada, bob) = (g.c.s.alice, g.c.s.bob);
    g.opens_lines(&g.alice, true).await;
    let (mut hers, mut his) = (g.follows(&g.alice).await, g.follows(&g.bob).await);
    let answered = async |token: &str| match g.looks(token, "").await {
        LinesAnswer::Live {
            watching,
            watching_rev,
            ..
        } => (sorted(watching), watching_rev),
        other => panic!("{other:?}"),
    };
    // The next list with these in it.
    let listed = async |ws: &mut Ws, people: &[UserId]| {
        let people = sorted(people.to_vec());
        next_matching(ws, "a list of who looks", |f| match f {
            ServerFrame::PanelWatching {
                watching,
                watching_rev,
                ..
            } => (sorted(watching) == people).then_some(watching_rev),
            _ => None,
        })
        .await
    };
    let (_, first) = answered(&g.alice).await;
    let (both, second) = answered(&g.bob).await;
    assert_eq!(both, sorted(vec![ada, bob]));
    assert!(second > first);
    assert_eq!(answered(&g.alice).await.1, second, "nobody came or went");
    assert_eq!(listed(&mut hers, &both).await, second);
    g.posted(json!({ "lines": ["x"] })).await;
    let with_lines = next_matching(&mut hers, "lines", |f| match f {
        ServerFrame::PanelLines { watching_rev, .. } => Some(watching_rev),
        _ => None,
    });
    assert_eq!(with_lines.await, second);
    g.opens_lines(&g.alice, false).await;
    let third = listed(&mut hers, &[ada]).await;
    assert!(third > second);
    assert_eq!(listed(&mut his, &[]).await, third);
}

/// It hears that somebody looks, never who or how many; and a new connection hears how it is.
#[sqlx::test(migrations = "./migrations")]
async fn a_bot_hears_when_the_first_one_looks_and_the_last_one_leaves(pool: PgPool) {
    let g = Game::with_log(pool).await;
    g.role(g.c.s.bob, "admin").await;
    let mut bot = gateway(&g.c, &g.app.token).await;
    g.looks(&g.alice, "").await;
    assert!(g.bot_hears(&mut bot).await);
    g.looks(&g.bob, "").await;
    g.turns_away(&g.alice).await;
    g.turns_away(&g.bob).await;
    assert!(!g.bot_hears(&mut bot).await, "one frame for two people");
    drop(bot);
    g.looks(&g.alice, "").await;
    let mut again = gateway(&g.c, &g.app.token).await;
    assert!(g.bot_hears(&mut again).await);
}

/// An app that doesn't name them can't ask; a bot is told that it may send them.
#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_doesnt_know_them_isnt_offered_them(pool: PgPool) {
    let g = Game::with_log(pool).await;
    let r = g.c.get(&g.alice, &g.path("/lines/log")).await;
    assert_eq!(error_code(r).await, "unknown_endpoint");
    let body = json!({ "everyone": true });
    let r = g
        .ask(&g.alice, Method::PUT, &g.path("/lines/log"), Some(body))
        .await;
    assert_eq!(error_code(r).await, "unknown_endpoint");
    let me: BotSelfDto = g.c.bot_me(&g.app.token).await.json().await.unwrap();
    assert!(me.features.iter().any(|f| f == LIVE));
}

/// A bot that's called at a web address has no connection to hear on.
#[sqlx::test(migrations = "./migrations")]
async fn a_bot_with_a_web_address_has_no_live_sheet(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("shown").await;
    sqlx::query("UPDATE apps SET webhook_url = 'https://example.com/hook'")
        .execute(&g.c.pool)
        .await
        .unwrap();
    let r = g.send(&log_page()).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let told = r.json::<ErrorBody>().await.unwrap().error;
    assert_eq!(told.problems[0].at, "content[0].sheets[0].live");
    assert!(told.problems[0].what.contains("web address"));
}

#[sqlx::test(migrations = "./migrations")]
async fn only_a_live_sheet_on_the_page_can_be_looked_at(pool: PgPool) {
    let g = Game::with_log(pool).await;
    let carol = g.c.login("carol").await;
    for rest in ["/lines/news", "/lines/other", "/lines/%00", "/lines/a%20b"] {
        let r = g.asks(&g.alice, Method::GET, rest).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{rest}");
    }
    let r = g.asks(&carol, Method::GET, "/lines/log").await;
    assert_eq!(
        r.status(),
        StatusCode::NOT_FOUND,
        "she isn't in the workspace"
    );
    let r = g.asks(&g.app.token, Method::GET, "/lines/log").await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "a bot is no reader");
    let r = g.asks(&g.alice, Method::GET, "/lines/log?after=x").await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

// ---- Who may ----

#[sqlx::test(migrations = "./migrations")]
async fn those_who_manage_channels_look_and_may_open_them_to_everyone(pool: PgPool) {
    let g = Game::with_log(pool).await;
    let mut bob = g.follows(&g.bob).await;
    assert_eq!(g.looks(&g.bob, "").await, LinesAnswer::NotForYou);
    let r = g.opens_lines(&g.bob, true).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = g.opens_lines(&g.app.token, true).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "never the bot");
    g.sees(&g.alice, "").await;
    g.posted(json!({ "lines": ["before"] })).await;
    g.heard_no_more(&mut bob).await;

    for _ in 0..2 {
        let r = g.opens_lines(&g.alice, true).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.json::<PanelDto>().await.unwrap().open_sheets, ["log"]);
    }
    // It starts empty for those it's opened to, and goes on for those who manage channels.
    let (run, parts, watching) = g.sees(&g.bob, "").await;
    assert_eq!(watching.len(), 2);
    let starts_at = LinesPart {
        first: 2,
        ..LinesPart::default()
    };
    assert_eq!(parts, [starts_at]);
    let (_, parts, _) = g.sees(&g.bob, &format!("?run={run}&after=0")).await;
    assert_eq!(words(&parts[0]), [] as [&str; 0]);
    g.posted(json!({ "lines": ["after"] })).await;
    let part = g.hears_lines(&mut bob).await;
    assert_eq!((part.first, words(&part)), (2, vec!["after".into()]));
    let (_, parts, _) = g.sees(&g.bob, "").await;
    assert_eq!((parts.len(), words(&parts[0])), (1, vec!["after".into()]));
    let (_, parts, _) = g.sees(&g.alice, "").await;
    assert_eq!(words(&parts[0]), ["before", "after"]);
    let mut alice = g.follows(&g.alice).await;

    // Closed: he's out at once, before any line.
    let r = g.opens_lines(&g.alice, false).await;
    assert_eq!(
        r.json::<PanelDto>().await.unwrap().open_sheets,
        [] as [&str; 0]
    );
    let left = Heard::Watching(vec![g.c.s.alice]);
    assert_eq!(g.hears(&mut alice).await, left);
    let mut last = g.hears(&mut bob).await;
    while last != Heard::Watching(vec![]) {
        last = g.hears(&mut bob).await;
    }
    g.posted(json!({ "lines": [SECRET] })).await;
    g.heard_no_more(&mut bob).await;
    assert_eq!(g.looks(&g.bob, "").await, LinesAnswer::NotForYou);

    let log = g.c.audit(&g.alice, g.c.s.ws_a).await;
    let lines = |action| log.iter().filter(|(a, _)| *a == action).count();
    assert_eq!(lines(AuditAction::PanelLinesOpened), 1, "asked twice");
    assert_eq!(lines(AuditAction::PanelLinesClosed), 1);
}

/// Each sheet on its own: one that the bot adds later isn't for everyone because another is.
#[sqlx::test(migrations = "./migrations")]
async fn a_sheet_added_later_starts_closed(pool: PgPool) {
    let g = Game::with_log(pool).await;
    let not_there = g.opens(&g.alice, "errors", true).await;
    assert_eq!(not_there.status(), StatusCode::NOT_FOUND);
    let not_live = g.opens(&g.alice, "news", true).await;
    assert_eq!(not_live.status(), StatusCode::NOT_FOUND);
    assert_eq!(g.opens_lines(&g.alice, true).await.status(), StatusCode::OK);

    let live = |id, title| json!({ "id": id, "title": title, "live": true });
    let both = json!({ "content": [{ "type": "lines", "sheets": [
        live("log", "Game log"), live("errors", "Errors")
    ] }] });
    g.sent(&both).await;
    let answer = async |sheet: &str| {
        let path = format!("/lines/{sheet}");
        let r = g.asks(&g.bob, Method::GET, &path).await;
        r.json::<LinesAnswer>().await.unwrap()
    };
    assert_eq!(answer("errors").await, LinesAnswer::NotForYou);
    assert!(matches!(answer("log").await, LinesAnswer::Live { .. }));

    // The page has only the other one now. This one can still be closed; and opening another
    // closes those that are gone.
    let other = json!({ "content": [{ "type": "lines", "sheets": [live("errors", "Errors")] }] });
    g.sent(&other).await;
    let r = g.opens(&g.alice, "errors", true).await;
    assert_eq!(r.json::<PanelDto>().await.unwrap().open_sheets, ["errors"]);
    g.sent(&log_page()).await;
    assert_eq!(answer("log").await, LinesAnswer::NotForYou);
    let r = g.opens(&g.alice, "errors", false).await;
    assert_eq!(
        r.json::<PanelDto>().await.unwrap().open_sheets,
        [] as [&str; 0]
    );

    let told: Vec<String> = (g.c.audit(&g.alice, g.c.s.ws_a).await.into_iter())
        .filter(|(action, _)| *action == AuditAction::PanelLinesOpened)
        .map(|(_, detail)| detail)
        .collect();
    assert!(told[0].starts_with("\"Errors\" on Scores in #"), "{told:?}");
    assert!(
        told[1].starts_with("\"Game log\" on Scores in #"),
        "{told:?}"
    );
}

/// What was sent while one person tried it isn't for those it's shown to.
#[sqlx::test(migrations = "./migrations")]
async fn a_trial_thats_shown_begins_anew(pool: PgPool) {
    let g = Game::new(pool).await;
    g.role(g.c.s.bob, "admin").await;
    g.added("trying").await;
    g.sent(&log_page()).await;
    g.sees(&g.alice, "").await;
    g.posted(json!({ "lines": [SECRET] })).await;
    assert_eq!(g.show(&g.alice).await.status(), StatusCode::OK);
    assert_eq!(g.sees(&g.bob, "").await.1, []);
}

/// Whom it was opened to while nobody else saw it isn't a choice made for everyone.
#[sqlx::test(migrations = "./migrations")]
async fn a_trial_thats_shown_begins_closed(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("trying").await;
    g.sent(&log_page()).await;
    g.opens_lines(&g.alice, true).await;
    let shown = g.show(&g.alice).await.json::<PanelDto>().await.unwrap();
    assert_eq!(shown.open_sheets, [] as [&str; 0]);
    assert_eq!(g.looks(&g.bob, "").await, LinesAnswer::NotForYou);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_panel_added_again_starts_closed(pool: PgPool) {
    let g = Game::with_log(pool).await;
    g.opens_lines(&g.alice, true).await;
    g.sees(&g.bob, "").await;
    g.remove(&g.alice).await;
    assert_eq!(g.added("shown").await.open_sheets, [] as [&str; 0]);
    g.sent(&log_page()).await;
    assert_eq!(g.looks(&g.bob, "").await, LinesAnswer::NotForYou);
}

/// Taken out and added again, by somebody else and only to try: what one was sent there never
/// reaches the other.
#[sqlx::test(migrations = "./migrations")]
async fn a_panel_added_again_has_none_of_the_lines_before(pool: PgPool) {
    let g = Game::new(pool).await;
    g.role(g.c.s.bob, "admin").await;
    g.added("trying").await;
    g.sent(&log_page()).await;
    let mut alice = g.follows(&g.alice).await;
    g.sees(&g.alice, "").await;
    g.posted(json!({ "lines": [SECRET] })).await;
    assert_eq!(words(&g.hears_lines(&mut alice).await), [SECRET]);

    assert_eq!(g.remove(&g.alice).await, StatusCode::NO_CONTENT);
    assert_eq!(g.hears(&mut alice).await, Heard::Watching(vec![]));
    let r = g.add_in(&g.bob, g.c.s.a_general, "scores", "trying").await;
    assert_eq!(r.status(), StatusCode::CREATED);
    g.sent(&log_page()).await;
    let (_, parts, watching) = g.sees(&g.bob, "").await;
    assert_eq!((parts, watching), (vec![], vec![g.c.s.bob]));
}

/// Nobody told us that they lost it: asking again tells, and they leave the list of who looks.
#[sqlx::test(migrations = "./migrations")]
async fn whoever_hears_that_there_is_no_such_sheet_looks_no_more(pool: PgPool) {
    let g = Game::with_log(pool).await;
    g.role(g.c.s.bob, "admin").await;
    g.sees(&g.bob, "").await;
    let mut alice = g.follows(&g.alice).await;
    let (_, _, watching) = g.sees(&g.alice, "").await;
    assert_eq!(watching.len(), 2);
    sqlx::query("DELETE FROM memberships WHERE user_id = $1")
        .bind(g.c.s.bob.as_uuid())
        .execute(&g.c.pool)
        .await
        .unwrap();
    let r = g.asks(&g.bob, Method::GET, "/lines/log").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    g.hears_that_look(&mut alice, vec![g.c.s.alice]).await;
}

/// Not only once they'd have asked again: whether their app is connected or not.
#[sqlx::test(migrations = "./migrations")]
async fn who_signs_out_or_whose_session_ends_looks_no_more(pool: PgPool) {
    let g = Game::with_log(pool).await;
    let (ada, bob) = (g.c.s.alice, g.c.s.bob);
    g.role(bob, "admin").await;
    let mut alice = g.follows(&g.alice).await;
    g.sees(&g.alice, "").await;
    g.sees(&g.bob, "").await;
    g.hears_that_look(&mut alice, vec![ada, bob]).await;
    let r = g
        .ask(&g.bob, Method::DELETE, "/v1/sessions/current", None)
        .await;
    assert!(r.status().is_success());
    g.hears_that_look(&mut alice, vec![ada]).await;

    // He looks first: once its end is set, his session has only to connect in time.
    let again = g.c.login("bob").await;
    g.sees(&again, "").await;
    g.hears_that_look(&mut alice, vec![ada, bob]).await;
    let ends: time::OffsetDateTime = sqlx::query_scalar(
        "UPDATE sessions SET expires_at = now() + interval '2 seconds' WHERE user_id = $1 \
         RETURNING expires_at",
    )
    .bind(bob.as_uuid())
    .fetch_one(&g.c.pool)
    .await
    .unwrap();
    let _connected = g.follows(&again).await;
    // The time to hear of it counts from the end, not from now.
    let left = ends - time::OffsetDateTime::now_utc();
    tokio::time::sleep(left.try_into().unwrap_or_default()).await;
    g.hears_that_look(&mut alice, vec![ada]).await;
}

/// Someone else's trial: not even its lines are there for others who manage channels.
#[sqlx::test(migrations = "./migrations")]
async fn a_trials_lines_are_for_the_one_trying_it(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("trying").await;
    g.sent(&log_page()).await;
    g.role(g.c.s.bob, "admin").await;
    g.opens_lines(&g.alice, true).await;
    g.sees(&g.alice, "").await;
    let r = g.asks(&g.bob, Method::GET, "/lines/log").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

/// Whatever takes it from the only one who looks, the bot hears that nobody does, without a line
/// being sent.
#[sqlx::test(migrations = "./migrations")]
async fn what_someone_loses_stops_before_the_next_line(pool: PgPool) {
    let g = Game::with_log(pool).await;
    let bob = g.c.s.bob;
    let mut bot = gateway(&g.c, &g.app.token).await;
    let role = async |role: &str| g.role(bob, role).await;
    let looks = async |bot: &mut Ws| {
        g.sees(&g.bob, "").await;
        assert!(g.bot_hears(bot).await);
    };
    let over = async |bot: &mut Ws, why: &str| {
        assert!(!g.bot_hears(bot).await, "{why}");
        let r = g.posts(json!({ "lines": [SECRET] })).await;
        assert_eq!(r.status(), StatusCode::CONFLICT, "{why}");
    };

    role("admin").await;
    looks(&mut bot).await;
    role("member").await;
    over(&mut bot, "his role is gone").await;

    g.opens_lines(&g.alice, true).await;
    looks(&mut bot).await;
    let bans = format!("/v1/channels/{}/bans/{bob}", g.c.s.a_general);
    let ban = |method| {
        let ask = g.c.http.request(method, g.c.url(&bans));
        let ask = ask.bearer_auth(&g.alice);
        let ask = ask.header("yapp-features", "channel.bans.v1");
        ask.json(&json!({ "minutes": null, "reason": "" })).send()
    };
    assert!(ban(Method::PUT).await.unwrap().status().is_success());
    over(&mut bot, "he's kept out of the channel").await;
    assert!(ban(Method::DELETE).await.unwrap().status().is_success());

    looks(&mut bot).await;
    g.sent(&page()).await;
    over(&mut bot, "the page has no such sheet any more").await;
    g.sent(&log_page()).await;

    looks(&mut bot).await;
    g.remove(&g.alice).await;
    over(&mut bot, "the panel is gone").await;
}

/// Nobody told us (as after a failed read): it's asked again with every line.
#[sqlx::test(migrations = "./migrations")]
async fn who_may_look_is_asked_with_every_line(pool: PgPool) {
    let g = Game::with_log(pool).await;
    g.opens_lines(&g.alice, true).await;
    let mut bob = g.follows(&g.bob).await;
    g.sees(&g.bob, "").await;
    g.sees(&g.alice, "").await;
    sqlx::query("UPDATE app_panels SET open_sheets = '{}'")
        .execute(&g.c.pool)
        .await
        .unwrap();
    g.posted(json!({ "lines": [SECRET] })).await;
    loop {
        match g.hears(&mut bob).await {
            Heard::Watching(who) if who.is_empty() => break,
            Heard::Watching(_) => {}
            Heard::Lines(_) => panic!("he may not"),
        }
    }
    g.heard_no_more(&mut bob).await;
}

/// The panel was taken out and added again, and nobody told us: they look at one that's gone.
#[sqlx::test(migrations = "./migrations")]
async fn lines_never_go_to_who_looks_at_a_panel_thats_gone(pool: PgPool) {
    let g = Game::with_log(pool).await;
    g.sees(&g.alice, "").await;
    sqlx::query("UPDATE app_panels SET placement = gen_random_uuid()")
        .execute(&g.c.pool)
        .await
        .unwrap();
    let r = g.posts(json!({ "lines": [SECRET] })).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
}

// ---- Limits ----

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_sends_so_much_and_what_it_sends_fits_a_frame(pool: PgPool) {
    let g = Game::with_log(pool).await;
    let mut alice = g.follows(&g.alice).await;
    g.sees(&g.alice, "").await;
    let r = g.posts(json!({ "lines": ["x".repeat(16 * 1024)] })).await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let r = g
        .posts(json!({ "lines": [{ "text": "x", "mark": SECRET }] }))
        .await;
    assert_eq!(error_code(r).await, "invalid_page");
    let r = g.posts(json!({ "lines": ["x"], "more": 1 })).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);

    // Written out, each of these is twelve times as long.
    let hidden = vec!["\u{7f}".repeat(33); 400];
    g.posted(json!({ "lines": hidden })).await;
    let part = g.hears_lines(&mut alice).await;
    assert!(part.skipped > 0, "the oldest are left out");
    assert_eq!(
        part.first + part.lines.len() as u64,
        401,
        "never the newest"
    );
    assert!(serde_json::to_vec(&part).unwrap().len() < MAX_FRAME_BYTES);
    assert!(words(&part)[0].starts_with("‹U+007F›"));

    g.posted(json!({ "start": true, "lines": vec![""; 2 * LINES_HELD] }))
        .await;
    let part = g.hears_lines(&mut alice).await;
    assert_eq!((part.first, part.lines.len()), (501, LINES_HELD));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_sends_so_often(pool: PgPool) {
    let often = Config {
        bot_limits: Budget {
            sheet_lines_per_second: 2,
            lines_per_second: 4,
            ..quick().bot_limits
        },
        ..quick()
    };
    let g = Game::with_log_and(pool, often).await;
    g.sees(&g.alice, "").await;
    let mut limits = Vec::new();
    for _ in 0..5 {
        let r = g.posts(json!({ "lines": ["x"] })).await;
        if r.status() == StatusCode::TOO_MANY_REQUESTS {
            assert!(r.headers().contains_key("retry-after"));
            limits.push(r.json::<ErrorBody>().await.unwrap().error.message);
        }
    }
    assert!(limits[0].contains("one sheet"), "{limits:?}");
    assert!(!limits[2].contains("one sheet"), "{limits:?}");
}

/// Whoever asks without end isn't answered, and looks as before.
#[sqlx::test(migrations = "./migrations")]
async fn a_person_asks_so_often(pool: PgPool) {
    let config = Config {
        line_looks_per_user: (3, Duration::from_secs(60)),
        ..quick()
    };
    let g = Game::with_log_and(pool, config).await;
    for _ in 0..3 {
        g.sees(&g.alice, "").await;
    }
    let r = g.asks(&g.alice, Method::GET, "/lines/log").await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers().contains_key("retry-after"));
    g.posted(json!({ "lines": ["she still looks"] })).await;
}

// ---- Someone who falls behind ----

/// Whoever can't keep up loses lines, never their connection, and hears everything else.
#[tokio::test]
async fn a_slow_reader_loses_lines_and_keeps_the_chat() {
    use yapp_server::hub::{Audience, Hub, KillSwitch, Registration};
    let (hub, channel) = (Hub::new(256), ChannelId::new());
    let device = (UserId::new(), yapp_domain::SessionId::new());
    let kill = KillSwitch::new();
    let connect = |wants_live_lines, session| {
        let (tx, rx) = tokio::sync::mpsc::channel(256);
        hub.register(Registration {
            wants_live_lines,
            kill: kill.clone(),
            ..live::connection(&hub, channel, (device.0, session), tx)
        });
        rx
    };
    let mut slow = connect(true, device.1);
    let mut older = connect(false, device.1);
    let mut elsewhere = connect(true, yapp_domain::SessionId::new());
    let part = |first| LinesPart {
        first,
        ..LinesPart::default()
    };
    let lines = |first| ServerFrame::PanelLines {
        channel_id: channel,
        installation_id: yapp_domain::InstallationId::new(),
        panel_id: "minecraft".into(),
        sheet: "log".into(),
        run: 1,
        part: part(first),
        watching_rev: 1,
    };
    for first in 0..1_000 {
        hub.publish_if_room(channel, &[device], &lines(first), Audience::LiveLines);
    }
    assert!(!kill.is_killed());
    assert_eq!(slow.len(), 256 - 63, "a quarter stays free");
    assert!(older.try_recv().is_err() && elsewhere.try_recv().is_err());
    let chat = ServerFrame::PanelsChanged {
        channel_id: channel,
        went: Vec::new(),
    };
    for _ in 0..63 {
        hub.publish(channel, &chat);
    }
    assert!(!kill.is_killed());
    // Once they caught up, lines come again.
    while slow.try_recv().is_ok() {}
    hub.publish_if_room(channel, &[device], &lines(1_001), Audience::LiveLines);
    assert!(slow.try_recv().is_ok());
}

/// Who's out hears it, whatever a log did to their queue; and if there's no room at all their
/// connection ends, as with anything else that matters, so that their app asks anew.
#[tokio::test]
async fn whoever_is_out_hears_it_also_behind_a_flood_of_lines() {
    use yapp_server::hub::{Audience, Hub, KillSwitch, Registration};
    let (hub, channel) = (Hub::new(256), ChannelId::new());
    let device = (UserId::new(), yapp_domain::SessionId::new());
    let kill = KillSwitch::new();
    let (tx, mut slow) = tokio::sync::mpsc::channel(256);
    hub.register(Registration {
        wants_live_lines: true,
        kill: kill.clone(),
        ..live::connection(&hub, channel, device, tx)
    });
    let watching = |watching: Vec<UserId>| ServerFrame::PanelWatching {
        channel_id: channel,
        installation_id: yapp_domain::InstallationId::new(),
        panel_id: "minecraft".into(),
        sheet: "log".into(),
        watching,
        watching_rev: 1,
    };
    for _ in 0..1_000 {
        let flood = watching(vec![device.0]);
        hub.publish_if_room(channel, &[device], &flood, Audience::LiveLines);
    }
    let out = watching(vec![]);
    let tell = || hub.publish_to_devices(channel, &[device], &out, Audience::LiveLines);
    tell();
    let mut last = None;
    while let Ok(frame) = slow.try_recv() {
        last = Some(frame);
    }
    let last = serde_json::from_str::<Value>(&last.unwrap()).unwrap();
    assert_eq!(last["d"]["watching"], json!([]));
    assert!(!kill.is_killed());

    for _ in 0..257 {
        tell();
    }
    assert!(kill.is_killed());
}

// ---- Nothing is kept ----

#[sqlx::test(migrations = "./migrations")]
async fn no_word_of_a_line_is_in_the_database_or_the_log(pool: PgPool) {
    let said = Said::default();
    let _quiet = tracing::subscriber::set_default(said.subscriber());
    let g = Game::with_log(pool).await;
    // What other tests' threads switched off is on again.
    tracing::callsite::rebuild_interest_cache();
    let mut alice = g.follows(&g.alice).await;
    g.sees(&g.alice, "").await;
    g.posted(json!({ "lines": [SECRET] })).await;
    assert_eq!(words(&g.hears_lines(&mut alice).await), [SECRET]);
    // Refused ones, which the app's own log hears of.
    let r = g
        .posts(json!({ "lines": [{ "text": "x", "mark": SECRET }] }))
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = g.posts(json!({ "lines": ["x"], "skipped": SECRET })).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    g.turns_away(&g.alice).await;
    let r = g.posts(json!({ "lines": [SECRET] })).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);

    let heard = comes_true(async || {
        sqlx::query_scalar("SELECT count(*) >= 3 FROM app_log WHERE outcome = 'refused'")
            .fetch_one(&g.c.pool)
            .await
            .unwrap()
    });
    assert!(heard.await, "its log has the refusals");
    let said = said.all();
    assert!(said.contains("sqlx"), "it heard the server");
    let told: Vec<&str> = said.lines().filter(|l| l.contains("hunter2")).collect();
    assert_eq!(told, [] as [&str; 0]);
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT quote_ident(table_name) FROM information_schema.tables \
         WHERE table_schema = 'public' AND table_type = 'BASE TABLE'",
    )
    .fetch_all(&g.c.pool)
    .await
    .unwrap();
    assert!(tables.len() > 50);
    for table in tables {
        let asked = format!("SELECT count(*) FROM {table} t WHERE t::text LIKE '%hunter2%'");
        let found: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(asked))
            .fetch_one(&g.c.pool)
            .await
            .unwrap();
        assert_eq!(found, 0, "{table}");
    }
}

/// All that's logged while its subscriber is the default one: the server runs on the test's own
/// thread.
#[derive(Clone, Default)]
struct Said(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl Said {
    fn subscriber(&self) -> impl tracing::Subscriber + Send + Sync + use<> {
        let writer = self.clone();
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(move || writer.clone())
            .finish()
    }

    fn all(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl std::io::Write for Said {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
