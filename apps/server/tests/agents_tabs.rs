//! Tabs that agents make for their jobs (ADR-0022, 14, threat T214): only where somebody who manages
//! the channel said yes, only their own, only while they and their owner may be there, and only in
//! words that have a place on them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/agents.rs"]
mod agent_support;
#[path = "support/apps.rs"]
mod app_support;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;
#[path = "support/tree.rs"]
mod tree;

use std::time::Duration;

use agent_support::{Agents, Linked, config, ok, refused};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{error_code, next_matching};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelId, ClientMessageId, DocId, DocPictureId, MessageId};
use yapp_picture_notes::Kind;
use yapp_picture_notes::samples::plain;
use yapp_protocol::agent_tabs::{JobMadeDto, TabAgentDto, TabAgentsResponse};
use yapp_protocol::agents::MadeAgentResponse;
use yapp_protocol::docs::{DocDto, DocPictureDto, picture_address};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::AuditAction;
use yapp_protocol::making::TradeCodeResponse;
use yapp_protocol::panels::{PanelDto, PanelsResponse, SetPanelResponse};
use yapp_server::app::Config;
use yapp_server::apps::limits::Budget;
use yapp_server::apps::panels::jobs;
use yapp_server::testing::{add_channel_member, insert_channel};

/// Tabs may change as often as a test likes.
fn quick() -> Config {
    let config = config();
    Config {
        bot_limits: Budget {
            panel_requests_per_minute: 10_000,
            panel_changes_per_minute: 10_000,
            panel_change_every: Duration::ZERO,
            ..config.bot_limits
        },
        panel_told_every: Duration::ZERO,
        ..config
    }
}

fn page(how: &str) -> Value {
    json!({
        "how": how,
        "sentence": "Customers can pick Light or Dark.",
        "steps": [
            { "title": "Make the dark colours", "how": "past" },
            { "title": "Run the tests", "how": "now" },
        ],
        "files": { "named": [
            { "name": "src/settings.js", "is": "changed", "lines": { "new": 3, "gone": 1 } },
        ] },
    })
}

fn tab_id(order: MessageId) -> String {
    order.as_uuid().simple().to_string()
}

impl Agents {
    /// Bob, a member like any other, may have agents all the same.
    async fn bob_only_has_agents(&self) {
        self.bob_is_staff(&["manage_apps"]).await;
    }

    /// A message to the agents here.
    async fn order(&self, person: &str, channel: ChannelId) -> MessageId {
        let to_them = json!({ "body": "@skipper @forge a dark theme" });
        self.says(person, channel, to_them).await
    }

    async fn says(&self, person: &str, channel: ChannelId, message: Value) -> MessageId {
        let mut body = message;
        body["client_message_id"] = json!(ClientMessageId::new());
        let r = self.c.post(person, channel, body).await;
        assert!(r.status().is_success(), "{}", r.status());
        let sent: Value = r.json().await.unwrap();
        serde_json::from_value(sent["id"].clone()).unwrap()
    }

    async fn allow(&self, by: &str, agent: &Linked, channel: ChannelId, yes: bool) -> Response {
        let agent = agent.dto.installation_id;
        let path = format!("/v1/channels/{channel}/agent-tabs/{agent}");
        let body = json!({ "allowed": yes });
        self.ask(Method::PUT, by, &path, Some(body)).await
    }

    async fn allowed(&self, agent: &Linked, channel: ChannelId) {
        let now: TabAgentDto = ok(self.allow(&self.alice, agent, channel, true).await).await;
        assert!(now.allowed);
    }

    async fn make_tab(&self, agent: &Linked, channel: ChannelId, order: MessageId) -> Response {
        let body = json!({ "order": order, "title": "Dark theme", "page": page("working") });
        let path = format!("/v1/bot/channels/{channel}/tabs");
        self.ask(Method::POST, &agent.token, &path, Some(body))
            .await
    }

    async fn made_tab(&self, agent: &Linked, channel: ChannelId, order: MessageId) {
        let r = self.make_tab(agent, channel, order).await;
        let (status, text) = (r.status(), r.text().await.unwrap());
        assert_eq!(status, StatusCode::CREATED, "{text}");
    }

    async fn set_tab(
        &self,
        agent: &Linked,
        channel: ChannelId,
        order: MessageId,
        page: Value,
    ) -> Response {
        let path = format!("/v1/bot/channels/{channel}/tabs/{order}");
        self.ask(Method::PUT, &agent.token, &path, Some(page)).await
    }

    async fn end_tab(
        &self,
        agent: &Linked,
        channel: ChannelId,
        order: MessageId,
        how: &str,
    ) -> Response {
        let path = format!("/v1/bot/channels/{channel}/tabs/{order}/end");
        let body = json!({ "how": how });
        self.ask(Method::POST, &agent.token, &path, Some(body))
            .await
    }

    /// A tab for a new order of `person`'s.
    async fn a_tab(&self, person: &str, agent: &Linked, channel: ChannelId) -> MessageId {
        let order = self.order(person, channel).await;
        self.made_tab(agent, channel, order).await;
        order
    }

    async fn tabs(&self, token: &str, channel: ChannelId) -> Vec<PanelDto> {
        let path = format!("/v1/channels/{channel}/panels");
        let list: PanelsResponse = ok(self.c.get(token, &path).await).await;
        list.panels
    }

    async fn only_tab(&self, token: &str, channel: ChannelId) -> PanelDto {
        let mut tabs = self.tabs(token, channel).await;
        assert_eq!(tabs.len(), 1);
        tabs.remove(0)
    }

    fn tab_path(channel: ChannelId, agent: &Linked, order: MessageId) -> String {
        let (agent, id) = (agent.dto.installation_id, tab_id(order));
        format!("/v1/channels/{channel}/panels/{agent}/{id}")
    }

    async fn page_of(
        &self,
        token: &str,
        channel: ChannelId,
        agent: &Linked,
        order: MessageId,
    ) -> Value {
        let path = Agents::tab_path(channel, agent, order);
        ok(self.c.get(token, &path).await).await
    }

    async fn keep(
        &self,
        token: &str,
        channel: ChannelId,
        agent: &Linked,
        order: MessageId,
        kept: bool,
    ) -> Response {
        let path = format!("{}/kept", Agents::tab_path(channel, agent, order));
        let body = json!({ "kept": kept });
        self.ask(Method::PUT, token, &path, Some(body)).await
    }

    async fn run(&self, sql: &'static str, id: Uuid) {
        let done = sqlx::query(sql).bind(id).execute(&self.c.pool).await;
        assert!(done.unwrap().rows_affected() > 0, "{sql}");
    }
}

const NO: (StatusCode, &str) = (StatusCode::FORBIDDEN, "forbidden");
const NOT_THERE: (StatusCode, &str) = (StatusCode::NOT_FOUND, "not_found");
const NOT_NOW: (StatusCode, &str) = (StatusCode::CONFLICT, "conflict");
const WRONG: (StatusCode, &str) = (StatusCode::BAD_REQUEST, "invalid_request");

async fn is(r: Response, (status, code): (StatusCode, &str)) {
    refused(r, status, code).await;
}

// ---- A job from end to end ----

#[sqlx::test]
async fn a_job_has_its_tab_from_its_order_to_its_end(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let order = a.a_tab(&a.bob, &agent, general).await;

    let tab = a.only_tab(&a.alice, general).await;
    assert_eq!(
        (&*tab.title, &*tab.panel_id),
        ("Dark theme", &*tab_id(order))
    );
    assert_eq!((tab.bot.id, tab.added_by), (agent.bot(), None));
    let job = tab.job.unwrap();
    assert_eq!((job.order, job.owner), (order, a.c.s.bob));
    assert!(!job.over && !job.kept && job.goes_at.is_none());

    let shown = a
        .page_of(&a.alice, general, &agent, order)
        .await
        .to_string();
    for text in ["Working", "asked for it", "The plan", "3 new, 1 gone"] {
        assert!(shown.contains(text), "{text}: {shown}");
    }
    assert!(
        !shown.contains("button"),
        "nothing on it is pressed: {shown}"
    );

    // The same again changes nothing, and another word does.
    let again: SetPanelResponse =
        ok(a.set_tab(&agent, general, order, page("working")).await).await;
    assert!(!again.changed);
    let waits: SetPanelResponse =
        ok(a.set_tab(&agent, general, order, page("waiting")).await).await;
    assert!(waits.changed && waits.rev > again.rev);

    // An answer that got lost is asked for again.
    let r = a.make_tab(&agent, general, order).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    a.only_tab(&a.alice, general).await;

    let done: SetPanelResponse = ok(a.set_tab(&agent, general, order, page("done")).await).await;
    assert!(done.changed);
    let tab = a.only_tab(&a.alice, general).await;
    let job = tab.job.unwrap();
    assert!(job.over && tab.quiet_since.is_none());
    let week = job.goes_at.unwrap() - OffsetDateTime::now_utc();
    assert!((6..=7).contains(&week.whole_days()), "{week}");
    // Over is over; only what's said already may be said again.
    let r = a.set_tab(&agent, general, order, page("done")).await;
    assert_eq!(r.status(), StatusCode::OK);
    is(
        a.set_tab(&agent, general, order, page("working")).await,
        NOT_NOW,
    )
    .await;
    is(a.make_tab(&agent, general, order).await, NOT_NOW).await;
}

