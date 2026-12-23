//! How a workspace looks: who may change it, what a picture has to be, two people changing
//! it at once, putting the last look back, and what the server's admins can do about one
//! that was reported. And its name.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW, error_code};
use time::{Duration, OffsetDateTime};
use yapp_domain::{
    BANNER_HEIGHT, BANNER_WIDTH, ICON_SIDE, IconShape, LookPictureId, MAX_ICON_BYTES,
    ProfileColour, UserId, WorkspaceId,
};
use yapp_picture_notes::samples::{PLACE, png_chunk};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    AuditAction, AuditLogResponse, CreateWorkspaceResponse, ListWorkspacesResponse, WorkspaceDto,
};
use yapp_protocol::look::{BannerDto, IconDto, LookDto, LookPageDto, LookPictureDto};
use yapp_protocol::reports::{ReportGroupDto, ReportsResponse};
use yapp_protocol::version::DIRECTORY;
use yapp_server::app::Config;
use yapp_server::auth::hash_password;
use yapp_server::looks::{operator, sweep};
use yapp_server::storage::ObjectStore;
use yapp_server::testing::{add_member, insert_user};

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

    sqlx::query(
        "UPDATE workspace_roles SET switches = array_append(switches, 'change_look') \
         WHERE workspace_id = $1 AND builtin = 'everyone'",
    )
    .bind(c.s.ws_a.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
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
    sqlx::query("UPDATE workspace_looks SET changed_at = changed_at - interval '7 days'")
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(c.look_page(&alice).await.last, None);
    assert_eq!(c.put_back(&alice, 3).await.status(), StatusCode::NOT_FOUND);
}

/// Ten changes an hour and five names a day for the workspace, whoever makes them.
#[sqlx::test(migrations = "./migrations")]
async fn a_look_and_a_name_rest(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let (_, ada) = c.person("ada", "admin").await;
    let looks = [teal(), LookDto::default()];
    for n in 0..10_u32 {
        let who = if n % 2 == 0 { &alice } else { &ada };
        c.looks(who, &looks[n as usize % 2], n).await;
    }
    let r = c.set(&ada, &teal(), 10).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let wait: u64 = r.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((3500..=3601).contains(&wait), "{wait}");
    assert_eq!(
        c.put_back(&alice, 10).await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );

    for n in 0..5 {
        let r = c.rename(&alice, &format!("Owls {n}")).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
    let again = c.rename(&alice, "Owls 4").await;
    assert_eq!(again.status(), StatusCode::NO_CONTENT, "it's called that");
    let r = c.rename(&ada, "Owls").await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);

    c.log_was(Duration::minutes(61)).await;
    c.looks(&ada, &teal(), 10).await;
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

/// Whoever runs the server does the same from its own program.
#[sqlx::test(migrations = "./migrations")]
async fn the_operator_takes_a_reported_look_away(pool: PgPool) {
    let (c, files) = with_files(pool).await;
    let ws = c.s.ws_a;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let owl = c.sent(&alice, "icon", icon()).await;
    c.looks(&alice, &with_icon(owl), 0).await;
    assert_eq!(operator::waiting(&c.pool).await.unwrap(), []);
    assert_eq!(c.report_look(&bob, ws).await, StatusCode::NO_CONTENT);
    let waiting = operator::waiting(&c.pool).await.unwrap();
    assert_eq!((waiting.len(), waiting[0].workspace), (1, ws.as_uuid()));
    assert_eq!(waiting[0].reasons, ["hate"]);
    assert!(!waiting[0].changed_since && waiting[0].notes.is_empty());

    let objects = ObjectStore::local(files.path());
    operator::take_away(&c.pool, &objects, ws).await.unwrap();
    assert!(!stored(&files, owl).await);
    assert!(c.listed(&bob).await.look.is_made_up());
    assert_eq!(operator::waiting(&c.pool).await.unwrap(), []);
    let r = c.set(&alice, &teal(), 2).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    operator::allow(&c.pool, ws).await.unwrap();
    c.looks(&alice, &teal(), 2).await;
}

/// Pictures sent and never used don't pile up.
#[sqlx::test(migrations = "./migrations")]
async fn only_so_many_pictures_wait_to_be_used(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    sqlx::query(
        "INSERT INTO look_pictures (id, workspace_id, place, content_type, size) \
         SELECT gen_random_uuid(), $1, 'icon', 'image/png', 1 FROM generate_series(1, 20)",
    )
    .bind(c.s.ws_a.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    let r = c.send_picture(&alice, "icon", icon()).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}
