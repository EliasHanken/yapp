//! How a workspace looks: who may change it, what a picture has to be, two people changing
//! it at once, putting the last look back, and what the server's admins can do about one
//! that was reported. And its name.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod apps;
#[path = "support/mod.rs"]
mod support;

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW, error_code};
use time::{Duration, OffsetDateTime};
use yapp_domain::{
    BANNER_HEIGHT, BANNER_WIDTH, ICON_SIDE, IconShape, LookPictureId, MAX_ICON_BYTES,
    ProfileColour, UserId, WorkspaceId, WorkspaceName, made_up_look,
};
use yapp_picture_notes::Kind;
use yapp_picture_notes::samples::{PLACE, cut_off, plain, png_chunk};
use yapp_protocol::ai_tokens::AiTokenCreatedResponse;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    AuditAction, AuditLogResponse, CreateInviteResponse, CreateWorkspaceResponse,
    InvitePreviewResponse, ListWorkspacesResponse, WorkspaceDto,
};
use yapp_protocol::look::{BannerDto, IconDto, LookDto, LookPageDto, LookPictureDto};
use yapp_protocol::reports::{ReportGroupDto, ReportsResponse, SeenLookDto};
use yapp_protocol::version::DIRECTORY;
use yapp_server::app::Config;
use yapp_server::auth::hash_password;
use yapp_server::db::MIGRATOR;
use yapp_server::looks::{operator, sweep};
use yapp_server::storage::ObjectStore;
use yapp_server::testing::{add_member, empty_database, insert_user, insert_workspace};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// The first part of a PNG of `width` × `height`.
fn header(width: u32, height: u32) -> Vec<u8> {
    let mut inside = Vec::new();
    inside.extend(width.to_be_bytes());
    inside.extend(height.to_be_bytes());
    inside.extend([8, 2, 0, 0, 0]);
    png_chunk(b"IHDR", &inside)
}

/// A still PNG of `width` × `height`, whose pixels nobody here looks at.
fn still(width: u32, height: u32) -> Vec<u8> {
    let parts = [
        PNG.to_vec(),
        header(width, height),
        png_chunk(b"IDAT", b"pixels"),
        png_chunk(b"IEND", b""),
    ];
    parts.concat()
}

/// One of the same size that moves.
fn moving(width: u32, height: u32) -> Vec<u8> {
    let frame = |n: u32| {
        let fields = [n, width, height, 0, 0];
        let mut inside: Vec<u8> = fields.into_iter().flat_map(u32::to_be_bytes).collect();
        inside.extend([0, 1, 0, 10, 0, 0]);
        png_chunk(b"fcTL", &inside)
    };
    let parts = [
        PNG.to_vec(),
        header(width, height),
        png_chunk(b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0]),
        frame(0),
        png_chunk(b"IDAT", b"pixels"),
        frame(1),
        png_chunk(b"fdAT", b"\0\0\0\x02pixels"),
        png_chunk(b"IEND", b""),
    ];
    parts.concat()
}

fn icon() -> Vec<u8> {
    still(ICON_SIDE, ICON_SIDE)
}

fn banner() -> Vec<u8> {
    still(BANNER_WIDTH, BANNER_HEIGHT)
}

fn teal() -> LookDto {
    LookDto {
        colour: Some(ProfileColour::Teal),
        ..LookDto::default()
    }
}

fn with_icon(picture: LookPictureId) -> LookDto {
    LookDto {
        icon: IconDto::Picture { picture },
        ..teal()
    }
}

/// A server and where it keeps its files.
async fn with_files(pool: PgPool) -> (Ctx, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        objects_dir: dir.path().to_owned(),
        ..Config::default()
    };
    (Ctx::with_config(pool, config).await, dir)
}

/// Whether the file of `id` is in `dir`.
async fn stored(dir: &tempfile::TempDir, id: LookPictureId) -> bool {
    let objects = ObjectStore::local(dir.path());
    objects.open(&id.to_string()).await.unwrap().is_some()
}

impl Ctx {
    async fn person(&self, name: &str, role: &str) -> (UserId, String) {
        let id = insert_user(&self.pool, name, &hash_password(PW).unwrap()).await;
        add_member(&self.pool, self.s.ws_a, id, role).await;
        (id, self.login(name).await)
    }

    async fn admin(&self, name: &str) -> String {
        let id = insert_user(&self.pool, name, &hash_password(PW).unwrap()).await;
        sqlx::query("UPDATE users SET instance_admin = true WHERE id = $1")
            .bind(id.as_uuid())
            .execute(&self.pool)
            .await
            .unwrap();
        self.login(name).await
    }

    fn look_path(&self) -> String {
        format!("/v1/workspaces/{}/look", self.s.ws_a)
    }

    async fn ask_json(
        &self,
        token: &str,
        how: Method,
        path: &str,
        body: &Value,
    ) -> reqwest::Response {
        let request = self.http.request(how, self.url(path)).bearer_auth(token);
        request.json(body).send().await.unwrap()
    }

    async fn set(&self, token: &str, look: &LookDto, version: u32) -> reqwest::Response {
        let body = json!({ "look": look, "version": version });
        self.ask_json(token, Method::PUT, &self.look_path(), &body)
            .await
    }

    /// [`Self::set`], which works.
    async fn looks(&self, token: &str, look: &LookDto, version: u32) -> LookPageDto {
        let r = self.set(token, look, version).await;
        assert_eq!(r.status(), StatusCode::OK, "{look:?}");
        r.json().await.unwrap()
    }