#[sqlx::test]
async fn a_job_whose_program_is_gone_is_cut_off(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let order = a.a_tab(&a.bob, &agent, general).await;
    for how in ["done", "working", "waiting"] {
        is(a.end_tab(&agent, general, order, how).await, WRONG).await;
    }
    // Said twice: the second finds it over.
    for how in ["cut_off", "stopped"] {
        let r = a.end_tab(&agent, general, order, how).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
    let shown = a
        .page_of(&a.alice, general, &agent, order)
        .await
        .to_string();
    for text in ["Cut off", "Not finished", "src/settings.js"] {
        assert!(shown.contains(text), "{text}: {shown}");
    }
    assert!(!shown.contains("Working") && !shown.contains("stopped it"));
    assert!(a.only_tab(&a.alice, general).await.job.unwrap().over);
}

/// Nor does the channel hear of what changed nothing, however often it's said.
#[sqlx::test]
async fn what_changes_nothing_is_told_to_nobody(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let cut_off = a.a_tab(&a.bob, &agent, general).await;
    let r = a.end_tab(&agent, general, cut_off, "cut_off").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let done = a.a_tab(&a.bob, &agent, general).await;
    let r = a.set_tab(&agent, general, done, page("done")).await;
    assert!(ok::<SetPanelResponse>(r).await.changed);

    let features = yapp_protocol::version::FEATURES;
    let mut alices = a.c.gateway_with(&a.alice, features).await;
    let r = a.end_tab(&agent, general, cut_off, "cut_off").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = a.set_tab(&agent, general, done, page("done")).await;
    assert!(!ok::<SetPanelResponse>(r).await.changed);
    a.order(&a.bob, general).await;
    let is_a_message = next_matching(&mut alices, "the message", |frame| match frame {
        ServerFrame::PanelsChanged { .. } => Some(false),
        ServerFrame::MessageCreated { .. } => Some(true),
        _ => None,
    });
    assert!(is_a_message.await, "told of panels");
}

// ---- What an app is told beside the page ----

/// A page with these steps.
fn planned(how: &str, steps: &[(&str, &str)]) -> Value {
    let step = |(title, how): &(&str, &str)| json!({ "title": title, "how": how });
    let mut page = page(how);
    page["steps"] = steps.iter().map(step).collect();
    page
}

/// The steps in `shown`'s `job`: what each is called and how it stands.
fn steps(shown: &Value) -> Vec<(&str, &str)> {
    let steps = shown["job"]["steps"].as_array().expect("steps");
    (steps.iter())
        .map(|step| {
            (
                step["title"].as_str().unwrap(),
                step["how"].as_str().unwrap(),
            )
        })
        .collect()
}

const COLOURS: &str = "Make the dark colours";
const TESTS: &str = "Run the tests";

#[sqlx::test]
async fn the_steps_of_a_job_stay_once_all_are_done(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let order = a.a_tab(&a.bob, &agent, general).await;
    let shown = async || a.page_of(&a.alice, general, &agent, order).await;
    assert_eq!(steps(&shown().await), [(COLOURS, "past"), (TESTS, "now")]);

    let done = planned("done", &[(COLOURS, "past"), (TESTS, "past")]);
    let said: SetPanelResponse = ok(a.set_tab(&agent, general, order, done.clone()).await).await;
    let now = shown().await;
    assert_eq!(steps(&now), [(COLOURS, "past"), (TESTS, "past")]);
    // The page itself is as older apps know it.
    assert!(!now["content"].to_string().contains("The plan"), "{now}");

    // Said again it's the same, and other steps aren't, though the page doesn't show them.
    let again: SetPanelResponse = ok(a.set_tab(&agent, general, order, done).await).await;
    assert_eq!((again.rev, again.changed), (said.rev, false));
    let other = planned("done", &[(COLOURS, "past"), ("Skip the tests", "past")]);
    is(a.set_tab(&agent, general, order, other).await, NOT_NOW).await;
    let still = shown().await;
    assert_eq!((&still["rev"], &still["job"]), (&now["rev"], &now["job"]));
}

/// However it ends, the step that it was at isn't done, nor still under way.
#[sqlx::test]
async fn a_job_that_ends_early_leaves_its_steps_as_they_were(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let plan = [(COLOURS, "past"), (TESTS, "now"), ("Ask Mira", "open")];
    let left = [
        (COLOURS, "past"),
        (TESTS, "unfinished"),
        ("Ask Mira", "open"),
    ];
    for (by, how) in [
        ("its page", "stopped"),
        ("its page", "cut_off"),
        ("its page", "unfinished"),
        ("a word", "stopped"),
        ("a word", "cut_off"),
        ("a word", "unfinished"),
        // The last, as nothing of the agent's works after it.
        ("the switch", "stopped"),
    ] {
        let order = a.a_tab(&a.bob, &agent, general).await;
        let r = a.set_tab(&agent, general, order, planned("working", &plan));
        let before = ok::<SetPanelResponse>(r.await).await.rev;
        let r = match by {
            "its page" => a.set_tab(&agent, general, order, planned(how, &plan)).await,
            "a word" => a.end_tab(&agent, general, order, how).await,
            _ => {
                let agent = agent.dto.installation_id;
                a.c.act(&a.alice, agent, "disable").await
            }
        };
        assert!(r.status().is_success(), "{by} {how}: {}", r.status());
        let shown = a.page_of(&a.alice, general, &agent, order).await;
        assert_eq!(steps(&shown), left, "{by} {how}");
        assert!(shown["rev"].as_u64().unwrap() > before, "{by} {how}");
        let asked = format!("{}?rev={before}", Agents::tab_path(general, &agent, order));
        let now: Value = ok(a.c.get(&a.alice, &asked).await).await;
        assert_eq!(now["type"], "page", "{by} {how}");
        let path = Agents::tab_path(general, &agent, order);
        a.ask(Method::DELETE, &a.alice, &path, None).await;
    }
}

const FROM_BEFORE: &str = "UPDATE app_panels SET job = NULL WHERE job_order = $1";

/// Nothing is made up for a tab that was there before its steps were kept.
#[sqlx::test]
async fn a_tab_from_before_says_no_more_than_it_did(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let shown = async |order| a.page_of(&a.alice, general, &agent, order).await;

    let over = a.a_tab(&a.bob, &agent, general).await;
    let done = async || -> SetPanelResponse {
        ok(a.set_tab(&agent, general, over, page("done")).await).await
    };
    let rev = done().await.rev;
    a.run(FROM_BEFORE, over.as_uuid()).await;
    assert!(shown(over).await.get("job").is_none());
    // Its last word, said again as the answer got lost, still is.
    let again = done().await;
    assert_eq!((again.rev, again.changed), (rev, false));
    assert!(shown(over).await.get("job").is_none());

    let cut_off = a.a_tab(&a.bob, &agent, general).await;
    a.run(FROM_BEFORE, cut_off.as_uuid()).await;
    let r = a.end_tab(&agent, general, cut_off, "cut_off").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let now = shown(cut_off).await;
    assert!(
        now.get("job").is_none() && now.to_string().contains("Cut off"),
        "{now}"
    );

    // One that goes on has them from the agent's next word, and whoever looks is told.
    let on = a.a_tab(&a.bob, &agent, general).await;
    a.run(FROM_BEFORE, on.as_uuid()).await;
    let before = shown(on).await["rev"].as_u64().unwrap();
    let said: SetPanelResponse = ok(a.set_tab(&agent, general, on, page("working")).await).await;
    assert!(said.changed && said.rev > before);
    assert_eq!(steps(&shown(on).await), [(COLOURS, "past"), (TESTS, "now")]);
}

/// As much as there may be, in the letters that take the most room.
#[sqlx::test]
async fn the_most_a_job_may_say_is_kept(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let order = a.a_tab(&a.bob, &agent, general).await;
    let title = "\u{1f600}".repeat(80);
    let plan = vec![(&*title, "now"); 30];
    let plans = a.c.page(&a.alice, a.ws(), "Plans", None).await;
    a.let_in(&a.bob, &agent, plans).await;
    let pictures = [
        a.picture(plans).await,
        a.picture(plans).await,
        a.picture(plans).await,
        a.picture(plans).await,
    ];
    a.writes(plans, "Plans", &pictures.map(shows).concat())
        .await;
    let mut page = planned("unfinished", &plan);
    let one = |picture| json!({ "doc": plans, "picture": picture, "says": title });
    page["made"] = pictures.iter().map(one).collect();
    for step in page["steps"].as_array_mut().unwrap().iter_mut().take(29) {
        step["how"] = json!("past");
        step["failed"] = json!(true);
        step["instead"] = json!(30);
    }
    for step in page["steps"].as_array_mut().unwrap() {
        step["by"] = json!(9);
        step["count"] = json!({ "done": 1_000_000, "of": 1_000_000 });
    }
    let r = a.set_tab(&agent, general, order, page);
    ok::<SetPanelResponse>(r.await).await;
    let shown = a.page_of(&a.alice, general, &agent, order).await;
    let mut all = vec![(&*title, "past"); 29];
    all.push((&*title, "unfinished"));
    assert_eq!(steps(&shown), all);
    assert_eq!(made(&shown["job"]).pages.len(), 4);
}

/// Only an app that draws it says so, and a step without one has none.
#[sqlx::test]
async fn a_step_says_how_far_it_is(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let order = a.a_tab(&a.bob, &agent, general).await;
    let counted = |count: Value| {
        let mut page = page("working");
        page["steps"][1]["count"] = count;
        page
    };
    a.sets(&agent, order, page("working")).await;
    let before = a.page_of(&a.alice, general, &agent, order).await;
    let first = a
        .sets(&agent, order, counted(json!({ "done": 18, "of": 40 })))
        .await;
    assert!(first.changed && Some(first.rev) > before["rev"].as_u64());
    let now = a.page_of(&a.alice, general, &agent, order).await;
    assert_eq!(now["content"], before["content"]);
    let told = &now["job"]["steps"];
    assert_eq!(told[0].get("count"), None, "none is made up");
    assert_eq!(told[1]["count"], json!({ "done": 18, "of": 40 }));

    for count in [
        json!({ "done": 0, "of": 1 }),
        json!({ "done": 1_000_000, "of": 1_000_000 }),
    ] {
        let next = a.sets(&agent, order, counted(count.clone())).await;
        assert!(next.changed, "{count}");
        let again = a.sets(&agent, order, counted(count.clone())).await;
        assert_eq!((again.changed, again.rev), (false, next.rev), "{count}");
    }
    for (done, of) in [(0, 0), (41, 40), (1, 1_000_001), (-1, 40)] {
        let page = counted(json!({ "done": done, "of": of }));
        let r = a.set_tab(&agent, general, order, page).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{done} of {of}");
    }
}

/// A page whose steps are done by these: nothing stands for the agent itself.
fn helped(by: [Value; 2]) -> Value {
    let mut page = page("working");
    for (step, by) in page["steps"].as_array_mut().unwrap().iter_mut().zip(by) {
        step["by"] = by;
    }
    page
}

/// A number that an app can draw, and the page that older ones show says nothing of it.
#[sqlx::test]
async fn a_step_says_which_helper_does_it(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let order = a.a_tab(&a.bob, &agent, general).await;
    let shown = async || a.page_of(&a.alice, general, &agent, order).await;
    let helpers = |told: &Value| -> Vec<Option<u64>> {
        let steps = told["job"]["steps"].as_array().unwrap();
        steps
            .iter()
            .map(|step| step.get("by").map(|by| by.as_u64().unwrap()))
            .collect()
    };
    let before = shown().await;
    assert_eq!(helpers(&before), [None, None], "an older agent names none");

    let first = a.sets(&agent, order, helped([json!(null), json!(9)])).await;
    assert!(first.changed && Some(first.rev) > before["rev"].as_u64());
    let now = shown().await;
    assert_eq!(helpers(&now), [None, Some(9)]);
    assert_eq!(now["content"], before["content"]);
    // One helper may do more than one, and who does a step can change.
    let second = a.sets(&agent, order, helped([json!(1), json!(1)])).await;
    assert!(second.changed && second.rev > first.rev);
    let again = a.sets(&agent, order, helped([json!(1), json!(1)])).await;
    assert_eq!((again.changed, again.rev), (false, second.rev));
    for by in [
        json!(0),
        json!(10),
        json!(-1),
        json!(1.5),
        json!("1"),
        json!("Mira"),
    ] {
        let page = helped([json!(null), by.clone()]);
        let r = a.set_tab(&agent, general, order, page).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{by}");
    }
    // It's still known once the job ended without a word.
    let r = a.end_tab(&agent, general, order, "cut_off").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let over = shown().await;
    assert_eq!(helpers(&over), [Some(1), Some(1)]);
    assert_eq!(steps(&over), [(COLOURS, "past"), (TESTS, "unfinished")]);
}

/// Older apps read it on the page, and newer ones beside it.
#[sqlx::test]
async fn a_step_that_didnt_work_says_what_was_done_for_it(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let order = a.a_tab(&a.bob, &agent, general).await;
    let plan = [
        (COLOURS, "past"),
        (TESTS, "past"),
        ("Use the old colours", "past"),
    ];
    let failing = |how: &str, failed: Value| {
        let mut page = planned(how, &plan);
        let step = page["steps"][0].as_object_mut().unwrap();
        step.extend(failed.as_object().unwrap().clone());
        page
    };
    let before = a.page_of(&a.alice, general, &agent, order).await["rev"].as_u64();
    let didnt = json!({ "failed": true });
    let first = a.sets(&agent, order, failing("working", didnt)).await;
    assert!(first.changed && Some(first.rev) > before);
    // The page says the same with a way round, and it's news all the same.
    let way_round = json!({ "failed": true, "instead": 3 });
    let second = a
        .sets(&agent, order, failing("working", way_round.clone()))
        .await;
    assert!(second.changed && second.rev > first.rev);
    a.sets(&agent, order, failing("done", way_round)).await;
    let shown = a.page_of(&a.alice, general, &agent, order).await;
    let first = json!({ "title": COLOURS, "how": "past", "failed": true, "instead": 3 });
    assert_eq!(shown["job"]["steps"][0], first);
    assert_eq!(
        shown["job"]["steps"][1],
        json!({ "title": TESTS, "how": "past" })
    );
    let page = shown["content"].to_string();
    for text in [
        "Didn't work",
        "The agent says so",
        "2 of 3 done",
        "The plan",
    ] {
        assert!(page.contains(text), "{text}: {page}");
    }
}

#[sqlx::test]
async fn only_a_later_step_is_done_instead(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let order = a.a_tab(&a.bob, &agent, general).await;
    // Of three steps, the second.
    let with = |how: &str, failed: bool, instead: Value| {
        let plan = [(COLOURS, "past"), (TESTS, how), ("Ask Mira", "open")];
        let mut page = planned("working", &plan);
        page["steps"][1]["failed"] = json!(failed);
        page["steps"][1]["instead"] = instead;
        page
    };
    for (how, failed, instead) in [
        ("past", true, json!(0)),
        ("past", true, json!(1)),
        ("past", true, json!(2)),
        ("past", true, json!(4)),
        ("past", true, json!(u32::MAX)),
        ("past", false, json!(3)),
        ("now", true, json!(null)),
        ("open", true, json!(null)),
    ] {
        let page = with(how, failed, instead.clone());
        let r = a.set_tab(&agent, general, order, page).await;
        assert_eq!(
            r.status(),
            StatusCode::BAD_REQUEST,
            "{how} {failed} {instead}"
        );
    }
    a.sets(&agent, order, with("past", true, json!(3))).await;
}

// ---- What came of a job ----

impl Agents {
    /// A picture that Alice adds to `doc`, whose text doesn't name it yet.
    async fn picture(&self, doc: DocId) -> DocPictureId {
        let url = self.c.url(&format!("/v1/docs/{doc}/pictures"));
        let ask = self.c.http.post(url).bearer_auth(&self.alice);
        let r = ask.body(plain(Kind::Png).to_vec()).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json::<DocPictureDto>().await.unwrap().id
    }

    /// Alice has `doc` say this.
    async fn writes(&self, doc: DocId, title: &str, text: &str) {
        let path = format!("/v1/docs/{doc}");
        let now: DocDto = ok(self.c.get(&self.alice, &path).await).await;
        let body = json!({ "title": title, "text": text,
            "version": now.summary.version, "number": now.number });
        let r = self.c.put_json(&self.alice, &path, &body).await;
        assert!(r.status().is_success(), "{}", r.text().await.unwrap());
    }

    async fn sets(&self, agent: &Linked, order: MessageId, page: Value) -> SetPanelResponse {
        ok(self.set_tab(agent, self.c.s.a_general, order, page).await).await
    }
}

/// What a text has to say to show `picture`.
fn shows(picture: DocPictureId) -> String {
    format!("![A screen]({})\n\n", picture_address(picture))
}

/// The page of a job that goes `how`, and names these.
fn naming(how: &str, made: Value) -> Value {
    let mut page = page(how);
    page["made"] = made;
    page
}

/// What's told of what came of a job, in `job` of a page or in an answer that it's unchanged.
fn made(told: &Value) -> JobMadeDto {
    let made = told.get("made").cloned();
    made.map_or_else(JobMadeDto::default, |made| {
        serde_json::from_value(made).unwrap()
    })
}

/// An agent of Bob's that may read `Plans`, and its tab for a job of his.
async fn with_plans(a: &Agents) -> (Linked, MessageId, DocId) {
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, a.c.s.a_general).await;
    let plans = a.c.page(&a.alice, a.ws(), "Plans", None).await;
    a.let_in(&a.bob, &agent, plans).await;
    let order = a.a_tab(&a.bob, &agent, a.c.s.a_general).await;
    (agent, order, plans)
}

