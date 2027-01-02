//! An agent and its owner, for tests: made, linked, let in. Goes with `tree.rs` and `peace.rs`.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
use yapp_domain::{ChannelId, ClientMessageId, DocId, MessageId, UserId, WorkspaceId};
use yapp_protocol::agents::{
    AgentDocResponse, AgentDocsResponse, AgentDto, AgentsResponse, MadeAgentResponse,
};
use yapp_protocol::docs::DocAccessResponse;
use yapp_protocol::http::{AuditAction, AuditLogResponse};
use yapp_protocol::making::TradeCodeResponse;
use yapp_protocol::version::FEATURES;
use yapp_server::app::Config;
use yapp_server::apps::delivery::DeliveryConfig;
use yapp_server::apps::limits::Budget;

use super::support::{self, Ctx, error_code};

/// Alice owns the workspace, bob is an admin there; its AI tools are on.
pub struct Agents {
    pub c: Ctx,
    pub alice: String,
    pub bob: String,
}

/// An agent with its computer linked.
pub struct Linked {
    pub dto: AgentDto,
    pub token: String,
}

impl Linked {
    pub fn bot(&self) -> UserId {
        self.dto.bot.id
    }
}

pub fn config() -> Config {
    Config {
        docs: true,
        mcp: true,
        // Longer than any test: what ends a connection here isn't the next poll.
        delivery: DeliveryConfig {
            poll: Duration::from_secs(3600),
            ..DeliveryConfig::default()
        },
        bot_limits: Budget {
            channel_writes_per_second: 10_000,
            writes_per_minute: 10_000,
            reads_per_minute: 10_000,
            ..Budget::default()
        },
        link_codes_per_ip: (1_000, Duration::from_secs(60)),
        changes: (1_000, Duration::from_secs(60)),
        login_attempts: (1_000, Duration::from_secs(60)),
        // Deleted accounts are emptied soon after their time.
        account_every: Duration::from_millis(100),
        ..Config::default()
    }
}

impl Agents {
    /// A message of `person`'s to the agents here.
    pub async fn order(&self, person: &str, channel: ChannelId) -> MessageId {
        let to_them = json!({ "body": "@skipper @forge a dark theme" });
        self.says(person, channel, to_them).await
    }

    pub async fn says(&self, person: &str, channel: ChannelId, mut body: Value) -> MessageId {
        body["client_message_id"] = json!(ClientMessageId::new());
        let path = format!("/v1/channels/{channel}/messages");
        let ask = self.c.http.post(self.c.url(&path)).bearer_auth(person);
        let ask = ask.header("yapp-features", FEATURES.join(","));
        let r = ask.json(&body).send().await.unwrap();
        let (status, text) = (r.status(), r.text().await.unwrap());
        assert!(status.is_success(), "{text}");
        let sent: Value = serde_json::from_str(&text).unwrap();
        serde_json::from_value(sent["id"].clone()).unwrap()
    }

    pub async fn new(pool: PgPool) -> Agents {
        Agents::with(pool, config()).await
    }

    pub async fn with(pool: PgPool, config: Config) -> Agents {
        Agents::on(Ctx::with_config(pool, config).await).await
    }

    pub async fn on(c: Ctx) -> Agents {
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let a = Agents { c, alice, bob };
        a.role(a.c.s.bob, "admin").await;
        a.ai_tools(true).await;
        a
    }

    pub fn ws(&self) -> WorkspaceId {
        self.c.s.ws_a
    }

    pub async fn role(&self, user: UserId, role: &str) {
        let sql = "UPDATE memberships SET role = $2 WHERE user_id = $1 AND workspace_id = $3";
        let done = sqlx::query(sql).bind(user.as_uuid()).bind(role);
        let done = done.bind(self.ws().as_uuid()).execute(&self.c.pool).await;
        assert_eq!(done.unwrap().rows_affected(), 1);
    }

    pub async fn ai_tools(&self, on: bool) {
        let sql = "UPDATE workspaces SET ai_tools_enabled = $2 WHERE id = $1";
        let done = sqlx::query(sql).bind(self.ws().as_uuid()).bind(on);
        done.execute(&self.c.pool).await.unwrap();
    }

    pub async fn ask(
        &self,
        method: Method,
        token: &str,
        path: &str,
        body: Option<Value>,
    ) -> Response {
        let ask = self.c.http.request(method, self.c.url(path));
        let ask = ask.bearer_auth(token);
        let ask = match body {
            Some(body) => ask.json(&body),
            None => ask,
        };
        ask.send().await.unwrap()
    }

    /// With the right password, unless `body` has one.
    pub async fn make(&self, token: &str, mut body: Value) -> Response {
        if body.get("password").is_none() {
            body["password"] = json!(support::PW);
        }
        let path = format!("/v1/workspaces/{}/agents", self.ws());
        self.c.post_json(token, &path, &body).await
    }

    pub async fn made(&self, token: &str, name: &str) -> MadeAgentResponse {
        let scopes = ["docs:read", "docs:write", "messages:read", "messages:write"];
        let r = self
            .make(token, json!({ "name": name, "scopes": scopes }))
            .await;
        ok(r).await
    }

    /// Ask for another code for `bot`.
    pub async fn code_for(&self, token: &str, bot: UserId, password: &str) -> Response {
        let path = format!("/v1/agents/{bot}/link");
        let body = json!({ "password": password });
        self.c.post_json(token, &path, &body).await
    }