    async fn look_page(&self, token: &str) -> LookPageDto {
        let r = self.get(token, &self.look_path()).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn put_back(&self, token: &str, version: u32) -> reqwest::Response {
        let path = format!("{}/put-back", self.look_path());
        self.post_json(token, &path, &json!({ "version": version }))
            .await
    }

    async fn send_picture(&self, token: &str, place: &str, bytes: Vec<u8>) -> reqwest::Response {
        let url = self.url(&format!("{}/{place}-picture", self.look_path()));
        let request = self.http.post(url).bearer_auth(token).body(bytes);
        request.send().await.unwrap()
    }

    /// A picture that was sent.
    async fn sent(&self, token: &str, place: &str, bytes: Vec<u8>) -> LookPictureId {
        let r = self.send_picture(token, place, bytes).await;
        assert_eq!(r.status(), StatusCode::OK, "{place}");
        r.json::<LookPictureDto>().await.unwrap().id
    }

    async fn sees_picture(&self, token: &str, id: LookPictureId) -> StatusCode {
        self.get(token, &format!("/v1/look-pictures/{id}"))
            .await
            .status()
    }

    async fn listed(&self, token: &str) -> WorkspaceDto {
        let r = self.get(token, "/v1/workspaces").await;
        let list: ListWorkspacesResponse = r.json().await.unwrap();
        let mut all = list.workspaces.into_iter();
        all.find(|w| w.id == self.s.ws_a).expect("theirs")
    }

    async fn log(&self, token: &str) -> Vec<(AuditAction, String)> {
        let path = format!("/v1/workspaces/{}/audit", self.s.ws_a);
        let log: AuditLogResponse = self.get(token, &path).await.json().await.unwrap();
        log.entries
            .into_iter()
            .map(|e| (e.action, e.detail))
            .collect()
    }

    async fn rename(&self, token: &str, name: &str) -> reqwest::Response {
        let path = format!("/v1/workspaces/{}/name", self.s.ws_a);
        self.ask_json(token, Method::PUT, &path, &json!({ "name": name }))
            .await
    }

    async fn report_look(&self, token: &str, workspace: WorkspaceId) -> StatusCode {
        let body = json!({ "look": { "workspace_id": workspace }, "reason": "hate" });
        self.post_json(token, "/v1/reports", &body).await.status()
    }

    async fn reported(&self, admin: &str) -> Vec<ReportGroupDto> {
        let r = self.get(admin, "/v1/admin/reports").await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<ReportsResponse>().await.unwrap().groups
    }

    async fn resolve(&self, admin: &str, group: &ReportGroupDto, action: &str) -> StatusCode {
        let path = format!("/v1/reports/{}/resolve", group.reports[0].id);
        let body = json!({ "action": action });
        self.post_json(admin, &path, &body).await.status()
    }

    /// Everyone here may change the look now, or not any more.
    async fn everyone_changes_the_look(&self, may: bool) {
        let how = if may { "array_append" } else { "array_remove" };
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE workspace_roles SET switches = {how}(switches, 'change_look') \
             WHERE workspace_id = $1 AND builtin = 'everyone'"
        )))
        .bind(self.s.ws_a.as_uuid())
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// Move everything in the workspace's log `by` back.
    async fn log_was(&self, by: Duration) {
        sqlx::query("UPDATE audit_log SET created_at = created_at - $1")
            .bind(by)
            .execute(&self.pool)
            .await
            .unwrap();
    }
}

