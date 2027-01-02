//! Beta slice 4: `GET /i/{code}`, the plain page an invite link opens in a browser. It
//! names the workspace and nothing else about it, sends no script, cookie or referrer,
//! loads nothing from elsewhere, never uses the invite, and answers every unusable code
//! with the same page, byte for byte.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/own.rs"]
mod support;

use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::{CONTENT_SECURITY_POLICY, SET_COOKIE, USER_AGENT};
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::WorkspaceId;
use yapp_protocol::http::{CreateInviteResponse, InvitePreviewResponse};
use yapp_protocol::version::{FEATURES_HEADER, ONBOARDING};
use yapp_server::app::{AppState, Config, spawn};
use yapp_server::invites;
use yapp_server::testing::server_pool;

const DOWNLOADS: &str = "https://downloads.example.org/yapp";
const PUBLIC: &str = "https://chat.example.org";

fn config() -> Config {
    Config {
        workspace_sign_up: true,
        public_origin: Some(PUBLIC.into()),
        downloads_url: Some(DOWNLOADS.into()),
        ..Config::default()
    }
}

/// alice owns workspace A (allowed to make sign-up links), bob is in it; carol owns B.
async fn ctx(pool: PgPool) -> Ctx {
    let c = Ctx::with_config(pool, config()).await;
    assert!(
        invites::set_sign_up_allowed(&c.pool, c.s.ws_a, true)
            .await
            .unwrap()
    );
    c
}

/// Whether `html` has an attribute like `onclick=`.
fn has_handler(html: &str) -> bool {
    html.match_indices(" on").any(|(i, _)| {
        let name: String = html[i + 1..]
            .chars()
            .take_while(char::is_ascii_alphabetic)
            .collect();
        html[i + 1 + name.len()..].starts_with('=')
    })
}

struct Page {
    status: StatusCode,
    headers: reqwest::header::HeaderMap,
    body: String,
}

impl Ctx {
    async fn page_as(&self, code: &str, user_agent: &str) -> Page {
        let r = self
            .http
            .get(self.url(&format!("/i/{code}")))
            .header(USER_AGENT, user_agent)
            .send()
            .await
            .unwrap();
        Page {
            status: r.status(),
            headers: r.headers().clone(),
            body: r.text().await.unwrap(),
        }
    }

    async fn page(&self, code: &str) -> Page {
        self.page_as(code, "test").await
    }