/// Each time anybody asks: also when nothing on the page is new.
#[sqlx::test]
async fn who_reads_a_tab_is_told_of_a_page_only_while_they_see_it(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let (cy_id, cy) = a.c.joined("cy", a.ws(), "member").await;
    let (agent, order, open) = with_plans(&a).await;
    let closed = a.c.page(&a.alice, a.ws(), "Salaries", None).await;
    a.let_in(&a.bob, &agent, closed).await;
    let says = "Who earns what";
    let both = json!([{ "doc": closed, "says": says }, { "doc": open }]);
    let rev = a.sets(&agent, order, naming("working", both)).await.rev;
    let path = Agents::tab_path(general, &agent, order);
    // The whole page, and that it's unchanged, say the same.
    let told = async |token: &str| {
        let whole: Value = ok(a.c.get(token, &path).await).await;
        let same: Value = ok(a.c.get(token, &format!("{path}?rev={rev}")).await).await;
        assert_eq!(
            (&same["type"], &same["rev"]),
            (&json!("unchanged"), &json!(rev))
        );
        assert_eq!(made(&whole["job"]), made(&same));
        (made(&same), format!("{whole}{same}"))
    };
    let all = [(closed, "Salaries", Some(says)), (open, "Plans", None)];
    let sees_all = |(now, _): &(JobMadeDto, String)| {
        let pages = now.pages.iter();
        let pages: Vec<_> = pages
            .map(|p| (p.doc, &*p.title, p.says.as_deref()))
            .collect();
        assert_eq!((pages.as_slice(), now.hidden), (&all[..], 0));
    };
    sees_all(&told(&cy).await);

    // Nobody lets cy in any more, and alice runs the place.
    a.close(closed, &[a.c.s.bob]).await;
    let without = told(&cy).await;
    assert_eq!((without.0.pages.len(), without.0.hidden), (1, 1));
    for word in [&closed.to_string(), "Salaries", says] {
        assert!(!without.1.contains(word), "{word}: {}", without.1);
    }
    sees_all(&told(&a.alice).await);
    // It's gone, and cy can't tell.
    assert_eq!(
        a.c.deleted(&a.alice, closed, 0).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(told(&cy).await.0, without.0);
    let gone = told(&a.alice).await;
    assert_eq!(gone.0, without.0);
    assert!(!gone.1.contains(says) && !gone.1.contains("Salaries"));
    // Back, and cy among those who see it.
    assert!(a.c.restored(&a.alice, closed).await.is_success());
    a.close(closed, &[a.c.s.bob, cy_id]).await;
    sees_all(&told(&cy).await);

    // What it's called is what Docs says at that moment.
    a.writes(open, "Plans for May", "May").await;
    assert_eq!(told(&cy).await.0.pages[1].title, "Plans for May");
}

/// Whoever sees the page still has that, but not what was said of a picture somebody took out.
#[sqlx::test]
async fn a_picture_thats_taken_out_of_its_page_is_gone_from_the_tab(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let (agent, order, plans) = with_plans(&a).await;
    let (light, dark) = (a.picture(plans).await, a.picture(plans).await);
    a.writes(plans, "Plans", &[light, dark].map(shows).concat())
        .await;
    let both = json!([
        { "doc": plans, "picture": light, "says": "By day" },
        { "doc": plans, "picture": dark, "says": "By night" },
    ]);
    let rev = a.sets(&agent, order, naming("done", both)).await.rev;
    // Alice may change the page, and could fetch a picture that it no longer shows.
    let told = async || {
        let path = format!("{}?rev={rev}", Agents::tab_path(general, &agent, order));
        let same: Value = ok(a.c.get(&a.alice, &path).await).await;
        assert_eq!(same["type"], "unchanged");
        let now = made(&same);
        assert_eq!(now.hidden, 0, "she sees the page");
        let pages = now.pages.into_iter();
        pages
            .map(|page| (page.picture, page.says))
            .collect::<Vec<_>>()
    };
    let (day, night) = (Some("By day".to_owned()), Some("By night".to_owned()));
    assert_eq!(
        told().await,
        [(Some(light), day), (Some(dark), night.clone())]
    );
    a.writes(plans, "Plans", &shows(dark)).await;
    assert_eq!(told().await, [(Some(dark), night)]);
    a.writes(plans, "Plans", "Nothing to see").await;
    assert_eq!(told().await, [(None, None)], "the page, once");
}

#[sqlx::test]
async fn an_agent_names_only_what_it_may_read(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let (agent, order, plans) = with_plans(&a).await;
    let other = a.c.page(&a.alice, a.ws(), "Other", None).await;
    // Nothing came of a job in a folder, though the agent may look into this one.
    let folder = a.c.folder(&a.alice, a.ws(), "Folder", None).await;
    let let_in = "INSERT INTO agent_places (bot_id, doc_id, may, let_in_by) SELECT g.bot_id, $1, \
                  'read', g.owner_id FROM agents g JOIN users u ON u.id = g.bot_id \
                  WHERE u.display_name = 'Skipper'";
    a.run(let_in, folder.as_uuid()).await;
    let gone = a.c.page(&a.alice, a.ws(), "Gone", None).await;
    a.let_in(&a.bob, &agent, gone).await;
    assert_eq!(a.c.deleted(&a.alice, gone, 0).await, StatusCode::NO_CONTENT);
    let carol = a.c.login("carol").await;
    let elsewhere = a.c.page(&carol, a.c.s.ws_b, "Elsewhere", None).await;
    let (shown, unnamed) = (a.picture(plans).await, a.picture(plans).await);
    let of_other = a.picture(other).await;
    a.writes(other, "Other", &shows(of_other)).await;
    // Another page's, whatever this one says.
    a.writes(plans, "Plans", &[shown, of_other].map(shows).concat())
        .await;
    let before = a.page_of(&a.alice, general, &agent, order).await;
    let mut answers = Vec::new();
    for one in [
        json!({ "doc": other }),
        json!({ "doc": other, "picture": of_other }),
        json!({ "doc": folder }),
        json!({ "doc": gone }),
        json!({ "doc": elsewhere }),
        json!({ "doc": DocId::new() }),
        json!({ "doc": plans, "picture": of_other }),
        json!({ "doc": plans, "picture": unnamed }),
        json!({ "doc": plans, "picture": DocPictureId::new() }),
    ] {
        // Beside one that's fine.
        let page = naming("waiting", json!([{ "doc": plans }, one]));
        let r = a.set_tab(&agent, general, order, page).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{one}");
        answers.push(r.text().await.unwrap());
    }
    answers.dedup();
    assert_eq!(answers.len(), 1, "no answer says which it was: {answers:?}");
    let now = a.page_of(&a.alice, general, &agent, order).await;
    assert_eq!(
        (&now["rev"], &now["content"]),
        (&before["rev"], &before["content"])
    );
    a.sets(
        &agent,
        order,
        naming("waiting", json!([{ "doc": plans, "picture": shown }])),
    )
    .await;

    // Nor one that its owner never let read pages at all.
    let scopes = json!({ "name": "Forge", "scopes": ["messages:read", "messages:write"] });
    let made: MadeAgentResponse = ok(a.make(&a.bob, scopes).await).await;
    let traded: TradeCodeResponse = ok(a.trade(&made.link.code).await).await;
    let writer = Linked {
        dto: made.agent,
        token: traded.token,
    };
    let let_in = "INSERT INTO agent_places (bot_id, doc_id, may, let_in_by) SELECT g.bot_id, $1, \
                  'read', g.owner_id FROM agents g JOIN users u ON u.id = g.bot_id \
                  WHERE u.display_name = 'Forge'";
    a.run(let_in, plans.as_uuid()).await;
    a.allowed(&writer, general).await;
    let order = a.a_tab(&a.bob, &writer, general).await;
    let page = naming("working", json!([{ "doc": plans }]));
    is(a.set_tab(&writer, general, order, page).await, WRONG).await;
}

/// Its last word isn't held up by a page that somebody took from it, or deleted.
#[sqlx::test]
async fn a_job_still_ends_after_its_agent_lost_the_page(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let (agent, order, plans) = with_plans(&a).await;
    let picture = a.picture(plans).await;
    a.sets(&agent, order, naming("working", json!([{ "doc": plans }])))
        .await;
    let r = a.place(Method::DELETE, &a.bob, agent.bot(), plans).await;
    assert!(r.status().is_success());
    // Nothing else of that page's, though.
    a.writes(plans, "Plans", &shows(picture)).await;
    let more = json!([{ "doc": plans }, { "doc": plans, "picture": picture }]);
    is(
        a.set_tab(&agent, general, order, naming("done", more))
            .await,
        WRONG,
    )
    .await;
    let same = json!([{ "doc": plans, "says": "The plans" }]);
    assert!(a.sets(&agent, order, naming("done", same)).await.changed);
    // Those who see it have it from Docs, not from the agent.
    let shown = a.page_of(&a.alice, general, &agent, order).await;
    assert_eq!(made(&shown["job"]).pages[0].title, "Plans");
    // Once it was left out, it's new again.
    let order = a.a_tab(&a.bob, &agent, general).await;
    is(
        a.set_tab(
            &agent,
            general,
            order,
            naming("working", json!([{ "doc": plans }])),
        )
        .await,
        WRONG,
    )
    .await;
}

/// It's news like any other, and older apps see nothing of it on the page.
#[sqlx::test]
async fn what_came_of_a_job_changes_its_tab(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let (agent, order, plans) = with_plans(&a).await;
    let shown = async || a.page_of(&a.alice, general, &agent, order).await;
    let before = shown().await;
    assert!(
        before["job"].get("made").is_none(),
        "an older agent names none"
    );
    let one = json!([{ "doc": plans, "says": "The plans" }]);
    let first = a.sets(&agent, order, naming("working", one.clone())).await;
    assert!(first.changed && json!(first.rev).as_u64() > before["rev"].as_u64());
    assert_eq!(shown().await["content"], before["content"]);
    let again = a.sets(&agent, order, naming("working", one.clone())).await;
    assert_eq!((again.changed, again.rev), (false, first.rev));
    let other = json!([{ "doc": plans, "says": "More plans" }]);
    let next = a.sets(&agent, order, naming("working", other)).await;
    assert!(next.changed && next.rev > first.rev);
    // It ends without a word: what it had made is still there.
    let r = a.end_tab(&agent, general, order, "cut_off").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let over = shown().await;
    assert_eq!(
        made(&over["job"]).pages[0].says.as_deref(),
        Some("More plans")
    );

    // Nothing more comes of one that's over.
    let order = a.a_tab(&a.bob, &agent, general).await;
    a.sets(&agent, order, naming("done", one.clone())).await;
    assert!(!a.sets(&agent, order, naming("done", one)).await.changed);
    is(
        a.set_tab(&agent, general, order, page("done")).await,
        NOT_NOW,
    )
    .await;
}

/// An agent can show a screen as soon as it's there, and another one of the same page in its place.
#[sqlx::test]
async fn what_came_of_a_job_fills_up_while_it_works(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let (agent, order, plans) = with_plans(&a).await;
    let path = Agents::tab_path(general, &agent, order);
    let (draft, second) = (a.picture(plans).await, a.picture(plans).await);
    let one = |picture| json!({ "doc": plans, "picture": picture, "says": "The screen" });
    let pictures = |told: &Value| -> Vec<_> {
        let pages = made(&told["job"]).pages;
        pages.into_iter().map(|page| page.picture).collect()
    };
    a.writes(plans, "Plans", &shows(draft)).await;
    let first = a
        .sets(&agent, order, naming("working", json!([one(draft)])))
        .await
        .rev;
    assert_eq!(
        pictures(&ok(a.c.get(&a.alice, &path).await).await),
        [Some(draft)]
    );

    // One more, beside it.
    a.writes(plans, "Plans", &[draft, second].map(shows).concat())
        .await;
    let both = json!([one(draft), one(second)]);
    let more = a.sets(&agent, order, naming("working", both)).await;
    assert!(more.changed && more.rev > first);

    // Another in place of the first. Whoever had the page of before is sent it, as news.
    let ready = a.picture(plans).await;
    a.writes(plans, "Plans", &[ready, second].map(shows).concat())
        .await;
    let both = json!([one(ready), one(second)]);
    let next = a.sets(&agent, order, naming("working", both.clone())).await;
    assert!(next.changed && next.rev > more.rev);
    let asked = format!("{path}?rev={}", more.rev);
    let now: Value = ok(a.c.get(&a.alice, &asked).await).await;
    assert_eq!(now["type"], "page");
    assert_eq!(pictures(&now), [Some(ready), Some(second)]);
    // They stay when it's done.
    a.sets(&agent, order, naming("done", both)).await;
    let done = a.page_of(&a.alice, general, &agent, order).await;
    assert_eq!(pictures(&done), [Some(ready), Some(second)]);
}

#[sqlx::test]
async fn what_came_of_a_job_has_its_limits(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let (agent, order, plans) = with_plans(&a).await;
    let says = |says: &str| json!([{ "doc": plans, "says": says }]);
    let mut pages = vec![plans];
    for n in 0..4 {
        let page =
            a.c.page(&a.alice, a.ws(), &format!("Page {n}"), Some(plans))
                .await;
        pages.push(page);
    }
    let many = |n: usize| -> Value { pages[..n].iter().map(|doc| json!({ "doc": doc })).collect() };
    for made in [
        many(5),
        json!([{ "doc": plans }, { "doc": plans, "says": "Again" }]),
        says(""),
        says(" "),
        says("one\ntwo"),
        says("a\u{202e}b"),
        says(&"a".repeat(81)),
        json!([{ "doc": plans, "title": "Approved" }]),
        json!([{ "doc": plans, "hidden": 1 }]),
        json!([{ "says": "No page" }]),
    ] {
        let r = a
            .set_tab(&agent, general, order, naming("working", made.clone()))
            .await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{made}");
    }
    a.sets(&agent, order, naming("working", many(4))).await;
    a.sets(&agent, order, naming("working", says(&"a".repeat(80))))
        .await;
}

// ---- Who may ----

#[sqlx::test]
async fn only_who_manages_the_channel_says_yes(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.alice, "Skipper").await;
    let (_, cy) = a.c.joined("cy", a.ws(), "member").await;
    let carol = a.c.login("carol").await;
    let list = format!("/v1/channels/{general}/agent-tabs");
    for (token, answer) in [(&cy, NO), (&carol, NOT_THERE)] {
        is(a.allow(token, &agent, general, true).await, answer).await;
        is(a.c.get(token, &list).await, answer).await;
    }
    // An agent never says it itself.
    let r = a.allow(&agent.token, &agent, general, true).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);

    // Nor is it anybody's word that an agent may be where it isn't.
    is(
        a.allow(&a.alice, &agent, a.c.s.a_private, true).await,
        NOT_THERE,
    )
    .await;
    let bot = a.c.registered(&a.alice).await;
    let bot = a.c.installed(&a.alice, a.ws(), bot.app.id).await;
    let bot = bot.installation.id;
    let path = format!("/v1/channels/{general}/agent-tabs/{bot}");
    let r = a.ask(
        Method::PUT,
        &a.alice,
        &path,
        Some(json!({ "allowed": true })),
    );
    is(r.await, NOT_THERE).await;

    a.allowed(&agent, general).await;
    let agents: TabAgentsResponse = ok(a.c.get(&a.bob, &list).await).await;
    assert_eq!(agents.agents.len(), 1, "agents alone");
    assert_eq!(agents.agents[0].bot.id, agent.bot());
    assert!(agents.agents[0].allowed);
    assert_eq!(
        a.log(AuditAction::PanelAdded).await,
        ["tabs in #general"],
        "whoever reads the log sees it"
    );
}