    pub async fn trade(&self, code: &str) -> Response {
        let body = json!({ "code": code, "computer": "ATTIC" });
        let ask = self.c.http.post(self.c.url("/v1/app-links")).json(&body);
        ask.send().await.unwrap()
    }

    /// An agent of `token`'s person, let in nowhere, with its computer linked.
    pub async fn linked(&self, token: &str, name: &str) -> Linked {
        let made = self.made(token, name).await;
        let traded: TradeCodeResponse = ok(self.trade(&made.link.code).await).await;
        Linked {
            dto: made.agent,
            token: traded.token,
        }
    }

    pub async fn list(&self, token: &str) -> Vec<AgentDto> {
        let path = format!("/v1/workspaces/{}/agents", self.ws());
        let list: AgentsResponse = ok(self.c.get(token, &path).await).await;
        list.agents
    }

    /// The agent, as `token`'s person sees it.
    pub async fn seen(&self, token: &str, bot: UserId) -> AgentDto {
        let list = self.list(token).await;
        list.into_iter()
            .find(|a| a.bot.id == bot)
            .expect("an agent")
    }

    pub async fn place(&self, method: Method, token: &str, bot: UserId, doc: DocId) -> Response {
        let path = format!("/v1/agents/{bot}/places");
        match method {
            Method::PUT => {
                let body = json!({ "doc_id": doc, "may": "read" });
                self.ask(method, token, &path, Some(body)).await
            }
            _ => {
                self.ask(method, token, &format!("{path}/docs/{doc}"), None)
                    .await
            }
        }
    }

    /// Let `agent` read `doc`, or change it too: how that's answered.
    pub async fn place_to(&self, token: &str, agent: &Linked, doc: DocId, may: &str) -> Response {
        let path = format!("/v1/agents/{}/places", agent.bot());
        let body = json!({ "doc_id": doc, "may": may });
        self.ask(Method::PUT, token, &path, Some(body)).await
    }

    pub async fn let_in_to_write(&self, token: &str, agent: &Linked, doc: DocId) -> AgentDto {
        ok(self.place_to(token, agent, doc, "write").await).await
    }

    pub async fn let_in(&self, token: &str, agent: &Linked, doc: DocId) -> AgentDto {
        ok(self.place(Method::PUT, token, agent.bot(), doc).await).await
    }

    /// The titles of the pages `agent` sees. What it's told of a page and what it can open are the
    /// same.
    pub async fn pages(&self, agent: &Linked, all: &[DocId]) -> Vec<String> {
        let docs: AgentDocsResponse = ok(self.c.get(&agent.token, "/v1/bot/docs").await).await;
        for doc in all {
            let r = self
                .c
                .get(&agent.token, &format!("/v1/bot/docs/{doc}"))
                .await;
            if let Some(told) = docs.docs.iter().find(|d| d.id == *doc) {
                let page: AgentDocResponse = ok(r).await;
                assert_eq!(&page.doc, told);
                assert_eq!(page.text, format!("In {}", told.title));
            } else {
                self.is_not_there(r).await;
            }
        }
        docs.docs.into_iter().map(|d| d.title).collect()
    }

    /// `r` is word for word what a doc that doesn't exist is answered with.
    pub async fn is_not_there(&self, r: Response) {
        let nothing = format!("/v1/docs/{}", DocId::new());
        let nothing = self.c.get(&self.alice, &nothing).await;
        assert_eq!(
            (r.status(), r.text().await.unwrap()),
            (nothing.status(), nothing.text().await.unwrap())
        );
    }

    /// Only `people` see `doc`, besides the owner and admins.
    pub async fn close(&self, doc: DocId, people: &[UserId]) {
        let path = format!("/v1/docs/{doc}/access");
        let now: DocAccessResponse = ok(self.c.get(&self.alice, &path).await).await;
        let body = json!({ "from": now.version, "everyone": false, "people": people });
        let _: Value = ok(self.c.put_json(&self.alice, &path, &body).await).await;
    }

    /// Bob isn't an admin: he may manage apps, and what else `on` says.
    pub async fn bob_is_staff(&self, on: &[&str]) {
        self.role(self.c.s.bob, "member").await;
        let role = Uuid::now_v7();
        let made = sqlx::query(
            "INSERT INTO workspace_roles (id, workspace_id, name, switches, staff) \
             VALUES ($1, $2, 'Staff', $3, true)",
        );
        let made = made.bind(role).bind(self.ws().as_uuid()).bind(on);
        made.execute(&self.c.pool).await.unwrap();
        let given = "INSERT INTO member_roles (workspace_id, user_id, role_id) VALUES ($1, $2, $3)";
        let given = sqlx::query(given).bind(self.ws().as_uuid());
        let given = given.bind(self.c.s.bob.as_uuid()).bind(role);
        given.execute(&self.c.pool).await.unwrap();
    }

    pub async fn log(&self, action: AuditAction) -> Vec<String> {
        let path = format!("/v1/workspaces/{}/audit", self.ws());
        let log: AuditLogResponse = ok(self.c.get(&self.alice, &path).await).await;
        let entries = log.entries.into_iter();
        entries
            .filter_map(|e| (e.action == action).then_some(e.detail))
            .collect()
    }
}

pub async fn ok<T: serde::de::DeserializeOwned>(r: Response) -> T {
    let (status, text) = (r.status(), r.text().await.unwrap());
    assert_eq!(status, StatusCode::OK, "{text}");
    serde_json::from_str(&text).unwrap()
}

pub async fn refused(r: Response, status: StatusCode, code: &str) {
    assert_eq!(r.status(), status);
    assert_eq!(error_code(r).await, code);
}