    /// A link of `ws` made by `token`'s owner or admin.
    async fn invite(&self, token: &str, ws: WorkspaceId, sign_up: bool) -> CreateInviteResponse {
        let r = self
            .http
            .post(self.url(&format!("/v1/workspaces/{ws}/invites")))
            .bearer_auth(token)
            .header(FEATURES_HEADER, ONBOARDING)
            .json(&json!({ "creates_accounts": sign_up, "max_uses": 2 }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn rename(&self, ws: WorkspaceId, name: &str) {
        sqlx::query("UPDATE workspaces SET name = $2 WHERE id = $1")
            .bind(ws.as_uuid())
            .bind(name)
            .execute(&self.pool)
            .await
            .unwrap();
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn the_invite_page_shows_only_name_and_icon(pool: PgPool) {
    let c = ctx(pool).await;
    let alice = c.login("alice").await;
    let link = c.invite(&alice, c.s.ws_a, true).await;
    let page = c.page(&link.code).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("You’re invited to Workspace A"),
        "{}",
        page.body
    );
    // No members, channels, counts or maker: the link's holder may not be its addressee.
    for secret in [
        "alice", "Alice", "bob", "Bob", "general", "private", "member", "uses",
    ] {
        assert!(
            !page.body.contains(secret),
            "names {secret:?}: {}",
            page.body
        );
    }
    // The link itself, to copy.
    assert!(page.body.contains(&format!("{PUBLIC}/i/{}", link.code)));
}

/// A friend without an account learns what's missing and what to ask for, and nothing more
/// about the workspace than before: not whom by name.
#[sqlx::test(migrations = "./migrations")]
async fn a_link_for_people_with_an_account_says_so_and_what_to_ask_for(pool: PgPool) {
    let c = ctx(pool).await;
    let alice = c.login("alice").await;
    let join = c.invite(&alice, c.s.ws_a, false).await;
    let page = c.page(&join.code).await;
    assert_eq!(page.status, StatusCode::OK);
    for said in [
        "<strong>already have an account</strong> on chat.example.org.",
        "This link can’t make an account for you.",
        "for a link “for someone new to YAPP”",
    ] {
        assert!(page.body.contains(said), "{said}: {}", page.body);
    }
    for secret in [
        "alice", "Alice", "bob", "Bob", "general", "private", "member", "owner", "uses",
    ] {
        assert!(
            !page.body.contains(secret),
            "names {secret:?}: {}",
            page.body
        );
    }
    // The other kind makes them one, and says none of that.
    let sign_up = c.invite(&alice, c.s.ws_a, true).await;
    let page = c.page(&sign_up.code).await;
    assert!(page.body.contains("to make your account"), "{}", page.body);
    assert!(
        !page.body.contains("already have an account"),
        "{}",
        page.body
    );
    assert!(!page.body.contains("New here?"), "{}", page.body);
}

#[sqlx::test(migrations = "./migrations")]
async fn open_in_yapp_is_offered_where_the_app_takes_links(pool: PgPool) {
    let c = ctx(pool).await;
    let alice = c.login("alice").await;
    let link = c.invite(&alice, c.s.ws_a, true).await;
    let app = format!("href=\"yapp://invite/chat.example.org/{}\"", link.code);
    // Each of the three sends a link to the copy already running (Windows and Linux by
    // the single-instance hand-over), or starts it.
    for agent in [
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_5) AppleWebKit/605.1.15",
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36",
        "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101",
    ] {
        let page = c.page_as(&link.code, agent).await;
        assert!(page.body.contains("Open in YAPP"), "{agent}: {}", page.body);
        assert!(page.body.contains(&app), "{agent}: {}", page.body);
    }
    // Not where there's no app to open, nor where the system is unknown.
    for agent in [
        "Mozilla/5.0 (iPhone; CPU iPhone OS 17_5 like Mac OS X) AppleWebKit/605.1.15",
        "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36",
        "test",
    ] {
        let page = c.page_as(&link.code, agent).await;
        assert!(!page.body.contains("yapp://"), "{agent}: {}", page.body);
        assert!(!page.body.contains("Open in YAPP"), "{agent}");
        assert!(
            page.body.contains(&format!("{PUBLIC}/i/{}", link.code)),
            "the link to copy stays"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn the_app_previews_an_invite_like_the_page(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        Config {
            login_attempts_per_ip: (4, Duration::from_secs(60)),
            ..config()
        },
    )
    .await;
    assert!(
        invites::set_sign_up_allowed(&c.pool, c.s.ws_a, true)
            .await
            .unwrap()
    );
    let alice = c.login("alice").await;
    let link = c.invite(&alice, c.s.ws_a, true).await;
    // No session: the app asks before anyone is signed in. The code goes in the body,
    // never the address, which access logs keep.
    let preview = |code: String| {
        c.http
            .post(c.url("/v1/invites/preview"))
            .json(&json!({ "code": code }))
            .send()
    };
    let r = preview(link.code.clone()).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let body: InvitePreviewResponse = r.json().await.unwrap();
    assert_eq!(body.workspace_name.as_deref(), Some("Workspace A"));
    assert!(body.creates_accounts);

    // One answer for every unusable code, as on the page.
    let unknown = preview("yapp_i_nothing".into()).await.unwrap();
    assert_eq!(unknown.status(), StatusCode::BAD_REQUEST);
    let unknown = unknown.text().await.unwrap();
    assert!(unknown.contains("invalid_invite"), "{unknown}");
    let junk = preview("not a code".into())
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(junk, unknown);
    // The page's limit, per address, shared with the page: the page takes the fourth
    // try, so the fifth is refused.
    assert_eq!(c.page("yapp_i_nothing").await.status, StatusCode::NOT_FOUND);
    let limited = preview(link.code.clone()).await.unwrap();
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn without_a_public_origin_there_is_no_link_to_copy(pool: PgPool) {
    // The server can't tell from the request whether people reach it over https: a guess
    // could show a link that doesn't work.
    let c = Ctx::with_config(
        pool,
        Config {
            public_origin: None,
            ..config()
        },
    )
    .await;
    invites::set_sign_up_allowed(&c.pool, c.s.ws_a, true)
        .await
        .unwrap();
    let alice = c.login("alice").await;
    let link = c.invite(&alice, c.s.ws_a, true).await;
    let page = c.page(&link.code).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(!page.body.contains("/i/"), "{}", page.body);
    assert!(!page.body.contains(&link.code), "{}", page.body);
    assert!(page.body.contains("You’re invited to Workspace A"));
}

#[sqlx::test(migrations = "./migrations")]
async fn an_instance_invite_with_no_workspace_says_join_this_server(pool: PgPool) {
    let c = ctx(pool).await;
    let new = invites::NewInvite {
        workspace: None,
        creates_accounts: true,
        issued_as: invites::IssuedAs::Instance,
        landing: None,
        max_uses: None,
        expires_in_hours: None,
    };
    let (code, _) = invites::create(&c.pool, None, &new).await.unwrap();
    let page = c.page(&code).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Join this YAPP server"), "{}", page.body);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_invite_page_is_identical_for_every_unusable_code(pool: PgPool) {
    let c = ctx(pool.clone()).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let set = |sql: &'static str, id: yapp_domain::InviteId| {
        let pool = c.pool.clone();
        async move {
            sqlx::query(sql)
                .bind(id.as_uuid())
                .execute(&pool)
                .await
                .unwrap();
        }
    };
    let expired = c.invite(&alice, c.s.ws_a, false).await;
    set(
        "UPDATE invites SET expires_at = now() - interval '1 second' WHERE id = $1",
        expired.invite.id,
    )
    .await;
    let revoked = c.invite(&alice, c.s.ws_a, false).await;
    set(
        "UPDATE invites SET revoked_at = now() WHERE id = $1",
        revoked.invite.id,
    )
    .await;
    let used_up = c.invite(&alice, c.s.ws_a, false).await;
    set(
        "UPDATE invites SET uses = max_uses WHERE id = $1",
        used_up.invite.id,
    )
    .await;
    // A sign-up link in a workspace an instance admin no longer allows.
    let not_allowed = c.invite(&alice, c.s.ws_a, true).await;
    // Made while B was allowed, then B was revoked.
    invites::set_sign_up_allowed(&c.pool, c.s.ws_b, true)
        .await
        .unwrap();
    let revoked_ws = c.invite(&carol, c.s.ws_b, true).await;
    invites::set_sign_up_allowed(&c.pool, c.s.ws_b, false)
        .await
        .unwrap();
    // A sign-up link while the operator's setting is off, on a second server.
    let flag_off = spawn(
        AppState::with_config(
            server_pool(&pool),
            Config {
                workspace_sign_up: false,
                ..config()
            },
        ),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();

    let unknown = c.page("yapp_i_nothing-here").await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    for (what, code) in [
        ("not a code", "hello"),
        ("expired", expired.code.as_str()),
        ("revoked", revoked.code.as_str()),
        ("used up", used_up.code.as_str()),
        ("workspace no longer allowed", revoked_ws.code.as_str()),
    ] {
        let page = c.page(code).await;
        assert_eq!(page.status, StatusCode::NOT_FOUND, "{what}");
        assert_eq!(page.body, unknown.body, "{what}");
    }
    let r = c
        .http
        .get(format!("http://{}/i/{}", flag_off.addr, not_allowed.code))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "flag off");
    assert_eq!(r.text().await.unwrap(), unknown.body, "flag off");
    // Still a working link on the first server.
    assert_eq!(c.page(&not_allowed.code).await.status, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_invite_page_has_no_script_and_no_referrer(pool: PgPool) {
    let c = ctx(pool).await;
    let alice = c.login("alice").await;
    let link = c.invite(&alice, c.s.ws_a, true).await;
    for page in [c.page(&link.code).await, c.page("yapp_i_nothing").await] {
        let header = |name: &str| {
            page.headers
                .get(name)
                .map(|v| v.to_str().unwrap().to_owned())
        };
        let csp = header(CONTENT_SECURITY_POLICY.as_str()).unwrap();
        let style_hash = csp
            .split("style-src 'sha256-")
            .nth(1)
            .and_then(|r| r.split('\'').next())
            .unwrap();
        assert_eq!(
            csp,
            format!(
                "default-src 'none'; style-src 'sha256-{style_hash}'; base-uri 'none'; \
                 form-action 'none'; frame-ancestors 'none'"
            )
        );
        assert_eq!(header("referrer-policy").as_deref(), Some("no-referrer"));
        assert_eq!(header("cache-control").as_deref(), Some("no-store"));
        assert_eq!(header("x-content-type-options").as_deref(), Some("nosniff"));
        assert!(
            header("content-type")
                .unwrap()
                .starts_with("text/html; charset=utf-8")
        );
        assert!(page.headers.get(SET_COOKIE).is_none());
        let body = page.body.to_ascii_lowercase();
        assert!(!body.contains("<script"), "{body}");
        assert!(!has_handler(&body), "no inline handlers: {body}");
        assert!(!body.contains("<link") && !body.contains("<img"), "{body}");
        assert!(
            !body.contains("@import") && !body.contains("url("),
            "{body}"
        );
        // The only addresses are its own, the app's and the downloads.
        for (i, _) in body.match_indices("http") {
            let rest = &body[i..];
            assert!(
                rest.starts_with(PUBLIC) || rest.starts_with(DOWNLOADS),
                "another origin: {}",
                &rest[..rest.len().min(60)]
            );
        }
        // The inline style is the one the hash names.
        let style = page
            .body
            .split("<style>")
            .nth(1)
            .and_then(|r| r.split("</style>").next())
            .unwrap();
        use base64::Engine as _;
        use sha2::Digest as _;
        let hash = base64::engine::general_purpose::STANDARD
            .encode(sha2::Sha256::digest(style.as_bytes()));
        assert_eq!(hash, style_hash);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn the_invite_page_escapes_the_workspace_name(pool: PgPool) {
    let c = ctx(pool).await;
    c.rename(c.s.ws_a, "<script>alert(1)</script> & \"friends\"")
        .await;
    let alice = c.login("alice").await;
    let link = c.invite(&alice, c.s.ws_a, false).await;
    let page = c.page(&link.code).await;
    assert!(!page.body.contains("<script>"), "{}", page.body);
    assert!(
        page.body
            .contains("&lt;script&gt;alert(1)&lt;/script&gt; &amp; &quot;friends&quot;"),
        "{}",
        page.body
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn the_invite_page_never_uses_the_invite(pool: PgPool) {
    let c = ctx(pool).await;
    let alice = c.login("alice").await;
    let link = c.invite(&alice, c.s.ws_a, true).await;
    for _ in 0..5 {
        assert_eq!(c.page(&link.code).await.status, StatusCode::OK);
    }
    let uses: i32 = sqlx::query_scalar("SELECT uses FROM invites WHERE id = $1")
        .bind(link.invite.id.as_uuid())
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(uses, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_invite_page_is_limited_per_address(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        Config {
            login_attempts_per_ip: (3, Duration::from_secs(60)),
            ..config()
        },
    )
    .await;
    for _ in 0..3 {
        assert_eq!(c.page("yapp_i_nothing").await.status, StatusCode::NOT_FOUND);
    }
    let limited = c.page("yapp_i_nothing").await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(limited.headers.get("retry-after").is_some());
    assert!(!limited.body.to_ascii_lowercase().contains("<script"));
    // Its own key: signing in from the same address isn't used up by it.
    let r = c
        .http
        .post(c.url("/v1/sessions"))
        .json(&json!({ "username": "alice", "password": "wrong password here" }))
        .send()
        .await
        .unwrap();
    assert_ne!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn downloads_list_the_visitors_system_first(pool: PgPool) {
    let c = ctx(pool).await;
    let alice = c.login("alice").await;
    let link = c.invite(&alice, c.s.ws_a, true).await;
    let order = |body: &str| {
        let mut found: Vec<(usize, &str)> = ["#macos", "#windows", "#linux"]
            .into_iter()
            .map(|os| (body.find(&format!("{DOWNLOADS}{os}")).unwrap(), os))
            .collect();
        found.sort();
        found.into_iter().map(|(_, os)| os).collect::<Vec<_>>()
    };
    for (agent, first) in [
        (
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36",
            "#windows",
        ),
        (
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_5) AppleWebKit/605.1.15",
            "#macos",
        ),
        (
            "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101",
            "#linux",
        ),
    ] {
        let page = c.page_as(&link.code, agent).await;
        assert_eq!(order(&page.body)[0], first, "{agent}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn without_a_downloads_url_there_are_no_download_links(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        Config {
            downloads_url: None,
            ..config()
        },
    )
    .await;
    let alice = c.login("alice").await;
    let link = c.invite(&alice, c.s.ws_a, false).await;
    let page = c.page(&link.code).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(!page.body.contains("#macos"), "{}", page.body);
}