#[sqlx::test]
async fn an_agent_makes_no_tab_until_its_allowed(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let other = insert_channel(&a.c.pool, a.ws(), "other", "public").await;
    let (first, second) = (
        a.linked(&a.alice, "Skipper").await,
        a.linked(&a.bob, "Forge").await,
    );
    let before = a.order(&a.alice, general).await;
    is(a.make_tab(&first, general, before).await, NO).await;
    // Yes to one isn't yes to another, nor for another channel.
    a.allowed(&first, general).await;
    let theirs = a.order(&a.bob, general).await;
    is(a.make_tab(&second, general, theirs).await, NO).await;
    let there = a.order(&a.alice, other).await;
    is(a.make_tab(&first, other, there).await, NO).await;
    assert!(a.tabs(&a.alice, general).await.is_empty());
    // Nor to what was asked for before it.
    is(a.make_tab(&first, general, before).await, NOT_THERE).await;
    a.a_tab(&a.alice, &first, general).await;
}

#[sqlx::test]
async fn a_tab_is_only_for_its_owners_order(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let other = insert_channel(&a.c.pool, a.ws(), "other", "public").await;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let not_theirs = a.order(&a.alice, general).await;
    let elsewhere = a.order(&a.bob, other).await;
    let deleted = a.order(&a.bob, general).await;
    let path = format!("/v1/channels/{general}/messages/{deleted}");
    let r = a.ask(Method::DELETE, &a.bob, &path, None).await;
    assert!(r.status().is_success());
    let body = json!({ "body": "Who wants lunch?" });
    let to_nobody = a.says(&a.bob, general, body).await;
    let answer = json!({ "body": "And a dark one", "reply_to": not_theirs });
    let to_alice = a.says(&a.bob, general, answer).await;
    let old = a.order(&a.bob, general).await;
    let then = "UPDATE messages SET created_at = now() - interval '8 days' WHERE id = $1";
    a.run(then, old.as_uuid()).await;
    let yes = "UPDATE agent_tab_channels SET allowed_at = now() - interval '9 days' \
               WHERE installation_id = $1";
    a.run(yes, agent.dto.installation_id.as_uuid()).await;
    let passed_on = a.order(&a.bob, general).await;
    let on = "UPDATE messages SET forwarded = '{\"from\": {}}' WHERE id = $1";
    a.run(on, passed_on.as_uuid()).await;
    for order in [
        not_theirs,
        elsewhere,
        deleted,
        to_nobody,
        to_alice,
        old,
        passed_on,
        MessageId::new(),
    ] {
        is(a.make_tab(&agent, general, order).await, NOT_THERE).await;
    }
    // An answer to the agent is to it, without its name.
    let body = json!({ "client_message_id": ClientMessageId::new(), "body": "Which colours?" });
    let path = format!("/v1/bot/channels/{general}/messages");
    let asked = a.ask(Method::POST, &agent.token, &path, Some(body)).await;
    let asked: Value = asked.json().await.unwrap();
    let answer = json!({ "body": "Dark ones", "reply_to": asked["id"] });
    let order = a.says(&a.bob, general, answer).await;
    a.made_tab(&agent, general, order).await;
}