/// Everyone sees the look; those who may change it do, and everyone's app hears of it.
/// What an invite says of the workspace's icon, and the picture on it, to someone without an
/// account.
#[sqlx::test(migrations = "./migrations")]
async fn an_invite_shows_the_icon_and_only_that(pool: PgPool) {
    let (c, _dir) = with_files(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let invites = format!("/v1/workspaces/{ws}/invites");
    let body = json!({ "creates_accounts": false, "max_uses": 5 });
    let link = c.post_json(&alice, &invites, &body).await;
    let link: CreateInviteResponse = link.json().await.unwrap();
    let ask = async |what: &str| {
        let body = json!({ "code": link.code });
        let sent = c.http.post(c.url(what)).json(&body).send();
        sent.await.unwrap()
    };
    let look = async || {
        let said: InvitePreviewResponse = ask("/v1/invites/preview").await.json().await.unwrap();
        said.look.expect("an icon")
    };
    let (colour, shape) = made_up_look(ws);
    let made = LookDto {
        colour: Some(colour),
        shape: Some(shape),
        ..LookDto::default()
    };
    assert_eq!(look().await, made, "as everyone in it sees it");
    let none = ask("/v1/invites/picture").await;
    assert_eq!(none.status(), StatusCode::NOT_FOUND);

    let icon = c.sent(&alice, "icon", icon()).await;
    let banner = c.sent(&alice, "banner", banner()).await;
    let chosen = LookDto {
        banner: BannerDto::Picture { picture: banner },
        ..with_icon(icon)
    };
    c.looks(&alice, &chosen, 0).await;
    let seen = look().await;
    assert_eq!(seen.icon, IconDto::Picture { picture: icon });
    assert_eq!(seen.banner, BannerDto::None);
    let sent = ask("/v1/invites/picture").await;
    assert_eq!(sent.status(), StatusCode::OK);
    assert_eq!(sent.headers()["cache-control"], "no-store");
    assert!(sent.bytes().await.unwrap().starts_with(PNG));

    // Taken back, it shows nothing at all.
    let gone = (c.http)
        .delete(c.url(&format!("{invites}/{}", link.invite.id)))
        .bearer_auth(&alice);
    assert!(gone.send().await.unwrap().status().is_success());
    for what in ["/v1/invites/preview", "/v1/invites/picture"] {
        assert_eq!(
            error_code(ask(what).await).await,
            "invalid_invite",
            "{what}"
        );
    }
}

/// The picture on it is only for a link that still works, and asking counts towards the same
/// limit as the name.
#[sqlx::test(migrations = "./migrations")]
async fn a_link_that_stopped_working_gives_no_picture(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        objects_dir: dir.path().to_owned(),
        login_attempts_per_ip: (4, std::time::Duration::from_secs(60)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let icon = c.sent(&alice, "icon", icon()).await;
    c.looks(&alice, &with_icon(icon), 0).await;
    let link = async || -> CreateInviteResponse {
        let body = json!({ "creates_accounts": false, "max_uses": 1 });
        let invites = format!("/v1/workspaces/{ws}/invites");
        let made = c.post_json(&alice, &invites, &body).await;
        made.json().await.unwrap()
    };
    let ask = async |code: &str| {
        let sent = c.http.post(c.url("/v1/invites/picture"));
        sent.json(&json!({ "code": code })).send().await.unwrap()
    };
    let (expired, used) = (link().await, link().await);
    assert_eq!(ask(&expired.code).await.status(), StatusCode::OK);
    for (how, invite) in [
        (
            "UPDATE invites SET expires_at = now() - interval '1 minute' WHERE id = $1",
            &expired,
        ),
        ("UPDATE invites SET uses = max_uses WHERE id = $1", &used),
    ] {
        sqlx::query(how)
            .bind(invite.invite.id.as_uuid())
            .execute(&c.pool)
            .await
            .unwrap();
        let answer = ask(&invite.code).await;
        assert_eq!(answer.status(), StatusCode::BAD_REQUEST, "{how}");
        assert_eq!(error_code(answer).await, "invalid_invite", "{how}");
    }
    assert_ne!(ask("yapp_i_nothing").await.status(), StatusCode::OK);
    let limited = ask("yapp_i_nothing").await;
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_new_look_is_everyones_at_once(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    assert!(c.listed(&bob).await.look.is_made_up());
    let page = c.look_page(&alice).await;
    assert_eq!((page.version, page.last, page.changed_at), (0, None, None));

    let mut bobs = c.gateway_with(&bob, &[DIRECTORY]).await;
    let look = LookDto {
        colour: Some(ProfileColour::Violet),
        shape: Some(IconShape::Moon),
        icon: IconDto::Letters {
            letters: " ny ".into(),
        },
        banner: BannerDto::Drawn,
    };
    let page = c.looks(&alice, &look, 0).await;
    support::next_matching(&mut bobs, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
    let trimmed = LookDto {
        icon: IconDto::Letters {
            letters: "ny".into(),
        },
        ..look
    };
    assert_eq!(page.look, trimmed);
    assert_eq!(page.version, 1);
    assert_eq!(page.changed_by.map(|by| by.id), Some(c.s.alice));
    let last = page.last.expect("the made-up one can be put back");
    assert!(last.look.is_made_up());
    assert_eq!(c.listed(&bob).await.look, trimmed);

    // Saving it again changes nothing, and isn't in the log.
    assert_eq!(c.looks(&alice, &trimmed, 1).await.version, 1);
    let one = [(
        AuditAction::LookChanged,
        "the icon, the colour, the shape and the banner".to_owned(),
    )];
    assert_eq!(c.log(&alice).await, one);
}

/// A workspace can be made with a look, which passes the same checks, and has no pictures.
#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_is_made_with_a_look(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let make = async |look: Value| {
        let body = json!({ "name": "Night Owls", "look": look });
        let made = c.http.post(c.url("/v1/workspaces")).bearer_auth(&alice);
        made.json(&body).send().await.unwrap()
    };
    let made = make(json!({ "colour": "teal", "icon": { "kind": "emoji", "emoji": "🦉" } })).await;
    assert_eq!(made.status(), StatusCode::OK);
    let made: CreateWorkspaceResponse = made.json().await.unwrap();
    let look = LookDto {
        colour: Some(ProfileColour::Teal),
        icon: IconDto::Emoji {
            emoji: "🦉".into()
        },
        ..LookDto::default()
    };
    assert_eq!(made.workspace.look, look);

    let count = async || -> i64 {
        let all = sqlx::query_scalar("SELECT count(*) FROM workspaces");
        all.fetch_one(&c.pool).await.unwrap()
    };
    let before = count().await;
    let picture = json!({ "kind": "picture", "picture": LookPictureId::new() });
    for refused in [
        json!({ "icon": picture }),
        json!({ "banner": picture }),
        json!({ "icon": { "kind": "emoji", "emoji": "owl" } }),
        json!({ "icon": { "kind": "letters", "letters": "FOUR" } }),
        json!({ "colour": "plaid" }),
    ] {
        let status = make(refused.clone()).await.status();
        assert!(status.is_client_error(), "{refused}: {status}");
    }
    assert_eq!(count().await, before, "a refused look makes no workspace");
}

/// Members may not until everyone may; outsiders are told nothing.
#[sqlx::test(migrations = "./migrations")]
async fn only_those_with_the_switch_change_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (_, ada) = c.person("ada", "admin").await;
    let (_, mo) = c.person("mo", "moderator").await;
    let (bob, carol) = (c.login("bob").await, c.login("carol").await);
    for (who, refused) in [
        (&mo, StatusCode::FORBIDDEN),
        (&bob, StatusCode::FORBIDDEN),
        (&carol, StatusCode::NOT_FOUND),
    ] {
        assert_eq!(c.set(who, &teal(), 0).await.status(), refused);
        assert_eq!(c.get(who, &c.look_path()).await.status(), refused);
        assert_eq!(c.put_back(who, 0).await.status(), refused);
        assert_eq!(c.send_picture(who, "icon", icon()).await.status(), refused);
    }
    c.looks(&ada, &teal(), 0).await;

    c.everyone_changes_the_look(true).await;
    let picture = c.sent(&bob, "icon", icon()).await;
    c.looks(&bob, &with_icon(picture), 1).await;
    assert_eq!(
        c.rename(&bob, "Bob's").await.status(),
        StatusCode::FORBIDDEN
    );
}

/// In a new workspace for friends everyone may change the look; not in the others.
#[sqlx::test(migrations = "./migrations")]
async fn friends_all_change_the_look(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    for (template, everyone) in [
        ("friends", vec!["move_people", "change_look"]),
        ("gaming", vec!["move_people"]),
        ("study", vec![]),
        ("blank", vec![]),
    ] {
        let body = json!({ "name": template, "template": template });
        let r = c.post_json(&alice, "/v1/workspaces", &body).await;
        assert!(r.status().is_success(), "{template}");
        let switches: Vec<String> = sqlx::query_scalar(
            "SELECT r.switches FROM workspace_roles r JOIN workspaces w ON w.id = r.workspace_id \
             WHERE w.name = $1 AND r.builtin = 'everyone'",
        )
        .bind(template)
        .fetch_one(&c.pool)
        .await
        .unwrap();
        assert_eq!(switches, everyone, "{template}");
    }
}

/// What a look may say: known things only, a few plain letters, one real emoji.
#[sqlx::test(migrations = "./migrations")]
async fn a_look_says_only_what_the_server_knows(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    for look in [
        json!({ "colour": "beige" }),
        json!({ "shape": "spiral" }),
        json!({ "icon": { "kind": "hologram" } }),
        json!({ "banner": { "kind": "film" } }),
        json!({ "icon": { "kind": "letters", "letters": "NIGHT" } }),
        json!({ "icon": { "kind": "letters", "letters": "a\u{202E}b" } }),
        json!({ "icon": { "kind": "emoji", "emoji": "owls" } }),
        json!({ "icon": { "kind": "picture", "picture": LookPictureId::new() } }),
    ] {
        let body = json!({ "look": look, "version": 0 });
        let r = c.ask_json(&alice, Method::PUT, &c.look_path(), &body).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{look}");
    }
    assert_eq!(c.look_page(&alice).await.version, 0);
}

/// A picture is still, of exactly the size it's shown at, small, whole, and without the
/// place it was taken.
#[sqlx::test(migrations = "./migrations")]
async fn a_picture_is_small_still_and_clean(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let mut heavy = still(ICON_SIDE, ICON_SIDE);
    let end = heavy.len() - png_chunk(b"IEND", b"").len();
    let filler = vec![0; usize::try_from(MAX_ICON_BYTES).unwrap()];
    heavy.splice(end..end, png_chunk(b"IDAT", &filler));
    let cut_off = icon()[..60].to_vec();
    for (what, place, bytes, refused) in [
        ("moving", "icon", moving(ICON_SIDE, ICON_SIDE), 400),
        ("moving", "banner", moving(BANNER_WIDTH, BANNER_HEIGHT), 400),
        ("too wide", "icon", still(ICON_SIDE + 1, ICON_SIDE), 400),
        ("a banner's", "icon", banner(), 400),
        ("an icon's", "banner", icon(), 400),
        (
            "not a picture",
            "icon",
            b"<svg onload=alert(1)>".to_vec(),
            400,
        ),
        ("cut off", "icon", cut_off, 400),
        ("heavy", "icon", heavy, 413),
    ] {
        let r = c.send_picture(&alice, place, bytes).await;
        assert_eq!(r.status().as_u16(), refused, "{what} {place}");
    }
    let mut placed = icon();
    let text = [b"Comment\0".as_slice(), PLACE.as_bytes()].concat();
    let after_header = PNG.len() + header(1, 1).len();
    placed.splice(after_header..after_header, png_chunk(b"tEXt", &text));
    let id = c.sent(&alice, "icon", placed).await;
    let kept = c.get(&alice, &format!("/v1/look-pictures/{id}")).await;
    assert_eq!(kept.headers()["content-type"], "image/png");
    assert_eq!(kept.bytes().await.unwrap(), icon(), "all but the note");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_damaged_picture_isnt_taken(pool: PgPool) {
    let (c, dir) = with_files(pool).await;
    let alice = c.login("alice").await;
    for (what, bytes) in [Kind::Gif, Kind::WebP].map(|kind| (kind, cut_off(kind))) {
        for place in ["icon", "banner"] {
            let r = c.send_picture(&alice, place, bytes.clone()).await;
            assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{what:?} {place}");
            let said = r.text().await.unwrap();
            assert!(said.contains("this one is damaged"), "{what:?}: {said}");
        }
    }
    assert!(!dir.path().join("objects").exists(), "nothing is kept");
}

/// A picture is for the workspace it was sent for, in the place it was sent for, and only
/// its members see it.
#[sqlx::test(migrations = "./migrations")]
async fn a_picture_stays_in_its_workspace(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let admin = c.admin("root").await;
    let id = c.sent(&alice, "icon", icon()).await;
    c.looks(&alice, &with_icon(id), 0).await;
    assert_eq!(c.sees_picture(&bob, id).await, StatusCode::OK);
    for outside in [&carol, &admin] {
        assert_eq!(c.sees_picture(outside, id).await, StatusCode::NOT_FOUND);
    }
    let as_banner = LookDto {
        banner: BannerDto::Picture { picture: id },
        ..teal()
    };
    let r = c.set(&alice, &as_banner, 1).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "it's an icon");
    // Carol runs the other workspace, and can't show this one's picture there.
    let path = format!("/v1/workspaces/{}/look", c.s.ws_b);
    let body = json!({ "look": with_icon(id), "version": 0 });
    let r = c.ask_json(&carol, Method::PUT, &path, &body).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

/// Of two who change it from the same look, the second is told and changes nothing.
#[sqlx::test(migrations = "./migrations")]
async fn two_who_save_at_once_dont_undo_each_other(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let (_, ada) = c.person("ada", "admin").await;
    let rose = LookDto {
        colour: Some(ProfileColour::Rose),
        ..LookDto::default()
    };
    let (teal, rose) = (teal(), rose);
    let (a, b) = tokio::join!(c.set(&alice, &teal, 0), c.set(&ada, &rose, 0));
    let mut answers = [a.status(), b.status()];
    answers.sort();
    assert_eq!(answers, [StatusCode::OK, StatusCode::CONFLICT]);
    assert_eq!(c.look_page(&alice).await.version, 1);
    let r = c.put_back(&ada, 0).await;
    assert_eq!(error_code(r).await, "conflict");
}

/// The last look comes back with its picture, and that can be taken back too; a look two
/// changes ago is gone with its files.
#[sqlx::test(migrations = "./migrations")]
async fn the_last_look_can_be_put_back(pool: PgPool) {
    let (c, files) = with_files(pool).await;
    let alice = c.login("alice").await;
    assert_eq!(c.put_back(&alice, 0).await.status(), StatusCode::NOT_FOUND);
    let owl = c.sent(&alice, "icon", icon()).await;
    let first = with_icon(owl);
    c.looks(&alice, &first, 0).await;
    c.looks(&alice, &teal(), 1).await;
    assert!(stored(&files, owl).await, "the last look still shows it");

    let r = c.put_back(&alice, 2).await;
    assert_eq!(r.status(), StatusCode::OK);
    let page: LookPageDto = r.json().await.unwrap();
    assert_eq!((page.version, &page.look), (3, &first));
    assert_eq!(page.last.expect("the other one").look, teal());
    assert_eq!(c.listed(&alice).await.look, first);

    c.looks(&alice, &LookDto::default(), 3).await;
    c.looks(&alice, &teal(), 4).await;
    assert!(!stored(&files, owl).await, "no look shows it now");
    assert_eq!(c.sees_picture(&alice, owl).await, StatusCode::NOT_FOUND);
    let details: Vec<String> = c.log(&alice).await.into_iter().map(|e| e.1).collect();
    assert_eq!(
        details,
        [
            "the colour",
            "the look back to the made-up one",
            "the look back to the one before",
            "the icon",
            "the icon and the colour",
        ]
    );
}

/// A week after it was changed the last look is gone, and so is what was sent and never
/// shown.
#[sqlx::test(migrations = "./migrations")]
async fn old_looks_and_unused_pictures_are_forgotten(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let (owl, fox) = (
        c.sent(&alice, "icon", icon()).await,
        c.sent(&alice, "icon", icon()).await,
    );
    let wide = c.sent(&alice, "banner", banner()).await;
    c.looks(&alice, &with_icon(owl), 0).await;
    let now = LookDto {
        banner: BannerDto::Picture { picture: wide },
        ..teal()
    };
    c.looks(&alice, &now, 1).await;
    let at = OffsetDateTime::now_utc();
    assert_eq!(sweep(&c.pool, at).await.unwrap(), [], "all still wanted");
    let soon = at + Duration::hours(2);
    assert_eq!(sweep(&c.pool, soon).await.unwrap(), [fox], "never shown");
    let later = at + Duration::days(7) + Duration::minutes(1);
    assert_eq!(sweep(&c.pool, later).await.unwrap(), [owl]);
    assert_eq!(c.put_back(&alice, 2).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(c.listed(&alice).await.look, now, "the look itself stays");

    // Also before it's swept away, a look that's a week old isn't put back.
    c.looks(&alice, &teal(), 2).await;
    sqlx::query("UPDATE workspace_looks SET changed_at = changed_at - interval '7 days 1 minute'")
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(c.look_page(&alice).await.last, None);
    assert_eq!(c.put_back(&alice, 3).await.status(), StatusCode::NOT_FOUND);
}

/// Ten changes an hour and five names a day for each person; what one uses up, another
/// still has.
#[sqlx::test(migrations = "./migrations")]
async fn a_look_and_a_name_rest(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (_, ada) = c.person("ada", "admin").await;
    c.everyone_changes_the_look(true).await;
    let looks = [teal(), LookDto::default()];
    for n in 0..10_u32 {
        c.looks(&bob, &looks[n as usize % 2], n).await;
    }
    let r = c.set(&bob, &teal(), 10).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let wait: u64 = r.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((3500..=3601).contains(&wait), "{wait}");
    assert_eq!(
        c.put_back(&bob, 10).await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    c.looks(&alice, &teal(), 10).await;
    let r = c.put_back(&alice, 11).await;
    assert_eq!(r.status(), StatusCode::OK, "whoever runs it puts it right");

    for n in 0..5 {
        let r = c.rename(&ada, &format!("Owls {n}")).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
    let again = c.rename(&ada, "Owls 4").await;
    assert_eq!(again.status(), StatusCode::NO_CONTENT, "it's called that");
    let r = c.rename(&ada, "Owls").await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let r = c.rename(&alice, "Night Owls").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    c.log_was(Duration::minutes(61)).await;
    c.looks(&bob, &teal(), 12).await;
    let r = c.rename(&ada, "Owls").await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS, "a day for names");
    c.log_was(Duration::DAY).await;
    let r = c.rename(&ada, "Owls").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

/// A new name is everyone's at once, and in the log with the old one.
#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_gets_a_new_name(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let before = c.listed(&bob).await.name;
    let mut bobs = c.gateway_with(&bob, &[DIRECTORY]).await;
    let r = c.rename(&alice, "  Night Owls ").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    support::next_matching(&mut bobs, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
    assert_eq!(c.listed(&bob).await.name, "Night Owls");
    for not_one in ["", " \n ", "Night\nOwls", &"x".repeat(65)] {
        let r = c.rename(&alice, not_one).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{not_one:?}");
    }
    let one = [(
        AuditAction::WorkspaceRenamed,
        format!("{before} to Night Owls"),
    )];
    assert_eq!(c.log(&alice).await, one);
}

/// A reported look goes past whoever runs the workspace: the server's admins see it, take
/// it away with its files, and nobody there makes another until they allow it.
#[sqlx::test(migrations = "./migrations")]
async fn the_servers_admins_take_a_reported_look_away(pool: PgPool) {
    let (c, files) = with_files(pool).await;
    let ws = c.s.ws_a;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let admin = c.admin("root").await;
    let (owl, fox) = (
        c.sent(&alice, "icon", icon()).await,
        c.sent(&alice, "icon", icon()).await,
    );
    c.looks(&alice, &with_icon(owl), 0).await;
    assert_eq!(c.report_look(&carol, ws).await, StatusCode::NOT_FOUND);
    for _ in 0..2 {
        assert_eq!(c.report_look(&bob, ws).await, StatusCode::NO_CONTENT);
    }
    let theirs = c.get(&alice, &format!("/v1/workspaces/{ws}/reports")).await;
    let theirs = theirs.json::<ReportsResponse>().await.unwrap().groups;
    assert!(theirs.is_empty(), "the owner isn't told");

    let groups = c.reported(&admin).await;
    assert_eq!((groups.len(), groups[0].reports.len()), (1, 1));
    let look = groups[0].look.as_ref().expect("a look");
    assert_eq!((look.workspace_id, &look.look), (ws, &with_icon(owl)));
    assert!(!look.changed_since && !look.locked);
    assert_eq!((&groups[0].target, groups[0].message_id), (&None, None));
    assert_eq!(c.sees_picture(&admin, owl).await, StatusCode::OK);
    c.looks(&alice, &with_icon(fox), 1).await;
    let groups = c.reported(&admin).await;
    assert!(groups[0].look.as_ref().unwrap().changed_since);

    // Not something else than it's about, and not by whoever runs the place.
    for action in ["delete_message", "remove", "ban"] {
        let done = c.resolve(&admin, &groups[0], action).await;
        assert_eq!(done, StatusCode::BAD_REQUEST, "{action}");
    }
    let done = c.resolve(&alice, &groups[0], "take_look_away").await;
    assert_eq!(done, StatusCode::NOT_FOUND);

    let done = c.resolve(&admin, &groups[0], "take_look_away").await;
    assert_eq!(done, StatusCode::NO_CONTENT);
    assert!(c.listed(&bob).await.look.is_made_up());
    assert!(!stored(&files, owl).await && !stored(&files, fox).await);
    assert!(c.reported(&admin).await.is_empty());
    let page = c.look_page(&alice).await;
    assert!(page.locked && page.last.is_none());
    assert_eq!(page.version, 3);
    assert_eq!(
        c.set(&alice, &teal(), 3).await.status(),
        StatusCode::FORBIDDEN
    );
    let r = c.send_picture(&alice, "icon", icon()).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(c.put_back(&alice, 3).await.status(), StatusCode::FORBIDDEN);

    let lock = format!("/v1/admin/workspaces/{ws}/look-lock");
    let none = json!({});
    let r = c.ask_json(&alice, Method::DELETE, &lock, &none).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = c.ask_json(&admin, Method::DELETE, &lock, &none).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    c.looks(&alice, &teal(), 3).await;
    let said: Vec<_> = c.log(&alice).await.into_iter().map(|e| e.0).collect();
    use AuditAction::{LookAllowed, LookChanged, LookRemoved};
    let expected = [
        LookChanged,
        LookAllowed,
        LookRemoved,
        LookChanged,
        LookChanged,
    ];
    assert_eq!(said, expected);
}

/// A report keeps what was seen: changed twice since, the look and its picture are still
/// there to judge, and once it's dismissed the picture goes like any other.
#[sqlx::test(migrations = "./migrations")]
async fn a_report_keeps_the_look_and_the_name(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let admin = c.admin("root").await;
    let name = c.listed(&bob).await.name;
    let owl = c.sent(&alice, "icon", icon()).await;
    c.looks(&alice, &with_icon(owl), 0).await;
    assert_eq!(c.report_look(&bob, ws).await, StatusCode::NO_CONTENT);
    let look = |groups: &[ReportGroupDto]| groups[0].look.clone().unwrap();
    assert!(!look(&c.reported(&admin).await).changed_since);

    let r = c.rename(&alice, "Night Owls").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let now = look(&c.reported(&admin).await);
    assert!(now.changed_since, "another name");
    assert_eq!(c.rename(&alice, &name).await.status(), 204);
    assert!(!look(&c.reported(&admin).await).changed_since);

    c.looks(&alice, &teal(), 1).await;
    c.looks(&alice, &LookDto::default(), 2).await;
    let later = OffsetDateTime::now_utc() + Duration::hours(2);
    assert_eq!(sweep(&c.pool, later).await.unwrap(), []);
    assert_eq!(c.sees_picture(&admin, owl).await, StatusCode::OK);
    let groups = c.reported(&admin).await;
    let seen = SeenLookDto {
        name: name.clone(),
        look: with_icon(owl),
    };
    assert_eq!(groups[0].reports[0].seen, [seen]);
    let now = look(&groups);
    assert!(now.changed_since && now.look.is_made_up());
    assert_eq!((now.name, now.last), (name, Some(teal())));

    let done = c.resolve(&admin, &groups[0], "dismiss").await;
    assert_eq!(done, StatusCode::NO_CONTENT);
    assert_eq!(c.sees_picture(&admin, owl).await, StatusCode::NOT_FOUND);
    assert_eq!(sweep(&c.pool, later).await.unwrap(), [owl]);
}

/// A report that's dismissed changes nothing: the look it was about can be put back.
#[sqlx::test(migrations = "./migrations")]
async fn a_dismissed_look_can_be_put_back(pool: PgPool) {
    let (c, files) = with_files(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let admin = c.admin("root").await;
    let owl = c.sent(&alice, "icon", icon()).await;
    c.looks(&alice, &with_icon(owl), 0).await;
    assert_eq!(c.report_look(&bob, c.s.ws_a).await, StatusCode::NO_CONTENT);
    c.looks(&alice, &teal(), 1).await;
    let groups = c.reported(&admin).await;
    let done = c.resolve(&admin, &groups[0], "dismiss").await;
    assert_eq!(done, StatusCode::NO_CONTENT);
    assert_eq!(c.put_back(&alice, 2).await.status(), StatusCode::OK);
    assert_eq!(c.listed(&bob).await.look, with_icon(owl));
    assert_eq!(c.sees_picture(&bob, owl).await, StatusCode::OK);
    assert!(stored(&files, owl).await);
}

/// Whoever runs the server does the same from its own program, and the running server tells
/// everyone there.
#[sqlx::test(migrations = "./migrations")]
async fn the_operator_takes_a_reported_look_away(pool: PgPool) {
    let files = tempfile::tempdir().unwrap();
    let config = Config {
        objects_dir: files.path().to_owned(),
        looks_every: std::time::Duration::from_millis(20),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let ws = c.s.ws_a;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let objects = ObjectStore::local(files.path());
    let nothing = operator::waiting(&c.pool).await.unwrap();
    assert_eq!(
        operator::describe(&nothing, &objects),
        "no look is reported\n"
    );
    let owl = c.sent(&alice, "icon", icon()).await;
    c.looks(&alice, &with_icon(owl), 0).await;
    let name = c.listed(&bob).await.name;
    let body = json!({
        "look": { "workspace_id": ws }, "reason": "hate", "note": "see\nthe \u{1b}[2Jowl",
    });
    let r = c.post_json(&bob, "/v1/reports", &body).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let drawn = LookDto {
        icon: IconDto::Letters {
            letters: "NO".into(),
        },
        banner: BannerDto::Drawn,
        ..teal()
    };
    c.looks(&alice, &drawn, 1).await;
    let waiting = operator::waiting(&c.pool).await.unwrap();
    let file = objects.path(&owl.to_string());
    assert!(file.is_file());
    assert_eq!(
        operator::describe(&waiting, &objects),
        format!(
            "{name:?} ({ws}): hate, changed since\n  \
             they wrote: \"see\\nthe \\u{{1b}}[2Jowl\"\n  \
             reported: {name:?}, icon {file}, teal\n  \
             now: {name:?}, letters \"NO\", a drawn banner, teal\n  \
             can be put back: icon {file}, teal\n",
            file = file.display()
        )
    );

    let mut bobs = c.gateway_with(&bob, &[DIRECTORY]).await;
    let done = operator::change(&c.pool, &objects, ws, true, None).await;
    let done = done.unwrap();
    assert_eq!((&done.undeleted[..], &done.missing[..]), (&[][..], &[][..]));
    assert_eq!(
        operator::describe_now(ws, &done.now, &objects),
        format!(
            "now: {name:?} ({ws}), the made-up look\n\
             nobody there can change the look until you --allow it\n"
        )
    );
    support::next_matching(&mut bobs, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
    assert!(!stored(&files, owl).await);
    assert!(c.listed(&bob).await.look.is_made_up());
    assert_eq!(operator::waiting(&c.pool).await.unwrap(), []);
    let r = c.set(&alice, &teal(), 3).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let now = operator::allow(&c.pool, ws).await.unwrap();
    assert_eq!(
        operator::describe_now(ws, &now, &objects),
        format!(
            "now: {name:?} ({ws}), the made-up look\n\
             both the look and the name can be changed there\n"
        )
    );
    c.looks(&alice, &teal(), 3).await;
}

/// A picture whose file can't be deleted is named, not passed over.
#[sqlx::test(migrations = "./migrations")]
async fn the_operator_hears_of_files_left_behind(pool: PgPool) {
    let (c, files) = with_files(pool).await;
    let alice = c.login("alice").await;
    let owl = c.sent(&alice, "icon", icon()).await;
    c.looks(&alice, &with_icon(owl), 0).await;
    let objects = ObjectStore::local(files.path());
    // A folder in the file's place can't be deleted as a file.
    let file = objects.path(&owl.to_string());
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let done = operator::change(&c.pool, &objects, c.s.ws_a, true, None).await;
    let done = done.unwrap();
    assert_eq!((done.undeleted, done.missing), (vec![owl], vec![]));
}

/// In a folder that isn't the server's no file is there to delete: that's said.
#[sqlx::test(migrations = "./migrations")]
async fn the_operator_hears_of_files_that_werent_there(pool: PgPool) {
    let (c, files) = with_files(pool).await;
    let alice = c.login("alice").await;
    let owl = c.sent(&alice, "icon", icon()).await;
    c.looks(&alice, &with_icon(owl), 0).await;
    let elsewhere = tempfile::tempdir().unwrap();
    let wrong = ObjectStore::local(elsewhere.path());
    let done = operator::change(&c.pool, &wrong, c.s.ws_a, true, None).await;
    let done = done.unwrap();
    assert_eq!((done.undeleted, done.missing), (vec![], vec![owl]));
    assert!(stored(&files, owl).await);
}

/// A name and a look are taken away in one go, or one after the other.
#[sqlx::test(migrations = "./migrations")]
async fn the_operator_takes_both_away(pool: PgPool) {
    let (c, files) = with_files(pool).await;
    let ws = c.s.ws_a;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let objects = ObjectStore::local(files.path());
    let name = WorkspaceName::parse("Workspace").unwrap();
    let mut version = 0;
    for at_once in [true, false] {
        let owl = c.sent(&alice, "icon", icon()).await;
        c.looks(&alice, &with_icon(owl), version).await;
        assert_eq!(c.rename(&alice, "Bad Owls").await.status(), 204);
        assert_eq!(c.report_look(&bob, ws).await, StatusCode::NO_CONTENT);
        if !at_once {
            let done = operator::change(&c.pool, &objects, ws, false, Some(&name)).await;
            let said = operator::describe_now(ws, &done.unwrap().now, &objects);
            let file = objects.path(&owl.to_string());
            let still = format!("now: \"Workspace\" ({ws}), icon {}, teal\n", file.display());
            assert!(said.starts_with(&still), "{said}");
            assert!(said.contains("change the name until"), "{said}");
        }
        let also = at_once.then_some(&name);
        let done = operator::change(&c.pool, &objects, ws, true, also).await;
        let now = done.unwrap().now;
        assert!(now.look_locked && now.name_locked && now.look.is_made_up());
        assert_eq!(now.name, "Workspace");
        assert!(!stored(&files, owl).await);
        assert_eq!(operator::waiting(&c.pool).await.unwrap(), []);
        operator::allow(&c.pool, ws).await.unwrap();
        version += 2;
    }
}

/// Everyone in each workspace the command changed is told, and nobody is forgotten when
/// that fails at first.
#[sqlx::test(migrations = "./migrations")]
async fn members_are_told_even_if_it_fails_at_first(pool: PgPool) {
    let config = Config {
        looks_every: std::time::Duration::from_millis(20),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let mut both = Vec::new();
    for who in ["bob", "carol"] {
        let token = c.login(who).await;
        both.push(c.gateway_with(&token, &[DIRECTORY]).await);
    }
    let run = async |sql: &'static str| sqlx::raw_sql(sql).execute(&c.pool).await.unwrap();
    run("ALTER TABLE memberships RENAME TO away").await;
    run("UPDATE workspaces SET look_untold = true").await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let untold = "SELECT count(*) FROM workspaces WHERE look_untold";
    let untold: i64 = sqlx::query_scalar(untold).fetch_one(&c.pool).await.unwrap();
    assert_eq!(untold, 2, "still to be told");
    run("ALTER TABLE away RENAME TO memberships").await;
    for one in &mut both {
        support::next_matching(one, "directory.changed", |f| {
            matches!(f, ServerFrame::DirectoryChanged).then_some(())
        })
        .await;
    }
}

/// The same person reports it again after it changed: the first look stays, and the newest.
#[sqlx::test(migrations = "./migrations")]
async fn reported_again_it_keeps_the_new_look_too(pool: PgPool) {
    let config = Config {
        reports_per_user: (100, std::time::Duration::from_secs(60)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let ws = c.s.ws_a;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let admin = c.admin("root").await;
    let mut looks = Vec::new();
    for (version, colour) in ProfileColour::ALL.into_iter().take(7).enumerate() {
        let look = LookDto {
            colour: Some(colour),
            ..LookDto::default()
        };
        c.looks(&alice, &look, u32::try_from(version).unwrap())
            .await;
        looks.push(look);
        for _ in 0..2 {
            assert_eq!(c.report_look(&bob, ws).await, StatusCode::NO_CONTENT);
        }
        let groups = c.reported(&admin).await;
        assert_eq!(groups[0].reports.len(), 1);
        let seen = groups[0].reports[0].seen.iter().map(|s| s.look.clone());
        let mut kept = looks.clone();
        if kept.len() > 5 {
            kept.drain(1..kept.len() - 4);
        }
        assert_eq!(seen.collect::<Vec<_>>(), kept);
    }
}

/// A look changed while it's being reported: the report keeps the one it's about, and that
/// can be looked at.
#[sqlx::test(migrations = "./migrations")]
async fn a_look_that_changes_while_its_reported(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let admin = c.admin("root").await;
    let owl = c.sent(&alice, "icon", icon()).await;
    c.looks(&alice, &with_icon(owl), 0).await;
    // The report has the workspace, and waits for its reporter's row to be written down.
    let reporter = "SELECT 1 FROM users WHERE id = ANY($1) FOR UPDATE";
    let held = c.hold(reporter, &[c.s.bob.as_uuid()]).await;
    let change = async {
        c.looks(&alice, &teal(), 1).await;
        c.looks(&alice, &LookDto::default(), 2).await;
    };
    let reporting = c.report_look(&bob, c.s.ws_a);
    let (reported, ()) = c.one_behind_the_other(held, reporting, change).await;
    assert_eq!(reported, StatusCode::NO_CONTENT);
    let groups = c.reported(&admin).await;
    let seen: Vec<_> = groups[0].reports[0].seen.iter().map(|s| &s.look).collect();
    assert_eq!(seen, [&with_icon(owl)]);
    assert_eq!(c.sees_picture(&admin, owl).await, StatusCode::OK);
}

/// What a report kept goes 90 days after it closes, as reported messages do, and the look
/// isn't said to have changed because of that.
#[sqlx::test(migrations = "./migrations")]
async fn what_a_report_kept_goes_after_90_days(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let admin = c.admin("root").await;
    c.looks(&alice, &teal(), 0).await;
    assert_eq!(c.report_look(&bob, c.s.ws_a).await, StatusCode::NO_CONTENT);
    let after = async |days| {
        let then = OffsetDateTime::now_utc() + Duration::days(days);
        let swept = yapp_server::reports::sweep_snapshots(&c.pool, then);
        swept.await.unwrap()
    };
    assert_eq!(after(1000).await, 0, "it's open");
    let open = c.reported(&admin).await;
    let done = c.resolve(&admin, &open[0], "dismiss").await;
    assert_eq!(done, StatusCode::NO_CONTENT);
    let closed = async || {
        let r = c.get(&admin, "/v1/admin/reports?status=closed").await;
        let mut groups = r.json::<ReportsResponse>().await.unwrap().groups;
        groups.remove(0)
    };
    assert_eq!(after(89).await, 0);
    assert_eq!(closed().await.reports[0].seen.len(), 1);
    assert_eq!(after(91).await, 1);
    let group = closed().await;
    assert_eq!(group.reports[0].seen, []);
    assert!(!group.look.unwrap().changed_since);
}

/// Workspaces and reports from before looks: nothing about them changes, and they can have
/// a look.
#[sqlx::test(migrations = false)]
async fn a_server_from_before_looks_goes_on(pool: PgPool) {
    empty_database(&pool).await.unwrap();
    let ours = MIGRATOR.iter().find(|m| m.description == "workspace looks");
    let ours = ours.expect("the migration that brings looks").version;
    for m in MIGRATOR.iter().filter(|m| m.version < ours) {
        sqlx::raw_sql(m.sql.clone()).execute(&pool).await.unwrap();
    }
    let ws = insert_workspace(&pool, "Owls").await;
    let ada = insert_user(&pool, "ada", "x").await;
    add_member(&pool, ws, ada, "owner").await;
    let id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO reports (id, workspace_id, reporter_id, subject, reason) \
         VALUES ($1, $2, $3, $3, 'spam')",
    )
    .bind(id)
    .bind(ws.as_uuid())
    .bind(ada.as_uuid())
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO audit_log (workspace_id, actor_id, action, detail) \
         VALUES ($1, $2, 'channel_moved', '#owls to Night')",
    )
    .bind(ws.as_uuid())
    .bind(ada.as_uuid())
    .execute(&pool)
    .await
    .unwrap();

    for m in MIGRATOR.iter().filter(|m| m.version >= ours) {
        sqlx::raw_sql(m.sql.clone()).execute(&pool).await.unwrap();
    }
    let row: (String, i32, bool, bool, bool) = sqlx::query_as(
        "SELECT name, look_version, look_locked, name_locked, look_untold FROM workspaces \
         WHERE id = $1",
    )
    .bind(ws.as_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row, ("Owls".to_owned(), 0, false, false, false));
    let report: (String, Option<uuid::Uuid>) =
        sqlx::query_as("SELECT status, look_of FROM reports WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(report, ("open".to_owned(), None));
    assert_eq!(operator::waiting(&pool).await.unwrap(), []);
    let nowhere = ObjectStore::local(std::env::temp_dir());
    let name = WorkspaceName::parse("Workspace").unwrap();
    let done = operator::change(&pool, &nowhere, ws, true, Some(&name)).await;
    assert_eq!(done.unwrap().now.name, "Workspace");
}

/// A name that was reported is replaced, for everyone, and stays so until it's allowed.
#[sqlx::test(migrations = "./migrations")]
async fn the_operator_replaces_a_reported_name(pool: PgPool) {
    let config = Config {
        looks_every: std::time::Duration::from_millis(20),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let ws = c.s.ws_a;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.looks(&alice, &teal(), 0).await;
    assert_eq!(c.report_look(&bob, ws).await, StatusCode::NO_CONTENT);
    let mut bobs = c.gateway_with(&bob, &[DIRECTORY]).await;
    let name = WorkspaceName::parse("Workspace").unwrap();
    let nowhere = ObjectStore::local(std::env::temp_dir());
    let done = operator::change(&c.pool, &nowhere, ws, false, Some(&name)).await;
    assert!(done.unwrap().missing.is_empty());
    support::next_matching(&mut bobs, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
    let listed = c.listed(&bob).await;
    assert_eq!((listed.name.as_str(), listed.look), ("Workspace", teal()));
    assert_eq!(operator::waiting(&c.pool).await.unwrap(), []);
    let r = c.rename(&alice, "Owls").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let page = c.look_page(&alice).await;
    assert!(page.name_locked && !page.locked);
    c.looks(&alice, &LookDto::default(), 1).await;
    operator::allow(&c.pool, ws).await.unwrap();
    assert_eq!(c.rename(&alice, "Owls").await.status(), 204);
    use AuditAction::{LookAllowed, LookChanged, NameRemoved, WorkspaceRenamed};
    let said: Vec<_> = c.log(&alice).await.into_iter().map(|e| e.0).collect();
    let expected = [
        WorkspaceRenamed,
        LookAllowed,
        LookChanged,
        NameRemoved,
        LookChanged,
    ];
    assert_eq!(said, expected);
}

/// Pictures sent and never used don't pile up, and don't keep others from sending theirs.
#[sqlx::test(migrations = "./migrations")]
async fn only_so_many_pictures_wait_to_be_used(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.everyone_changes_the_look(true).await;
    sqlx::query(
        "INSERT INTO look_pictures (id, workspace_id, place, content_type, size, sent_by) \
         SELECT gen_random_uuid(), $1, 'icon', 'image/png', 1, $2 FROM generate_series(1, 20)",
    )
    .bind(c.s.ws_a.as_uuid())
    .bind(c.s.bob.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    let r = c.send_picture(&bob, "icon", icon()).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    c.sent(&alice, "icon", icon()).await;
}

/// What someone may do is asked again when they save: a picture sent before counts for
/// nothing.
#[sqlx::test(migrations = "./migrations")]
async fn a_switch_taken_after_the_picture_was_sent(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    c.everyone_changes_the_look(true).await;
    let owl = c.sent(&bob, "icon", icon()).await;
    c.everyone_changes_the_look(false).await;
    let r = c.set(&bob, &with_icon(owl), 0).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(c.listed(&bob).await.look.is_made_up());
}

/// The look is for people: a bot's and an AI's token don't read or change it.
#[sqlx::test(migrations = "./migrations")]
async fn no_bot_or_ai_changes_the_look(pool: PgPool) {
    let config = Config {
        mcp: true,
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let owl = c.sent(&alice, "icon", icon()).await;
    c.looks(&alice, &with_icon(owl), 0).await;
    c.everyone_changes_the_look(true).await;
    let bot = c.bot_app(&alice, "com.example.painter", &["messages:read"], "");
    let bot = bot.await.token;
    let ws = c.s.ws_a;
    let on = json!({ "enabled": true });
    let tools = format!("/v1/workspaces/{ws}/ai-tools");
    let r = c.ask_json(&alice, Method::PUT, &tools, &on).await;
    assert_eq!(r.status(), StatusCode::OK);
    let mint = json!({ "workspace_id": ws, "name": "My AI", "password": PW });
    let made = c.post_json(&alice, "/v1/account/ai-tokens", &mint).await;
    let made: AiTokenCreatedResponse = made.json().await.unwrap();
    for (who, token) in [("bot", bot.as_str()), ("AI", made.secret.as_str())] {
        let refused = StatusCode::UNAUTHORIZED;
        let read = c.get(token, &c.look_path()).await;
        assert_eq!(read.status(), refused, "{who}");
        assert_eq!(c.set(token, &teal(), 1).await.status(), refused, "{who}");
        assert_eq!(c.put_back(token, 1).await.status(), refused, "{who}");
        let sent = c.send_picture(token, "icon", icon()).await;
        assert_eq!(sent.status(), refused, "{who}");
        assert_eq!(c.sees_picture(token, owl).await, refused, "{who}");
        assert_eq!(c.rename(token, "Bots").await.status(), refused, "{who}");
        assert_eq!(c.report_look(token, ws).await, refused, "{who}");
    }
    assert_eq!(c.look_page(&alice).await.version, 1);
}

/// `plain`, a picture of any of the kinds, as one of `width` × `height`: only where its
/// size is written is changed, and nobody here looks at its pixels.
fn sized(kind: Kind, width: u16, height: u16) -> Vec<u8> {
    let mut picture = plain(kind).to_vec();
    match kind {
        Kind::Jpeg => {
            // A frame's header: its marker, its length, the bits of a sample, then the size.
            let frame = picture
                .windows(2)
                .position(|two| two[0] == 0xFF && (0xC0..=0xC2).contains(&two[1]))
                .unwrap();
            picture[frame + 5..frame + 7].copy_from_slice(&height.to_be_bytes());
            picture[frame + 7..frame + 9].copy_from_slice(&width.to_be_bytes());
        }
        Kind::Gif => {
            // The plain one moves: this one's only frame is a pixel of it.
            picture = b"GIF89a".to_vec();
            picture.extend(width.to_le_bytes());
            picture.extend(height.to_le_bytes());
            picture.extend([0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
            picture.extend([0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x4C, 0x01, 0, 0x3B]);
        }
        Kind::WebP => match &picture[12..16] {
            b"VP8 " => {
                picture[26..28].copy_from_slice(&width.to_le_bytes());
                picture[28..30].copy_from_slice(&height.to_le_bytes());
            }
            b"VP8L" => {
                let sides = u32::from(width - 1) | (u32::from(height - 1) << 14);
                let more = u32::from_le_bytes(picture[21..25].try_into().unwrap()) & (0xF << 28);
                picture[21..25].copy_from_slice(&(sides | more).to_le_bytes());
            }
            other => panic!("{other:?}"),
        },
        Kind::Png | Kind::Other => unreachable!("see `still`"),
    }
    picture
}

/// Not only PNGs: every kind the app shows can be an icon and a banner.
#[sqlx::test(migrations = "./migrations")]
async fn a_look_takes_every_kind_of_still_picture(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let side = u16::try_from(ICON_SIDE).unwrap();
    let wide = (BANNER_WIDTH as u16, BANNER_HEIGHT as u16);
    for (kind, content_type) in [
        (Kind::Jpeg, "image/jpeg"),
        (Kind::Gif, "image/gif"),
        (Kind::WebP, "image/webp"),
    ] {
        for (place, (width, height)) in [("icon", (side, side)), ("banner", wide)] {
            let r = c
                .send_picture(&alice, place, sized(kind, width, height))
                .await;
            assert_eq!(r.status(), StatusCode::OK, "{content_type} {place}");
            let id = r.json::<LookPictureDto>().await.unwrap().id;
            let r = c.get(&alice, &format!("/v1/look-pictures/{id}")).await;
            assert_eq!(r.headers()["content-type"], content_type, "{place}");
        }
        let wrong = c.send_picture(&alice, "icon", sized(kind, side, side + 1));
        assert_eq!(wrong.await.status(), StatusCode::BAD_REQUEST, "{kind:?}");
    }
}
