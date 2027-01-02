//! What open apps are told of panels, and when a page is quiet: which panels a channel has,
//! to those who may see them; a new page, to those who look at it, asked again as it's told;
//! and since when nothing was heard of a bot.

use yapp_domain::MessageId;

use super::support::{PW, Ws, comes_true};
use super::*;
use crate::shared::hooks::{self, Hook};

const PANELS: [&str; 2] = ["directory.v1", "panels.v1"];

/// What an app is told of panels.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Told {
    /// The list changed: why each that's gone is.
    List(Vec<PanelGone>),
    /// A page has this `rev`.
    Page(u64),
}

fn list() -> Told {
    Told::List(Vec::new())
}

fn gone(why: PanelGone) -> Told {
    Told::List(vec![why])
}

/// Its bot was last heard, or its page last sent, so long ago.
const LONG_AGO: &str = "UPDATE app_installations SET heard_at = now() - interval '61 seconds'";

impl Game {
    async fn says(&self) -> MessageId {
        let body = json!({ "client_message_id": uuid::Uuid::now_v7(), "body": "well" });
        let r = self.c.post(&self.alice, self.c.s.a_general, body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json::<MessageDto>().await.unwrap().id
    }

    /// What `frame` tells of panels, which must be this app's `scores`, and where.
    fn told_by(&self, frame: ServerFrame) -> Option<(ChannelId, Told)> {
        let id = self.app.installation.id;
        match frame {
            ServerFrame::PanelsChanged { channel_id, went } => {
                let ours = |w: &PanelWent| w.installation_id == id && w.panel_id == "scores";
                assert!(went.iter().all(ours), "{went:?}");
                let why = went.into_iter().map(|w| w.why).collect();
                Some((channel_id, Told::List(why)))
            }
            ServerFrame::PanelChanged {
                channel_id,
                installation_id,
                panel_id,
                rev,
            } => {
                assert_eq!((installation_id, panel_id.as_str()), (id, "scores"));
                Some((channel_id, Told::Page(rev)))
            }
            _ => None,
        }
    }

    /// The next thing `ws` is told of panels, and in which channel.
    async fn next_anywhere(&self, ws: &mut Ws) -> (ChannelId, Told) {
        next_matching(ws, "a panel's frame", |f| self.told_by(f)).await
    }

    /// The next thing `ws` is told of panels, in the general channel.
    async fn next(&self, ws: &mut Ws) -> Told {
        let (channel, told) = self.next_anywhere(ws).await;
        assert_eq!(channel, self.c.s.a_general);
        told
    }

    /// All `ws` was told of panels until now, in the general channel: up to a message.
    async fn told(&self, ws: &mut Ws) -> Vec<Told> {
        let last = self.says().await;
        let mut told = Vec::new();
        loop {
            let heard = next_matching(ws, "the message", |f| match f {
                ServerFrame::MessageCreated { message } => (message.id == last).then_some(None),
                other => self.told_by(other).map(Some),
            });
            match heard.await {
                Some((channel, one)) => {
                    assert_eq!(channel, self.c.s.a_general);
                    told.push(one);
                }
                None => return told,
            }
        }
    }

    async fn watch(&self, token: &str) -> Ws {
        self.c.gateway_with(token, &PANELS).await
    }

    /// Alice keeps `who` out of the general channel (`PUT`), or lets them back in (`DELETE`).
    async fn ban(&self, method: Method, who: UserId) {
        let path = format!("/v1/channels/{}/bans/{who}", self.c.s.a_general);
        let ask = (self.c.http.request(method, self.c.url(&path)))
            .bearer_auth(&self.alice)
            .header("yapp-features", "channel.bans.v1")
            .json(&json!({ "minutes": null, "reason": "" }));
        let r = ask.send().await.unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn sql(&self, sql: &'static str) {
        let done = sqlx::query(sql).execute(&self.c.pool).await.unwrap();
        assert!(done.rows_affected() > 0, "{sql}");
    }

    /// Since when it's quiet, as Bob's list and its page say.
    async fn quiet(&self) -> Option<time::OffsetDateTime> {
        let in_list = self.list(&self.bob).await[0].quiet_since;
        let page = self.page(&self.bob, "").await;
        let has = format!("?rev={}", rev(&page));
        for answer in [page, self.page(&self.bob, &has).await] {
            let (PanelAnswer::Page { quiet_since, .. }
            | PanelAnswer::Unchanged { quiet_since, .. }) = answer
            else {
                panic!("a page");
            };
            assert_eq!(quiet_since, in_list, "one answer everywhere");
        }
        in_list
    }

    async fn heard(&self) -> Option<time::OffsetDateTime> {
        sqlx::query_scalar("SELECT heard_at FROM app_installations")
            .fetch_one(&self.c.pool)
            .await
            .unwrap()
    }
}

// ---- Which panels there are ----

#[sqlx::test(migrations = "./migrations")]
async fn who_reads_the_channel_hears_which_panels_it_has(pool: PgPool) {
    let g = Game::new(pool).await;
    let mut bob = g.watch(&g.bob).await;
    let mut older = g.c.gateway_with(&g.bob, &["directory.v1"]).await;
    g.added("shown").await;
    assert_eq!(g.told(&mut bob).await, [list()]);
    // As it was already, or refused: nothing to tell.
    g.show(&g.alice).await;
    assert_eq!(g.remove(&g.bob).await, StatusCode::FORBIDDEN);
    assert_eq!(g.told(&mut bob).await, []);
    g.remove(&g.alice).await;
    assert_eq!(g.told(&mut bob).await, [gone(PanelGone::Removed)]);

    // Where Bob isn't, he hears nothing.
    let private = g.c.s.a_private;
    add_channel_member(&g.c.pool, private, g.app.installation.bot.id).await;
    let mut alice = g.watch(&g.alice).await;
    let r = g.add_in(&g.alice, private, "scores", "shown").await;
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(g.next_anywhere(&mut alice).await, (private, list()));
    assert_eq!(g.told(&mut bob).await, []);
    assert_eq!(g.told(&mut older).await, [], "it didn't ask for panels");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_trial_is_told_to_the_one_trying_alone(pool: PgPool) {
    let g = Game::new(pool).await;
    let (_, cleo_token) = g.c.joined("cleo", g.c.s.ws_a, "admin").await;
    let mut alice = g.watch(&g.alice).await;
    let mut bob = g.watch(&g.bob).await;
    let mut cleo = g.watch(&cleo_token).await;
    g.added("trying").await;
    g.c.act(&g.alice, g.app.installation.id, "disable").await;
    g.c.act(&g.alice, g.app.installation.id, "enable").await;
    assert_eq!(
        g.told(&mut alice).await,
        [list(), gone(PanelGone::Stopped), list()]
    );
    for other in [&mut bob, &mut cleo] {
        assert_eq!(g.told(other).await, []);
    }
    // Another manager takes it out: Alice hears why it went.
    assert_eq!(g.remove(&cleo_token).await, StatusCode::NO_CONTENT);
    assert_eq!(g.told(&mut alice).await, [gone(PanelGone::Removed)]);
    assert_eq!(g.told(&mut bob).await, []);
    // Shown, it's everyone's.
    g.added("trying").await;
    g.show(&g.alice).await;
    assert_eq!(g.told(&mut alice).await, [list(), list()]);
    assert_eq!(g.told(&mut bob).await, [list()]);
}

// ---- A new page ----

#[sqlx::test(migrations = "./migrations")]
async fn a_new_page_is_told_to_the_devices_that_look(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("shown").await;
    let phone = g.c.login("bob").await;
    let mut bob = g.watch(&g.bob).await;
    let mut phone = g.watch(&phone).await;
    let mut alice = g.watch(&g.alice).await;
    // Nobody looks yet.
    g.sent(&saying("one")).await;
    assert_eq!(g.told(&mut bob).await, []);

    g.page(&g.bob, "").await;
    let two = g.sent(&saying("two")).await.rev;
    assert_eq!(g.next(&mut bob).await, Told::Page(two));
    // The same again is no change.
    g.sent(&saying("two")).await;
    let cleared: ClearPanelResponse = g.clear().await.json().await.unwrap();
    assert_eq!(g.next(&mut bob).await, Told::Page(cleared.rev));
    for other in [&mut phone, &mut alice] {
        assert_eq!(g.told(other).await, []);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn three_changes_at_once_are_told_twice_the_last_one_too(pool: PgPool) {
    let every = Duration::from_millis(600);
    let config = Config {
        panel_told_every: every,
        ..quick()
    };
    let g = Game::with(pool, config).await;
    g.added("shown").await;
    let mut bob = g.watch(&g.bob).await;
    g.page(&g.bob, "").await;
    let one = g.sent(&saying("one")).await.rev;
    assert_eq!(g.next(&mut bob).await, Told::Page(one));
    let first = std::time::Instant::now();
    g.sent(&saying("two")).await;
    let three = g.sent(&saying("three")).await.rev;
    assert_eq!(g.next(&mut bob).await, Told::Page(three));
    let waited = first.elapsed();
    assert!(waited > every / 2, "told again after {waited:?}");
    assert_eq!(g.told(&mut bob).await, []);
}

/// The last change is told, also when the database couldn't be asked at the time.
#[sqlx::test(migrations = "./migrations")]
async fn a_new_page_is_told_though_the_database_failed_once(pool: PgPool) {
    let every = Duration::from_secs(1);
    let config = Config {
        panel_told_every: every,
        ..quick()
    };
    let g = Game::with(pool, config).await;
    g.added("shown").await;
    let mut bob = g.watch(&g.bob).await;
    g.page(&g.bob, "").await;
    let one = g.sent(&saying("one")).await.rev;
    assert_eq!(g.next(&mut bob).await, Told::Page(one));
    let two = g.sent(&saying("two")).await.rev;
    let rename = async |sql: &'static str| {
        sqlx::query(sql).execute(&g.c.pool).await.unwrap();
    };
    rename("ALTER TABLE app_panels RENAME TO away").await;
    tokio::time::sleep(every + every / 2).await;
    rename("ALTER TABLE away RENAME TO app_panels").await;
    assert_eq!(g.next(&mut bob).await, Told::Page(two));
}

/// Bob looked while he could. Whether he's told is asked as it's told.
#[sqlx::test(migrations = "./migrations")]
async fn who_may_no_longer_see_it_isnt_told(pool: PgPool) {
    let g = Game::new(pool).await;
    let mut alice = g.watch(&g.alice).await;
    let mut bob = g.watch(&g.bob).await;
    g.added("shown").await;
    g.page(&g.alice, "").await;
    g.page(&g.bob, "").await;
    let one = g.sent(&saying("one")).await.rev;
    for ws in [&mut alice, &mut bob] {
        assert_eq!(g.next(ws).await, list());
        assert_eq!(g.next(ws).await, Told::Page(one));
    }

    // Kept out, and nothing told his connection yet.
    g.keep_out(g.c.s.bob).await;
    let two = g.sent(&saying("two")).await.rev;
    assert_eq!(g.next(&mut alice).await, Told::Page(two));
    assert_eq!(g.told(&mut bob).await, []);
    g.sql("DELETE FROM channel_bans").await;

    // Taken out, and put back for Alice alone to try.
    g.remove(&g.alice).await;
    g.added("trying").await;
    let three = g.sent(&saying("three")).await.rev;
    for told in [gone(PanelGone::Removed), list(), Told::Page(three)] {
        assert_eq!(g.next(&mut alice).await, told);
    }
    assert_eq!(g.told(&mut bob).await, [gone(PanelGone::Removed)]);
}

/// What waited to be told isn't, once the app is stopped.
#[sqlx::test(migrations = "./migrations")]
async fn a_page_of_an_app_stopped_meanwhile_isnt_told(pool: PgPool) {
    let every = Duration::from_millis(500);
    let config = Config {
        panel_told_every: every,
        ..quick()
    };
    let g = Game::with(pool, config).await;
    g.added("shown").await;
    let mut bob = g.watch(&g.bob).await;
    g.page(&g.bob, "").await;
    let one = g.sent(&saying("one")).await.rev;
    assert_eq!(g.next(&mut bob).await, Told::Page(one));
    g.sent(&saying("two")).await;
    g.c.act(&g.alice, g.app.installation.id, "disable").await;
    tokio::time::sleep(every * 2).await;
    assert_eq!(g.told(&mut bob).await, [gone(PanelGone::Stopped)]);
}

// ---- When its app stops, or its bot leaves ----

#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_stops_or_starts_is_told_where_its_panels_are(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("shown").await;
    let mut bob = g.watch(&g.bob).await;
    let (id, app) = (g.app.installation.id, g.app.installation.app_id);
    let stopped = [gone(PanelGone::Stopped)];

    g.c.act(&g.alice, id, "disable").await;
    assert_eq!(g.told(&mut bob).await, stopped);
    g.c.act(&g.alice, id, "disable").await;
    assert_eq!(g.told(&mut bob).await, [], "it was already");
    g.c.act(&g.alice, id, "enable").await;
    assert_eq!(g.told(&mut bob).await, [list()]);

    g.c.set_killed(&g.alice, app, true).await;
    assert_eq!(g.told(&mut bob).await, stopped);
    g.c.set_killed(&g.alice, app, false).await;
    assert_eq!(g.told(&mut bob).await, [list()]);

    for (paused, told) in [(true, gone(PanelGone::Stopped)), (false, list())] {
        let change = json!({ "paused": paused });
        let r = g.c.patch_app(&g.alice, app, change).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(g.told(&mut bob).await, [told]);
        // Asked again, nothing changed: each word of it has every app here ask the server.
        let r =
            g.c.patch_app(&g.alice, app, json!({ "paused": paused }))
                .await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(g.told(&mut bob).await, [], "it was already");
    }

    // A version without the panel; then one with it that asks for more and waits for a yes.
    let poll = "[[widgets]]\nid = \"poll\"\nslot = \"channel.details\"\ntitle = \"Poll\"\n";
    g.upgrade("1.1.0", poll).await;
    assert_eq!(g.told(&mut bob).await, stopped);
    let more = ["widgets", "members:read"];
    let toml = app_support::manifest_for("com.example.game", "1.2.0", &more, TWO);
    let r = g.c.upload(&g.alice, app, &toml).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(g.told(&mut bob).await, stopped, "not approved yet");
    let r = g.c.approve(&g.alice, id, "1.2.0", &more).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(g.told(&mut bob).await, [list()]);

    let path = format!("/v1/installations/{id}");
    let r = g.ask(&g.alice, Method::DELETE, &path, None).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(g.told(&mut bob).await, stopped);
}

/// Each time has every app in its channels ask the server.
#[sqlx::test(migrations = "./migrations")]
async fn an_app_is_stopped_and_started_only_so_often(pool: PgPool) {
    let g = Game::new(pool).await;
    let mut last = StatusCode::OK;
    for turn in 0..100 {
        let what = if turn % 2 == 0 { "disable" } else { "enable" };
        let r = g.c.act(&g.alice, g.app.installation.id, what).await;
        last = r.status();
        if last != StatusCode::OK {
            break;
        }
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
}

/// Nobody else ever saw it: that it stopped is no news to them.
#[sqlx::test(migrations = "./migrations")]
async fn a_stopped_trial_thats_shown_doesnt_say_it_went(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("trying").await;
    g.c.act(&g.alice, g.app.installation.id, "disable").await;
    let mut bob = g.watch(&g.bob).await;
    assert_eq!(g.show(&g.alice).await.status(), StatusCode::OK);
    assert_eq!(g.told(&mut bob).await, [list()]);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_that_loses_or_gains_the_channel_is_told(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("shown").await;
    let mut alice = g.watch(&g.alice).await;
    let bot = g.app.installation.bot.id;
    g.ban(Method::PUT, bot).await;
    assert_eq!(g.next(&mut alice).await, gone(PanelGone::BotLeft));
    g.ban(Method::DELETE, bot).await;
    assert_eq!(g.next(&mut alice).await, list());
    g.remove(&g.alice).await;
    assert_eq!(g.next(&mut alice).await, gone(PanelGone::Removed));

    // By name, in a private channel.
    let private = g.c.s.a_private;
    let member = format!("/v1/channels/{private}/members/{bot}");
    let r = g.ask(&g.alice, Method::PUT, &member, None).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = g.add_in(&g.alice, private, "scores", "shown").await;
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(g.next_anywhere(&mut alice).await, (private, list()));
    for (method, told) in [
        (Method::DELETE, gone(PanelGone::BotLeft)),
        (Method::PUT, list()),
    ] {
        let r = g.ask(&g.alice, method, &member, None).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        assert_eq!(g.next_anywhere(&mut alice).await, (private, told));
    }
}

/// Nothing changes for the bot itself, so nobody else is told: it's kept out with whoever
/// holds its token.
#[sqlx::test(migrations = "./migrations")]
async fn a_bot_kept_out_with_its_tokens_holder_is_told(pool: PgPool) {
    let config = Config {
        account_every: Duration::from_millis(50),
        ..quick()
    };
    let g = Game::with(pool, config).await;
    let (cleo, cleo_token) = g.c.joined("cleo", g.c.s.ws_a, "admin").await;
    g.added("shown").await;
    let mut bob = g.watch(&g.bob).await;
    let id = g.app.installation.id;
    let left = gone(PanelGone::BotLeft);
    let rotated = async |token: &str| {
        let r = g.c.act(token, id, "token").await;
        assert_eq!(r.status(), StatusCode::OK);
    };

    rotated(&cleo_token).await;
    assert_eq!(g.next(&mut bob).await, list());
    g.ban(Method::PUT, cleo).await;
    assert_eq!(g.next(&mut bob).await, left);
    g.ban(Method::DELETE, cleo).await;
    assert_eq!(g.next(&mut bob).await, list());

    // A ban that ends by itself.
    g.ban(Method::PUT, cleo).await;
    assert_eq!(g.next(&mut bob).await, left);
    g.sql("UPDATE channel_bans SET until = now() - interval '1 second'")
        .await;
    yapp_server::channel_bans::forget_ended(g.c.srv.state())
        .await
        .unwrap();
    assert_eq!(g.next(&mut bob).await, list());

    // Someone else makes a token.
    g.ban(Method::PUT, cleo).await;
    assert_eq!(g.next(&mut bob).await, left);
    rotated(&g.alice).await;
    assert_eq!(g.next(&mut bob).await, list());

    // Cleo's account goes, and what kept them out with it.
    g.ban(Method::DELETE, cleo).await;
    rotated(&cleo_token).await;
    assert_eq!(g.next(&mut bob).await, list());
    g.ban(Method::PUT, cleo).await;
    assert_eq!(g.next(&mut bob).await, left);
    let ask = (g.c.http.post(g.c.url("/v1/account/delete")))
        .bearer_auth(&cleo_token)
        .header("yapp-features", "account.v1")
        .json(&json!({ "password": PW, "username": "cleo" }));
    assert!(ask.send().await.unwrap().status().is_success());
    g.sql("UPDATE account_deletions SET requested_at = now() - interval '8 days'")
        .await;
    assert_eq!(g.next(&mut bob).await, list());
}

/// A new token or address may let a bot in, or keep it out, so who's in the channels may be
/// others than an open app shows.
#[sqlx::test(migrations = "./migrations")]
async fn a_new_token_has_open_apps_ask_who_is_there(pool: PgPool) {
    let g = Game::new(pool).await;
    let (_, cleo) = g.c.joined("cleo", g.c.s.ws_a, "admin").await;
    let mut bob = g.c.gateway_with(&g.bob, &["directory.v1"]).await;
    let asks_again = async |bob: &mut Ws| {
        next_matching(bob, "the lists again", |f| {
            matches!(f, ServerFrame::DirectoryChanged).then_some(())
        })
        .await;
    };
    let r = g.c.act(&cleo, g.app.installation.id, "token").await;
    assert_eq!(r.status(), StatusCode::OK);
    asks_again(&mut bob).await;
}

// ---- Quiet ----

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_is_heard_when_it_calls_and_while_its_gateway_is_open(pool: PgPool) {
    let g = Game::new(pool).await;
    assert_eq!(g.heard().await, None);
    g.c.bot_me(&g.app.token).await;
    let first = g.heard().await.expect("heard");
    // Noted once a minute.
    g.c.bot_me(&g.app.token).await;
    assert_eq!(g.heard().await, Some(first));
    g.sql(LONG_AGO).await;
    g.c.bot_me(&g.app.token).await;
    assert!(g.heard().await > Some(first));

    // Switched off, it isn't.
    g.c.act(&g.alice, g.app.installation.id, "disable").await;
    g.sql(LONG_AGO).await;
    let before = g.heard().await;
    let r = g.c.bot_me(&g.app.token).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(g.heard().await, before);
    g.c.act(&g.alice, g.app.installation.id, "enable").await;

    // An open gateway, though it sends nothing.
    let _bot = gateway(&g.c, &g.app.token).await;
    let before = g.heard().await;
    g.sql(LONG_AGO).await;
    assert!(comes_true(async || g.heard().await >= before).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_page_that_says_how_long_it_holds_is_quiet_after_that(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("shown").await;
    let mut page = page();
    page["fresh_for"] = json!(60);
    g.sent(&page).await;
    assert_eq!(g.quiet().await, None);
    g.sql("UPDATE app_panels SET sent_at = now() - interval '65 seconds'")
        .await;
    assert_eq!(g.quiet().await, None, "it's noted to ten seconds");
    g.sql("UPDATE app_panels SET sent_at = now() - interval '71 seconds'")
        .await;
    let PanelAnswer::Page { sent_at, .. } = g.page(&g.bob, "").await else {
        panic!("a page");
    };
    assert_eq!(g.quiet().await, Some(sent_at));
    // The same page again is enough.
    g.sent(&page).await;
    assert_eq!(g.quiet().await, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn without_that_its_quiet_an_hour_after_its_bot_was_heard(pool: PgPool) {
    let g = Game::new(pool).await;
    g.added("shown").await;
    g.sent(&page()).await;
    g.sql("UPDATE app_panels SET sent_at = now() - interval '2 days'")
        .await;
    assert_eq!(g.quiet().await, None);
    g.sql("UPDATE app_installations SET heard_at = now() - interval '61 minutes'")
        .await;
    assert!(g.quiet().await.is_some());
    assert_eq!(g.quiet().await, g.heard().await);

    // What waits for the bot would be tried at the address, and fail at any moment.
    g.sql("DELETE FROM app_events").await;
    // A webhook bot has no reason to call: only if it didn't answer either.
    g.sql("UPDATE apps SET webhook_url = 'https://example.com/hook'")
        .await;
    assert_eq!(g.quiet().await, None);
    g.sql("UPDATE app_installations SET last_delivery_error = 'HTTP 500'")
        .await;
    assert_eq!(g.quiet().await, g.heard().await);

    // Stopped, it's said to be that.
    g.c.act(&g.alice, g.app.installation.id, "disable").await;
    let managers = g.list(&g.alice).await;
    assert_eq!(
        (managers[0].why, managers[0].quiet_since),
        (Some(PanelGone::Stopped), None)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_webhook_that_answers_is_heard(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (hook, addr) = Hook::start(0).await;
    let (id, scopes) = ("com.example.hook", ["messages:read"]);
    let events = hooks::MESSAGE_EVENTS;
    let (_, app) = c.hooked_app(&alice, id, &scopes, events, Some(addr)).await;
    c.says(&alice, c.s.a_general, "anyone?").await;
    hook.until("the message", |r| !r.is_empty()).await;
    let heard = comes_true(async || {
        sqlx::query_scalar("SELECT heard_at IS NOT NULL FROM app_installations WHERE id = $1")
            .bind(app.installation.id.as_uuid())
            .fetch_one(&c.pool)
            .await
            .unwrap()
    });
    assert!(heard.await);
}

// ---- A crowd ----

/// A connection to `channel` that speaks no feature.
pub(super) fn connection(
    hub: &yapp_server::hub::Hub,
    channel: ChannelId,
    (user, session): (UserId, yapp_domain::SessionId),
    tx: tokio::sync::mpsc::Sender<yapp_server::hub::EncodedFrame>,
) -> yapp_server::hub::Registration {
    yapp_server::hub::Registration {
        conn: hub.next_conn_id(),
        user,
        session,
        channels: vec![channel],
        channels_as_of: std::time::Instant::now(),
        tx,
        kill: yapp_server::hub::KillSwitch::new(),
        chosen: Default::default(),
        presence_rev: 0,
        blocks: Default::default(),
        wants_presence: false,
        wants_voice: false,
        wants_typing: false,
        wants_directory: false,
        wants_calls: false,
        wants_threads: false,
        wants_thread_follows: false,
        wants_forums: false,
        wants_moderation: false,
        wants_reminders: false,
        wants_account: false,
        wants_profile_extras: false,
        wants_dm_requests: false,
        wants_voice_pings: false,
        wants_friends: false,
        wants_direct_calls: false,
        wants_inbox: false,
        wants_voice_host: false,
        wants_soundboard: false,
        wants_thrown: false,
        wants_terminals: false,
        wants_company: false,
        wants_asides: false,
        wants_passkeys: false,
        wants_events: false,
        wants_panels: false,
        wants_later: false,
        wants_games_together: false,
        wants_games_score: false,
        wants_live_lines: false,
    }
}

/// Each app that hears asks the server, so a crowd hears in turns; and by its turn, only who
/// still reads the channel.
#[tokio::test]
async fn a_crowd_hears_in_turns() {
    use yapp_server::hub::{Audience, Hub, Registration};
    let (hub, channel) = (Hub::new(4), ChannelId::new());
    let connect = |wants_panels| {
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        let user = UserId::new();
        let device = (user, yapp_domain::SessionId::new());
        hub.register(Registration {
            wants_panels,
            ..connection(&hub, channel, device, tx)
        });
        (user, rx)
    };
    let _older: Vec<_> = (0..100).map(|_| connect(false)).collect();
    let mut people: Vec<_> = (0..100).map(|_| connect(true)).collect();
    assert!(
        !hub.is_crowd(channel, Audience::Panels),
        "a hundred at once"
    );
    people.extend((0..50).map(|_| connect(true)));
    people.sort_by_key(|(user, _)| *user);
    assert!(hub.is_crowd(channel, Audience::Panels));

    let went = Vec::new();
    let frame = ServerFrame::PanelsChanged {
        channel_id: channel,
        went,
    };
    let mut told = Box::pin(hub.publish_in_turns(channel, &frame, Audience::Panels));
    let first = tokio::time::timeout(Duration::from_millis(100), &mut told).await;
    assert!(first.is_err(), "there's another turn");
    let heard = |people: &mut Vec<(UserId, tokio::sync::mpsc::Receiver<_>)>| {
        let hears = people.iter_mut().map(|(_, rx)| rx.try_recv().is_ok());
        hears.filter(|heard| *heard).count()
    };
    assert_eq!(heard(&mut people), 100);
    hub.channel_lost(people[149].0, channel);
    // What they're told of that is no panel.
    while people[149].1.try_recv().is_ok() {}
    told.await;
    assert_eq!(heard(&mut people), 49);
}