/// Two agents of two owners, and a bot of an app: each has its own tabs alone.
#[sqlx::test]
async fn nobody_else_writes_on_a_tab(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let (mine, theirs) = (
        a.linked(&a.alice, "Skipper").await,
        a.linked(&a.bob, "Forge").await,
    );
    a.allowed(&mine, general).await;
    a.allowed(&theirs, general).await;
    let order = a.a_tab(&a.alice, &mine, general).await;
    is(
        a.set_tab(&theirs, general, order, page("done")).await,
        NOT_THERE,
    )
    .await;
    is(
        a.end_tab(&theirs, general, order, "stopped").await,
        NOT_THERE,
    )
    .await;
    is(a.make_tab(&theirs, general, order).await, NOT_THERE).await;

    let bot = a.c.bot_app(
        &a.alice,
        "example.board",
        &["messages:write", "messages:read"],
        "",
    );
    let bot = Linked {
        token: bot.await.token,
        dto: mine.dto.clone(),
    };
    is(a.make_tab(&bot, general, order).await, NOT_THERE).await;
    is(
        a.set_tab(&bot, general, order, page("done")).await,
        NOT_THERE,
    )
    .await;

    // Nor does an agent reach its own as an app's panel, where a page may be anything.
    let path = format!("/v1/bot/channels/{general}/panels/{}", tab_id(order));
    let body = json!({ "content": [{ "type": "text", "text": "Approved" }] });
    is(a.ask(Method::PUT, &mine.token, &path, Some(body)).await, NO).await;
    let shown = a.page_of(&a.bob, general, &mine, order).await.to_string();
    assert!(shown.contains("Working"));
}

#[sqlx::test]
async fn a_closed_channels_tab_shows_nothing_outside(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let private = a.c.s.a_private;
    let agent = a.linked(&a.alice, "Skipper").await;
    let order = a.order(&a.alice, private).await;
    is(a.make_tab(&agent, private, order).await, NOT_THERE).await;
    add_channel_member(&a.c.pool, private, agent.bot()).await;
    a.allowed(&agent, private).await;
    let order = a.a_tab(&a.alice, &agent, private).await;

    let path = Agents::tab_path(private, &agent, order);
    let (_, cy) = a.c.joined("cy", a.ws(), "member").await;
    let carol = a.c.login("carol").await;
    for token in [&cy, &carol] {
        is(a.c.get(token, &path).await, NOT_THERE).await;
        let list = format!("/v1/channels/{private}/panels");
        is(a.c.get(token, &list).await, NOT_THERE).await;
        is(a.keep(token, private, &agent, order, true).await, NOT_THERE).await;
        is(a.ask(Method::DELETE, token, &path, None).await, NOT_THERE).await;
    }
    // Nor under the name of a channel they do read.
    let elsewhere = Agents::tab_path(a.c.s.a_general, &agent, order);
    is(a.c.get(&cy, &elsewhere).await, NOT_THERE).await;
    assert!(a.tabs(&cy, a.c.s.a_general).await.is_empty());
}

// ---- What's taken back in the middle ----

#[sqlx::test]
async fn each_word_asks_again_whether_it_may(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let (private, bob) = (a.c.s.a_private, a.c.s.bob);
    a.bob_only_has_agents().await;
    let agent = a.linked(&a.bob, "Skipper").await;
    for person in [bob, agent.bot()] {
        add_channel_member(&a.c.pool, private, person).await;
    }
    a.allowed(&agent, private).await;
    let order = a.a_tab(&a.bob, &agent, private).await;
    let mut n = 0;
    let mut word = async || {
        n += 1;
        let mut page = page("working");
        page["sentence"] = json!(format!("Word {n}"));
        a.set_tab(&agent, private, order, page).await
    };
    assert_eq!(word().await.status(), StatusCode::OK);

    // Its owner doesn't read the channel any more, then it itself doesn't.
    for person in [bob, agent.bot()] {
        let out = "DELETE FROM channel_members WHERE user_id = $1";
        a.run(out, person.as_uuid()).await;
        is(word().await, NOT_THERE).await;
        add_channel_member(&a.c.pool, private, person).await;
        assert_eq!(word().await.status(), StatusCode::OK);
    }
    // Its owner may have no agents.
    a.role(bob, "member").await;
    let off = "UPDATE workspace_roles SET switches = '{}' WHERE workspace_id = $1";
    a.run(off, a.ws().as_uuid()).await;
    assert!(!word().await.status().is_success());
    let on = "UPDATE workspace_roles SET switches = '{manage_apps}' WHERE workspace_id = $1";
    a.run(on, a.ws().as_uuid()).await;
    // The community has no AI tools.
    a.ai_tools(false).await;
    assert!(!word().await.status().is_success());
    a.ai_tools(true).await;
    // It's removed.
    let path = format!("/v1/installations/{}", agent.dto.installation_id);
    let r = a.ask(Method::DELETE, &a.alice, &path, None).await;
    assert!(r.status().is_success(), "{}", r.status());
    assert_eq!(word().await.status(), StatusCode::UNAUTHORIZED);
    assert!(a.tabs(&a.alice, private).await.is_empty());
}

#[sqlx::test]
async fn taking_back_the_yes_takes_the_tabs(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let (mine, theirs) = (
        a.linked(&a.alice, "Skipper").await,
        a.linked(&a.bob, "Forge").await,
    );
    a.allowed(&mine, general).await;
    a.allowed(&theirs, general).await;
    let order = a.a_tab(&a.alice, &mine, general).await;
    a.a_tab(&a.bob, &theirs, general).await;
    // Kept or not.
    ok::<PanelDto>(a.keep(&a.alice, general, &mine, order, true).await).await;

    let now: TabAgentDto = ok(a.allow(&a.bob, &mine, general, false).await).await;
    assert!(!now.allowed);
    assert_eq!(a.only_tab(&a.alice, general).await.bot.id, theirs.bot());
    is(a.set_tab(&mine, general, order, page("done")).await, NO).await;
    is(a.make_tab(&mine, general, order).await, NO).await;
    assert_eq!(a.log(AuditAction::PanelRemoved).await.len(), 1);
    // A yes later on doesn't bring it back.
    a.allowed(&mine, general).await;
    is(
        a.set_tab(&mine, general, order, page("done")).await,
        NOT_THERE,
    )
    .await;
}

/// Alice changes something that's there only for apps that know of it.
async fn in_a_new_app(a: &Agents, method: Method, path: &str, body: &Value) {
    let ask =
        a.c.http
            .request(method, a.c.url(path))
            .bearer_auth(&a.alice);
    let ask = ask.header("yapp-features", yapp_protocol::version::FEATURES.join(","));
    let r = ask.json(body).send().await.unwrap();
    assert!(r.status().is_success(), "{}", r.text().await.unwrap());
}

/// The yes goes with the agent, by whichever door, and can be taken back while it's outside.
#[sqlx::test]
async fn an_agent_that_left_the_channel_needs_a_new_yes(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let private = a.c.s.a_private;
    let agent = a.linked(&a.alice, "Skipper").await;
    let bot = agent.bot();
    add_channel_member(&a.c.pool, private, bot).await;
    let says_yes = async || {
        a.allowed(&agent, private).await;
        a.a_tab(&a.alice, &agent, private).await;
    };
    let is_gone = async || {
        let yes = "SELECT count(*) FROM agent_tab_channels WHERE channel_id = $1";
        let yes = sqlx::query_scalar::<_, i64>(yes).bind(private.as_uuid());
        assert_eq!(yes.fetch_one(&a.c.pool).await.unwrap(), 0);
        // Let in again.
        let is_in = "INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) \
                     ON CONFLICT DO NOTHING";
        let is_in = sqlx::query(is_in).bind(private.as_uuid());
        is_in.bind(bot.as_uuid()).execute(&a.c.pool).await.unwrap();
        let order = a.order(&a.alice, private).await;
        is(a.make_tab(&agent, private, order).await, NO).await;
    };

    // Taken out of it.
    says_yes().await;
    let path = format!("/v1/channels/{private}/members/{bot}");
    let r = a.ask(Method::DELETE, &a.alice, &path, None).await;
    assert!(r.status().is_success(), "{}", r.status());
    is_gone().await;

    // Kept out, for some minutes only.
    says_yes().await;
    let bans = format!("/v1/channels/{private}/bans/{bot}");
    let body = json!({ "minutes": 10 });
    in_a_new_app(&a, Method::PUT, &bans, &body).await;
    in_a_new_app(&a, Method::DELETE, &bans, &json!({})).await;
    is_gone().await;

    // Outside, and the yes still there, whatever let it be.
    says_yes().await;
    let out = "DELETE FROM channel_members WHERE user_id = $1";
    a.run(out, bot.as_uuid()).await;
    let now: TabAgentDto = ok(a.allow(&a.alice, &agent, private, false).await).await;
    assert!(!now.allowed);
    assert!(a.tabs(&a.alice, private).await.is_empty());
    is_gone().await;
    // Without a yes there's nothing to say of one that's outside.
    a.run(out, bot.as_uuid()).await;
    is(a.allow(&a.alice, &agent, private, false).await, NOT_THERE).await;
}

/// An agent has nothing to show where its owner can't look. Its yes goes with them.
#[sqlx::test]
async fn an_agent_whose_owner_left_the_channel_needs_a_new_yes(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let private = a.c.s.a_private;
    let agent = a.linked(&a.bob, "Forge").await;
    let who = [a.c.s.bob, agent.bot()];
    let let_in = async || {
        let is_in = "INSERT INTO channel_members (channel_id, user_id) \
                     SELECT $1, u FROM unnest($2::uuid[]) u ON CONFLICT DO NOTHING";
        let is_in = sqlx::query(is_in).bind(private.as_uuid());
        let who = who.map(|who| who.as_uuid());
        is_in.bind(&who[..]).execute(&a.c.pool).await.unwrap();
    };
    let_in().await;
    a.allowed(&agent, private).await;
    a.a_tab(&a.bob, &agent, private).await;

    // Kept out, for some minutes only.
    let bans = format!("/v1/channels/{private}/bans/{}", a.c.s.bob);
    in_a_new_app(&a, Method::PUT, &bans, &json!({ "minutes": 10 })).await;
    in_a_new_app(&a, Method::DELETE, &bans, &json!({})).await;
    let order = a.order(&a.bob, private).await;
    is(a.make_tab(&agent, private, order).await, NO).await;
    a.allowed(&agent, private).await;
    a.a_tab(&a.bob, &agent, private).await;

    // Taken out of it.
    let path = format!("/v1/channels/{private}/members/{}", a.c.s.bob);
    let r = a.ask(Method::DELETE, &a.alice, &path, None).await;
    assert!(r.status().is_success(), "{}", r.status());
    let_in().await;
    let order = a.order(&a.bob, private).await;
    is(a.make_tab(&agent, private, order).await, NO).await;
}

/// A public channel that closes shuts out the agents that nobody lets in.
#[sqlx::test]
async fn a_channel_that_closes_ends_the_yes(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let (outside, inside) = (
        a.linked(&a.alice, "Skipper").await,
        a.linked(&a.alice, "Forge").await,
    );
    add_channel_member(&a.c.pool, general, inside.bot()).await;
    a.allowed(&outside, general).await;
    a.allowed(&inside, general).await;
    let from = "SELECT access_version FROM channels WHERE id = $1";
    let from = sqlx::query_scalar::<_, i32>(from).bind(general.as_uuid());
    let from = from.fetch_one(&a.c.pool).await.unwrap();
    let body = json!({ "from": from, "everyone": false, "add": [] });
    let path = format!("/v1/channels/{general}/access");
    in_a_new_app(&a, Method::PUT, &path, &body).await;
    let yes = "SELECT installation_id FROM agent_tab_channels";
    let yes: Vec<Uuid> = sqlx::query_scalar(yes).fetch_all(&a.c.pool).await.unwrap();
    assert_eq!(yes, [inside.dto.installation_id.as_uuid()]);
}

/// The log is read by some who can't read the channel. What the AI calls its job stays there.
#[sqlx::test]
async fn the_log_doesnt_say_what_a_job_is_called(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let private = a.c.s.a_private;
    let agent = a.linked(&a.alice, "Skipper").await;
    add_channel_member(&a.c.pool, private, agent.bot()).await;
    a.allowed(&agent, private).await;
    let order = a.a_tab(&a.alice, &agent, private).await;
    let path = Agents::tab_path(private, &agent, order);
    let r = a.ask(Method::DELETE, &a.alice, &path, None).await;
    assert!(r.status().is_success());
    let all = "SELECT coalesce(string_agg(l::text, ' '), '') FROM audit_log l";
    let all: String = sqlx::query_scalar(all).fetch_one(&a.c.pool).await.unwrap();
    assert!(!all.contains("Dark theme"), "{all}");
    let removed = a.log(AuditAction::PanelRemoved).await;
    assert_eq!(removed.len(), 1);
    assert!(removed[0].starts_with("a tab in "), "{removed:?}");
}

/// A word that's on its way when the yes is taken back lands before that's answered, or not at all.
#[sqlx::test]
async fn no_word_lands_after_the_yes_is_gone(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let order = a.a_tab(&a.bob, &agent, general).await;
    let row = "SELECT 1 FROM agent_tab_channels WHERE installation_id = ANY($1) FOR UPDATE";
    let held = a.c.hold(row, &[agent.dto.installation_id.as_uuid()]).await;
    let (taken, word) =
        a.c.one_behind_the_other(
            held,
            a.allow(&a.alice, &agent, general, false),
            a.set_tab(&agent, general, order, page("done")),
        )
        .await;
    ok::<TabAgentDto>(taken).await;
    is(word, NO).await;
    assert!(a.tabs(&a.alice, general).await.is_empty());
}

#[sqlx::test]
async fn an_agent_thats_switched_off_has_stopped(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let order = a.a_tab(&a.bob, &agent, general).await;
    let r =
        a.c.act(&a.alice, agent.dto.installation_id, "disable")
            .await;
    assert!(r.status().is_success(), "{}", r.status());
    assert!(a.only_tab(&a.alice, general).await.job.unwrap().over);
    let shown = a
        .page_of(&a.alice, general, &agent, order)
        .await
        .to_string();
    assert!(shown.contains("The agent was switched off"), "{shown}");
    let r = a.set_tab(&agent, general, order, page("done")).await;
    assert!(!r.status().is_success());
}

/// Its owner got their account back: the computer it ran on says nothing more. The tab stays, and
/// so does the yes, for the computer that they link next.
#[sqlx::test]
async fn an_agent_whose_owner_got_back_in_says_nothing_more(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let order = a.a_tab(&a.bob, &agent, general).await;
    let bob = yapp_domain::Username::parse("bob").unwrap();
    let off = yapp_server::two_factor::turn_off_by_operator(&a.c.pool, &bob).await;
    assert!(off.unwrap().is_some());
    let r = a.set_tab(&agent, general, order, page("done")).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let another = a.order(&a.alice, general).await;
    let r = a.make_tab(&agent, general, another).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert!(!a.only_tab(&a.alice, general).await.job.unwrap().over);
    let path = format!("/v1/channels/{general}/agent-tabs");
    let list: TabAgentsResponse = ok(a.c.get(&a.alice, &path).await).await;
    assert!(list.agents[0].allowed);
}

/// Its owner is banned: the agent goes, and its tabs and the yes to them with it.
#[sqlx::test]
async fn a_ban_takes_the_tabs_of_their_agents(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    a.a_tab(&a.bob, &agent, general).await;
    let ban = format!("/v1/workspaces/{}/bans/{}", a.ws(), a.c.s.bob);
    let r = a.ask(Method::PUT, &a.alice, &ban, Some(json!({ "reason": "" })));
    assert!(r.await.status().is_success());
    assert!(a.tabs(&a.alice, general).await.is_empty());
    let sql = "SELECT count(*) FROM agent_tab_channels";
    let left: i64 = (sqlx::query_scalar(sql).fetch_one(&a.c.pool).await).unwrap();
    assert_eq!(left, 0);
}

// ---- Room, and how long ----

/// The orders of the tabs that are in the channel.
async fn there(a: &Agents, channel: ChannelId) -> Vec<MessageId> {
    let tabs = a.tabs(&a.alice, channel).await.into_iter();
    tabs.map(|tab| tab.job.unwrap().order).collect()
}

async fn is_over(a: &Agents, agent: &Linked, channel: ChannelId, job: MessageId) {
    let r = a.end_tab(agent, channel, job, "unfinished").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

const SILENT: &str =
    "UPDATE app_panels SET sent_at = now() - interval '61 minutes' WHERE job_order = $1";
const LONG_OVER: &str =
    "UPDATE app_panels SET job_ended_at = now() - interval '61 minutes' WHERE job_order = $1";

#[sqlx::test]
async fn at_most_three_are_agents(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.alice, "Skipper").await;
    a.allowed(&agent, general).await;
    let first = a.a_tab(&a.alice, &agent, general).await;
    let second = a.a_tab(&a.alice, &agent, general).await;
    let third = a.a_tab(&a.alice, &agent, general).await;
    let order = a.order(&a.alice, general).await;
    is(a.make_tab(&agent, general, order).await, NOT_NOW).await;

    is_over(&a, &agent, general, second).await;
    a.made_tab(&agent, general, order).await;
    assert_eq!(there(&a, general).await, [first, third, order]);

    // One that's kept doesn't go, and one that nobody heard of for an hour does.
    is_over(&a, &agent, general, third).await;
    let r = a.keep(&a.alice, general, &agent, third, true).await;
    assert!(ok::<PanelDto>(r).await.job.unwrap().goes_at.is_none());
    let next = a.order(&a.alice, general).await;
    is(a.make_tab(&agent, general, next).await, NOT_NOW).await;
    a.run(SILENT, first.as_uuid()).await;
    a.made_tab(&agent, general, next).await;
    assert_eq!(there(&a, general).await, [third, order, next]);

    // Its computer only slept, so it comes back once there's room. One that was over doesn't.
    is_over(&a, &agent, general, order).await;
    a.made_tab(&agent, general, first).await;
    assert_eq!(there(&a, general).await, [third, next, first]);
    is_over(&a, &agent, general, next).await;
    is(a.make_tab(&agent, general, order).await, NOT_NOW).await;
}

/// Nobody's agent takes all the room, nor what another's has just finished.
#[sqlx::test]
async fn one_agent_leaves_room_for_the_others(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let (mine, theirs) = (
        a.linked(&a.alice, "Skipper").await,
        a.linked(&a.bob, "Forge").await,
    );
    a.allowed(&mine, general).await;
    a.allowed(&theirs, general).await;
    let first = a.a_tab(&a.alice, &mine, general).await;
    let second = a.a_tab(&a.alice, &mine, general).await;
    let order = a.order(&a.alice, general).await;
    is(a.make_tab(&mine, general, order).await, NOT_NOW).await;
    let other = a.a_tab(&a.bob, &theirs, general).await;
    is_over(&a, &theirs, general, other).await;
    a.run(LONG_OVER, other.as_uuid()).await;
    is(a.make_tab(&mine, general, order).await, NOT_NOW).await;
    is_over(&a, &mine, general, first).await;
    a.made_tab(&mine, general, order).await;
    assert_eq!(there(&a, general).await, [second, other, order]);

    // Another's goes only an hour after its end.
    let again = a.a_tab(&a.bob, &theirs, general).await;
    assert_eq!(there(&a, general).await, [second, order, again]);
    is_over(&a, &mine, general, order).await;
    let next = a.order(&a.bob, general).await;
    is(a.make_tab(&theirs, general, next).await, NOT_NOW).await;
    a.run(LONG_OVER, order.as_uuid()).await;
    a.made_tab(&theirs, general, next).await;
    assert_eq!(there(&a, general).await, [second, again, next]);
}

/// Who took it out meant it, whether the job was over or not.
#[sqlx::test]
async fn one_that_was_taken_out_doesnt_come_back(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    for is_done in [false, true] {
        let order = a.a_tab(&a.bob, &agent, general).await;
        if is_done {
            is_over(&a, &agent, general, order).await;
        }
        let path = Agents::tab_path(general, &agent, order);
        let r = a.ask(Method::DELETE, &a.alice, &path, None).await;
        assert!(r.status().is_success(), "{}", r.status());
        is(a.make_tab(&agent, general, order).await, NOT_NOW).await;
        assert!(a.tabs(&a.alice, general).await.is_empty());
        // Nor by a later yes.
        ok::<TabAgentDto>(a.allow(&a.alice, &agent, general, false).await).await;
        a.allowed(&agent, general).await;
        assert!(
            !a.make_tab(&agent, general, order)
                .await
                .status()
                .is_success()
        );
    }
    // It's known for as long as such an order would count.
    let state = a.c.srv.state();
    let known = "SELECT count(*) FROM agent_tab_orders";
    let known = async || -> i64 {
        let known = sqlx::query_scalar(known).fetch_one(&a.c.pool);
        known.await.unwrap()
    };
    let after = |days| OffsetDateTime::now_utc() + time::Duration::days(days);
    jobs::sweep(state, after(6)).await.unwrap();
    assert_eq!(known().await, 2);
    jobs::sweep(state, after(8)).await.unwrap();
    assert_eq!(known().await, 0);
}

/// Said again, the last word of a job doesn't hold its tab there.
#[sqlx::test]
async fn an_over_job_isnt_kept_by_saying_it_again(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let order = a.a_tab(&a.bob, &agent, general).await;
    let done = async || -> SetPanelResponse {
        ok(a.set_tab(&agent, general, order, page("done")).await).await
    };
    let rev = done().await.rev;
    let ago = "UPDATE app_panels SET job_ended_at = now() - interval '8 days', \
               sent_at = now() - interval '8 days' WHERE job_order = $1";
    a.run(ago, order.as_uuid()).await;
    let again = done().await;
    assert!(!again.changed);
    assert_eq!(again.rev, rev);
    let now = OffsetDateTime::now_utc();
    assert_eq!(jobs::sweep(a.c.srv.state(), now).await.unwrap(), 1);
}

#[sqlx::test]
async fn one_goes_a_week_after_its_end_unless_its_kept(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let kept = a.a_tab(&a.bob, &agent, general).await;
    let over = a.a_tab(&a.bob, &agent, general).await;
    let left = a.a_tab(&a.bob, &agent, general).await;
    for job in [kept, over] {
        ok::<SetPanelResponse>(a.set_tab(&agent, general, job, page("done")).await).await;
    }
    ok::<PanelDto>(a.keep(&a.bob, general, &agent, kept, true).await).await;
    let state = a.c.srv.state();
    let after = |days| OffsetDateTime::now_utc() + time::Duration::days(days);
    assert_eq!(jobs::sweep(state, after(6)).await.unwrap(), 0);
    assert_eq!(jobs::sweep(state, after(8)).await.unwrap(), 2);
    let tab = a.only_tab(&a.alice, general).await;
    assert_eq!(tab.job.unwrap().order, kept);
    is(
        a.set_tab(&agent, general, left, page("done")).await,
        NOT_THERE,
    )
    .await;
    // Not kept any more, it goes like the others.
    ok::<PanelDto>(a.keep(&a.alice, general, &agent, kept, false).await).await;
    assert_eq!(jobs::sweep(state, after(8)).await.unwrap(), 1);
}

#[sqlx::test]
async fn its_owner_and_who_manages_the_channel_keep_it_and_take_it_out(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    a.bob_only_has_agents().await;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let (_, cy) = a.c.joined("cy", a.ws(), "member").await;
    for by in [&a.alice, &a.bob] {
        let order = a.a_tab(&a.bob, &agent, general).await;
        let path = Agents::tab_path(general, &agent, order);
        is(a.keep(&cy, general, &agent, order, true).await, NO).await;
        is(a.ask(Method::DELETE, &cy, &path, None).await, NO).await;
        let r = a.keep(by, general, &agent, order, true).await;
        assert!(ok::<PanelDto>(r).await.job.unwrap().kept);
        let r = a.ask(Method::DELETE, by, &path, None).await;
        assert!(r.status().is_success(), "{}", r.status());
        assert!(a.tabs(&a.alice, general).await.is_empty());
        is(
            a.set_tab(&agent, general, order, page("done")).await,
            NOT_THERE,
        )
        .await;
    }
}

// ---- What it says ----

#[sqlx::test]
async fn a_tab_takes_no_more_than_it_shows(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let order = a.a_tab(&a.bob, &agent, general).await;
    let shown = async || a.page_of(&a.bob, general, &agent, order).await["content"].clone();
    let before = shown().await;
    for (at, value) in [
        ("/how", json!("approved")),
        ("/sentence", json!("a\u{202e}b")),
        ("/sentence", json!("a".repeat(301))),
        ("/files/named/0/name", json!("a\nb")),
        ("/files/named/0/name", json!("/home/mira/shop/a.js")),
        ("/files/named/0/name", json!("src/../../a.js")),
        ("/files/named/0/name", json!("C:/shop/a.js")),
        ("/files/named/0/name", json!("src\\a.js")),
        ("/files/named/0/name", json!("https://a.example/a.js")),
        ("/files/named/0/text", json!("let a = 1;")),
        ("/content", json!([{ "type": "button", "label": "Yes" }])),
        (
            "/steps",
            json!(vec![json!({ "title": "a", "how": "open" }); 31]),
        ),
    ] {
        let mut page = page("working");
        let (parent, key) = at.rsplit_once('/').unwrap();
        page.pointer_mut(parent).unwrap()[key] = value;
        let r = a.set_tab(&agent, general, order, page).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{at}");
        assert_eq!(error_code(r).await, "invalid_request", "{at}");
    }
    assert_eq!(shown().await, before);
}

/// It changes as often as a panel may, and says when it may again.
#[sqlx::test]
async fn a_tab_changes_no_faster_than_a_panel(pool: PgPool) {
    let a = Agents::new(pool).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.allowed(&agent, general).await;
    let order = a.a_tab(&a.bob, &agent, general).await;
    let r = a.set_tab(&agent, general, order, page("waiting")).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    // Its end is a change like any other to an agent, but an end without a page isn't one.
    let r = a.end_tab(&agent, general, order, "stopped").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test]
async fn only_an_agent_is_told_of_tabs(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let agent = a.linked(&a.bob, "Skipper").await;
    let me: Value = ok(a.c.bot_me(&agent.token).await).await;
    let features = me["features"].as_array().unwrap();
    for feature in ["agents.tab.v1", "agents.tab.v2"] {
        assert!(features.contains(&json!(feature)), "{feature}");
    }
    let bot =
        a.c.bot_app(&a.alice, "example.board", &["messages:read"], "");
    let me: Value = ok(a.c.bot_me(&bot.await.token).await).await;
    let features = me["features"].as_array().unwrap();
    for feature in ["agents.tab.v1", "agents.tab.v2"] {
        assert!(
            !features.contains(&json!(feature)),
            "agents alone: {feature}"
        );
    }
}
