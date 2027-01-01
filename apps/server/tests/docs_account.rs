//! What somebody wrote in docs, when they export or delete their account
//! (docs/plans/2026-12-27-docs.md, "With an account"): the export holds their pages and comments
//! as far as they may read them now, and deleting the account takes no words from a page.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/agents.rs"]
mod agent_support;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;
#[path = "support/tree.rs"]
mod tree;

use std::collections::BTreeMap;
use std::io::Read as _;
use std::time::Duration;

use agent_support::{Agents, Linked, ok};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW, comes_true, next_matching};
use yapp_domain::{DocCommentId, DocEdit, DocEditId, DocId, DocPictureId, UserId, WorkspaceId};
use yapp_picture_notes::Kind;
use yapp_picture_notes::samples::plain;
use yapp_protocol::agents::AgentDocDto;
use yapp_protocol::docs::{DocDto, DocPictureDto, DocVersionsResponse, picture_address};
use yapp_protocol::docs_comments::{
    DocCommentDto, DocCommentsResponse, DocMentionsResponse, DocThreadDto,
};
use yapp_protocol::gateway::ServerFrame;
use yapp_server::account::export::ExportConfig;
use yapp_server::app::Config;

/// Alice owns the workspace, Bob and Cy are members.
struct Fx {
    c: Ctx,
    ws: WorkspaceId,
    alice: String,
    bob: String,
    cy: (UserId, String),
    _exports: tempfile::TempDir,
}

/// An export's zip: its entries by name.
struct Zip(BTreeMap<String, Vec<u8>>);

impl Zip {
    fn json(&self, name: &str) -> Value {
        let bytes = self.0.get(name).unwrap_or_else(|| panic!("no {name}"));
        serde_json::from_slice(bytes).unwrap()
    }

    fn text(&self, name: &str) -> &str {
        let bytes = self.0.get(name).unwrap_or_else(|| panic!("no {name}"));
        std::str::from_utf8(bytes).unwrap()
    }

    /// The names under `folder`.
    fn under(&self, folder: &str) -> Vec<&str> {
        let names = self.0.keys().map(String::as_str);
        names.filter(|name| name.starts_with(folder)).collect()
    }

    /// Whether `words` are in a file somewhere, or in a name.
    fn has(&self, words: &str) -> bool {
        let holds = |bytes: &[u8]| String::from_utf8_lossy(bytes).contains(words);
        (self.0.iter()).any(|(name, bytes)| name.contains(words) || holds(bytes))
    }

    /// The pages of the only workspace in it, by title.
    fn pages(&self) -> BTreeMap<String, Value> {
        let pages = self.json("docs.json")["workspaces"][0]["pages"].clone();
        let pages = pages.as_array().cloned().unwrap_or_default();
        let title = |page: &Value| page["title"].as_str().unwrap().to_owned();
        pages.into_iter().map(|p| (title(&p), p)).collect()
    }

    fn comments(&self) -> Vec<Value> {
        let comments = self.json("docs.json")["workspaces"][0]["comments"].clone();
        comments.as_array().cloned().unwrap_or_default()
    }
}

fn exports_in(dir: &tempfile::TempDir) -> ExportConfig {
    ExportConfig {
        dir: dir.path().to_owned(),
        every: Duration::from_millis(50),
        ..ExportConfig::default()
    }
}

/// What the export of `token`'s person holds, asked for now.
async fn exported(c: &Ctx, token: &str) -> Zip {
    let path = "/v1/account/export";
    let ask = |ask: reqwest::RequestBuilder| {
        let ask = ask.bearer_auth(token).header("yapp-features", "account.v1");
        async { ask.send().await.unwrap() }
    };
    let password = json!({ "password": PW });
    let asked = ask(c.http.post(c.url(path)).json(&password)).await;
    assert_eq!(asked.status(), StatusCode::ACCEPTED);
    let state = async || {
        let r = ask(c.http.get(c.url(path))).await;
        let state = r.json::<Value>().await.unwrap()["export"]["state"].clone();
        assert_ne!(state, "failed");
        state == "ready"
    };
    assert!(comes_true(state).await, "not ready in time");
    let r = ask(c.http.get(c.url(&format!("{path}/download")))).await;
    assert_eq!(r.status(), StatusCode::OK);
    let bytes = r.bytes().await.unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut entries = BTreeMap::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).unwrap();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        entries.insert(entry.name().unwrap().into_owned(), bytes);
    }
    Zip(entries)
}

impl Fx {
    async fn new(pool: PgPool) -> Fx {
        let exports = tempfile::tempdir().unwrap();
        let config = Config {
            docs: true,
            account_every: Duration::from_millis(50),
            doc_upkeep_every: Duration::from_millis(50),
            exports: exports_in(&exports),
            ..Config::default()
        };
        let c = Ctx::with_config(pool, config).await;
        let ws = c.s.ws_a;
        Fx {
            alice: c.login("alice").await,
            bob: c.login("bob").await,
            cy: c.joined("cy", ws, "member").await,
            c,
            ws,
            _exports: exports,
        }
    }

    /// A page of Alice's that everyone sees and may change.
    async fn page(&self, title: &str, text: &str) -> DocId {
        let path = format!("/v1/workspaces/{}/docs", self.ws);
        let body = json!({ "title": title, "text": text });
        let r = self.c.post_json(&self.alice, &path, &body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        let doc = r.json::<DocDto>().await.unwrap().summary.id;
        self.set_access(doc, json!({ "everyone": true, "changers": "everyone" }))
            .await;
        doc
    }

    async fn set_access(&self, doc: DocId, mut body: Value) {
        let now = sqlx::query_scalar("SELECT access_version FROM workspace_docs WHERE id = $1");
        let now: i32 = (now.bind(doc.as_uuid()).fetch_one(&self.c.pool))
            .await
            .unwrap();
        body["from"] = json!(now);
        let path = format!("/v1/docs/{doc}/access");
        let r = self.c.put_json(&self.alice, &path, &body).await;
        assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
    }

    async fn read(&self, token: &str, doc: DocId) -> DocDto {
        let r = self.c.get(token, &format!("/v1/docs/{doc}")).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    /// Have `doc` say `text`, as `token`.
    async fn save(&self, token: &str, doc: DocId, text: &str) {
        let now = self.read(token, doc).await.summary;
        let body = json!({ "title": now.title, "text": text, "version": now.version });
        let path = format!("/v1/docs/{doc}");
        let r = self.c.put_json(token, &path, &body).await;
        assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
    }

    /// Type `text` at the start of `doc`, as `token`.
    async fn type_in(&self, token: &str, doc: DocId, text: &str) {
        let on = self.read(token, doc).await.number;
        let path = format!("/v1/docs/{doc}");
        let open = format!("{path}/open");
        let r = self.c.put_json(token, &open, &json!({})).await;
        assert_eq!(r.status(), StatusCode::OK);
        let edit = DocEdit::replacing(0, 0, text);
        let body = json!({ "id": DocEditId::new(), "on": on, "edit": edit });
        let edits = format!("{path}/edits");
        let r = self.c.post_json(token, &edits, &body).await;
        assert_eq!(r.status(), StatusCode::OK);
    }

    async fn say(&self, token: &str, doc: DocId, mut body: Value) -> DocCommentId {
        let id = DocCommentId::new();
        body["id"] = json!(id);
        let path = format!("/v1/docs/{doc}/comments");
        let r = self.c.post_json(token, &path, &body).await;
        assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
        id
    }

    /// The words of `doc` from `from` to `to`, as it is now, to say something about.
    async fn words(&self, doc: DocId, from: usize, to: usize) -> Value {
        let on = self.read(&self.alice, doc).await.number;
        json!({ "on": on, "from": from, "to": to })
    }

    async fn threads(&self, token: &str, doc: DocId) -> Vec<DocThreadDto> {
        let path = format!("/v1/docs/{doc}/comments");
        let r = self.c.get(token, &path).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<DocCommentsResponse>().await.unwrap().threads
    }

    async fn picture(&self, token: &str, doc: DocId) -> DocPictureId {
        let url = self.c.url(&format!("/v1/docs/{doc}/pictures"));
        let sent = self.c.http.post(url).bearer_auth(token);
        let r = sent.body(plain(Kind::Png).to_vec()).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json::<DocPictureDto>().await.unwrap().id
    }

    async fn sql(&self, sql: &'static str, id: uuid::Uuid) {
        let done = sqlx::query(sql).bind(id).execute(&self.c.pool).await;
        done.unwrap();
    }

    async fn count(&self, sql: &'static str, user: UserId) -> i64 {
        let count = sqlx::query_scalar(sql).bind(user.as_uuid());
        count.fetch_one(&self.c.pool).await.unwrap()
    }

    async fn exported(&self, token: &str) -> Zip {
        exported(&self.c, token).await
    }

    /// Bob asks for his account to be deleted, and `with` that.
    async fn ask_as_bob(&self, with: Value) -> StatusCode {
        let mut body = json!({ "password": PW, "username": "bob" });
        body.as_object_mut()
            .unwrap()
            .extend(with.as_object().unwrap().clone());
        let ask = self.c.http.post(self.c.url("/v1/account/delete"));
        let ask = ask.bearer_auth(&self.bob);
        let ask = ask.header("yapp-features", "account.v1").json(&body);
        ask.send().await.unwrap().status()
    }

    /// Delete Bob's account, his messages too, and wait until it's done. The box he ticked said
    /// nothing of comments.
    async fn delete_bob(&self) {
        let asked = self.ask_as_bob(json!({ "delete_messages": true })).await;
        assert_eq!(asked, StatusCode::OK);
        self.bob_is_due().await;
        self.bob_is_done().await;
    }

    async fn bob_is_due(&self) {
        let long_ago = "UPDATE account_deletions \
                        SET requested_at = now() - interval '8 days' WHERE user_id = $1";
        self.sql(long_ago, self.c.s.bob.as_uuid()).await;
    }

    async fn bob_is_done(&self) {
        let bob = self.c.s.bob;
        let done = "SELECT (SELECT count(*) FROM users WHERE id = $1 AND deleted_at IS NOT NULL) \
                    - (SELECT count(*) FROM account_deletions WHERE user_id = $1)";
        assert!(comes_true(async || self.count(done, bob).await == 1).await);
    }

    /// Who said what about `doc`, a thread after the other, as Alice reads it. Nobody's name if
    /// it doesn't say who.
    async fn said(&self, doc: DocId) -> Vec<Vec<(String, String)>> {
        let name = |c: &DocCommentDto| c.author.as_ref().map(|a| a.display_name.clone());
        let threads = self.threads(&self.alice, doc).await;
        let said = threads.iter().map(|thread| {
            let said = thread.comments.iter();
            said.map(|c| (name(c).unwrap_or_default(), c.text.clone()))
                .collect()
        });
        said.collect()
    }

    /// The tables with `word` in a row, whatever the column: as text, or its bytes.
    async fn tables_with(&self, word: &str) -> Vec<String> {
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT table_name::text FROM information_schema.tables \
             WHERE table_schema = 'public' AND table_type = 'BASE TABLE' ORDER BY 1",
        )
        .fetch_all(&self.c.pool)
        .await
        .unwrap();
        let mut found = Vec::new();
        for table in tables {
            let sql = format!(
                "SELECT EXISTS (SELECT 1 FROM \"{table}\" t WHERE t::text ILIKE '%' || $1 || '%' \
                 OR t::text LIKE '%' || encode(convert_to($1, 'UTF8'), 'hex') || '%')"
            );
            let has = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(word);
            if has.fetch_one(&self.c.pool).await.unwrap() {
                found.push(table);
            }
        }
        found
    }

    async fn mentions(&self, token: &str) -> usize {
        let r = self.c.get(token, "/v1/account/doc-mentions").await;
        let mentions = r.json::<DocMentionsResponse>().await.unwrap().mentions;
        mentions.len()
    }
}

/// A box that said that comments go too.
fn with_comments() -> Value {
    json!({ "delete_messages": true, "delete_comments": true })
}

/// What somebody said, as [`Fx::said`] has it.
fn by(name: &str, text: &str) -> (String, String) {
    (name.into(), text.into())
}

#[sqlx::test(migrations = "./migrations")]
async fn an_export_holds_the_pages_and_comments_somebody_wrote(pool: PgPool) {
    let f = Fx::new(pool).await;
    let plan = f.page("Plan", "Bring bread and jam").await;
    let shown = f.picture(&f.bob, plan).await;
    let hers = f.picture(&f.alice, plan).await;
    let picture = |id| format!("![A map]({})", picture_address(id));
    let text = format!(
        "Bring bread and jam\n\n{}\n\n{}",
        picture(shown),
        picture(hers)
    );
    f.save(&f.bob, plan, &text).await;
    // In no version yet: the export has the page as it is.
    f.type_in(&f.bob, plan, "Soon: ").await;
    // Another one of the same name, and one he only read and commented on.
    let second = f.page("plan", "Second").await;
    f.save(&f.bob, second, "Second one").await;
    let rules = f.page("Rules", "Be kind to everyone").await;
    let about = f.words(rules, 3, 7).await;
    let first = f.say(
        &f.bob,
        rules,
        json!({ "text": "How kind?", "about": about }),
    );
    let first = first.await;
    let asked = f.say(&f.alice, rules, json!({ "text": "Who brings tea, @bob?" }));
    let asked = asked.await;
    let answer = json!({ "text": "I do", "thread": asked });
    let answer = f.say(&f.bob, rules, answer).await;

    // A folder has a title only.
    let folder = f.c.folder(&f.alice, f.ws, "Trips", None).await;
    f.set_access(folder, json!({ "everyone": true, "changers": "everyone" }))
        .await;
    let body = json!({ "title": "Raids", "text": "", "version": 1 });
    let r =
        f.c.put_json(&f.bob, &format!("/v1/docs/{folder}"), &body)
            .await;
    assert_eq!(r.status(), StatusCode::OK);
    // And a workspace without docs.
    let other = f.c.s.ws_b;
    yapp_server::testing::add_member(&f.c.pool, other, f.c.s.bob, "member").await;

    let zip = f.exported(&f.bob).await;
    let docs = zip.json("docs.json");
    let empty = json!({ "id": other, "name": "Workspace B", "pages": [], "comments": [] });
    assert_eq!(docs["workspaces"][1], empty, "as one where he sees none");
    assert_eq!(docs["format"], "yapp-export-1");
    assert_eq!(docs["workspaces"][0]["name"], "Workspace A");
    let pages = zip.pages();
    assert_eq!(pages.keys().collect::<Vec<_>>(), ["Plan", "Raids", "plan"]);
    assert_eq!(pages["Raids"]["kind"], "folder");
    let now = format!("Soon: {text}");
    assert_eq!(pages["Plan"]["text"], now);
    assert_eq!(pages["Plan"]["id"], json!(plan));
    let versions = pages["Plan"]["you_wrote_in"].as_array().unwrap();
    let versions: Vec<_> = versions.iter().map(|v| &v["version"]).collect();
    assert_eq!(versions, [2, 3], "the one he saved, and the one to come");
    assert!(pages["Plan"]["you_wrote_in"][0]["since"].is_string());

    // Each to read as well.
    let files = zip.under("docs/");
    assert_eq!(
        files,
        ["docs/Workspace A/Plan.md", "docs/Workspace A/plan (2).md"]
    );
    assert_eq!(zip.text(files[0]), now);
    assert_eq!(zip.text(files[1]), "Second one");

    // The picture he added, as a file he sent, and not Alice's.
    let files = zip.under("files/");
    assert_eq!(files, [format!("files/{shown}-picture.png")]);
    let listed = zip.json("files.json")["files"].clone();
    assert_eq!(listed[0]["kind"], "doc_picture");
    assert_eq!(listed[0]["path"], files[0]);

    let comments = zip.comments();
    let [one, two] = &comments[..] else {
        panic!("his two: {comments:?}")
    };
    assert_eq!(one["id"], json!(first));
    assert_eq!(
        (&one["text"], &one["about"]),
        (&json!("How kind?"), &json!("kind"))
    );
    assert_eq!(one["page"], json!({ "id": rules, "title": "Rules" }));
    assert_eq!((&two["id"], &two["text"]), (&json!(answer), &json!("I do")));
    assert_eq!(two["thread"], json!(asked));
    assert!(!zip.has("Who brings tea"), "others' words in comments");
    assert!(!zip.has("Be kind to everyone"), "a page he only read");

    // Where he was mentioned, as with messages: not the words.
    let mentions = &zip.json("doc_mentions.json")["doc_mentions"];
    assert_eq!(mentions.as_array().unwrap().len(), 1);
    assert_eq!(mentions[0]["page"]["title"], "Rules");
    assert_eq!(mentions[0]["by"], "alice");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_exports_pages_stand_as_in_the_list(pool: PgPool) {
    let f = Fx::new(pool).await;
    for title in ["Evening 10", "Evening 9"] {
        let page = f.page(title, "").await;
        f.save(&f.bob, page, "Bring dice").await;
    }
    let zip = exported(&f.c, &f.bob).await;
    let pages = zip.json("docs.json")["workspaces"][0]["pages"].clone();
    let titles = pages.as_array().unwrap().iter().map(|p| &p["title"]);
    assert_eq!(titles.collect::<Vec<_>>(), ["Evening 9", "Evening 10"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_export_holds_nothing_of_docs_that_somebody_may_not_read(pool: PgPool) {
    let f = Fx::new(pool).await;
    // Bob wrote in all of these, and said something about each.
    let titles = ["Closed", "Binned", "Inside", "Read only"];
    let mut docs = Vec::new();
    for title in titles {
        let doc = f.page(title, &format!("Secret of {title}")).await;
        f.save(&f.bob, doc, &format!("Secret of {title}, says Bob"))
            .await;
        let about = f.words(doc, 0, 6).await;
        let text = format!("Remark on {title}");
        f.say(&f.bob, doc, json!({ "text": text, "about": about }))
            .await;
        f.say(
            &f.alice,
            doc,
            json!({ "text": format!("@bob see {title}") }),
        )
        .await;
        docs.push(doc);
    }
    let [closed, binned, inside, read_only] = docs[..] else {
        panic!()
    };
    let gone = f.picture(&f.bob, read_only).await;
    let with_picture = format!("Secret ![Gone]({})", picture_address(gone));
    f.save(&f.bob, read_only, &with_picture).await;

    f.set_access(closed, json!({ "everyone": false, "people": [f.cy.0] }))
        .await;
    assert_eq!(
        f.c.deleted(&f.alice, binned, 0).await,
        StatusCode::NO_CONTENT
    );
    // One that's open itself, in a folder that isn't.
    let folder = f.c.folder(&f.alice, f.ws, "Vault", None).await;
    assert_eq!(
        f.c.moved(&f.alice, inside, Some(folder)).await,
        StatusCode::NO_CONTENT
    );
    f.set_access(folder, json!({ "everyone": false, "people": [f.cy.0] }))
        .await;
    // He still reads this one, but not what was taken out of it.
    f.save(&f.alice, read_only, "Nothing to see").await;
    f.set_access(
        read_only,
        json!({ "everyone": true, "changers": "managers" }),
    )
    .await;
    // And a workspace that he left.
    let left = f.c.s.ws_b;
    yapp_server::testing::add_member(&f.c.pool, left, f.c.s.bob, "admin").await;
    f.c.page(&f.bob, left, "Left behind", None).await;
    let leave = "DELETE FROM memberships WHERE user_id = $1 \
                 AND workspace_id = (SELECT id FROM workspaces WHERE name = 'Workspace B')";
    f.sql(leave, f.c.s.bob.as_uuid()).await;

    let zip = f.exported(&f.bob).await;
    for hidden in [
        "Closed",
        "Binned",
        "Inside",
        "Vault",
        "Left behind",
        "Workspace B",
        "Secret",
        "@bob see",
    ] {
        assert!(!zip.has(hidden), "{hidden:?} is in the export");
    }
    for doc in [closed, binned, inside] {
        assert!(!zip.has(&doc.to_string()), "nor that it's there");
    }
    assert!(!zip.has(&gone.to_string()), "nor a picture taken out");
    let pages = zip.pages();
    assert_eq!(pages.keys().collect::<Vec<_>>(), ["Read only"]);
    assert_eq!(pages["Read only"]["text"], "Nothing to see");
    let comments = zip.comments();
    assert_eq!(comments.len(), 1, "{comments:?}");
    assert_eq!(comments[0]["text"], "Remark on Read only");
    assert_eq!(comments[0].get("about"), None, "those words were taken out");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_export_goes_on_past_a_page_that_cant_be_read(pool: PgPool) {
    let f = Fx::new(pool).await;
    for title in ["Broken", "Whole"] {
        let doc = f.page(title, "Before").await;
        f.save(&f.bob, doc, "After").await;
        if title == "Broken" {
            // An edit that doesn't fit the text.
            let wrong = serde_json::to_value(DocEdit::replacing(900, 1, "x")).unwrap();
            sqlx::query(
                "INSERT INTO workspace_doc_edits (doc_id, number, edit_id, edit) \
                 SELECT $1, coalesce(max(number), 0) + 1, gen_random_uuid(), $2 \
                 FROM workspace_doc_edits WHERE doc_id = $1",
            )
            .bind(doc.as_uuid())
            .bind(wrong)
            .execute(&f.c.pool)
            .await
            .unwrap();
        }
    }
    let zip = f.exported(&f.bob).await;
    assert_eq!(zip.under("docs/"), ["docs/Workspace A/Whole.md"]);
    let pages = zip.pages();
    assert_eq!(pages["Broken"]["unreadable"], true);
    assert_eq!(pages["Broken"]["text"], "", "not what it said before");
    assert_eq!(pages["Whole"].get("unreadable"), None);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_export_from_a_server_without_docs_has_none(pool: PgPool) {
    let mut f = Fx::new(pool).await;
    let doc = f.page("Plan", "Bring bread").await;
    f.save(&f.bob, doc, "Bring jam").await;
    let config = Config {
        docs: false,
        ..(*f.c.srv.state().config).clone()
    };
    f.c = f.c.restarted_as(config).await;
    let zip = f.exported(&f.bob).await;
    assert!(
        !zip.has("Bring jam"),
        "he can't read them in the app either"
    );
    assert!(!zip.0.contains_key("docs.json") && !zip.0.contains_key("doc_mentions.json"));
}

/// Also with "Also delete my messages" ticked: others rely on the page, and answered his comment.
#[sqlx::test(migrations = "./migrations")]
async fn what_somebody_wrote_in_docs_stays_as_from_a_deleted_account(pool: PgPool) {
    let f = Fx::new(pool).await;
    let bob = f.c.s.bob;
    let plan = f.page("Plan", "Bring bread").await;
    let map = f.picture(&f.bob, plan).await;
    let text = format!("Bring bread, @alice\n\n![A map]({})", picture_address(map));
    f.save(&f.bob, plan, &text).await;
    let first = f
        .say(&f.bob, plan, json!({ "text": "Which bread, @cy?" }))
        .await;
    f.say(
        &f.cy.1,
        plan,
        json!({ "text": "Rye, @bob", "thread": first }),
    )
    .await;
    let alone = f.say(&f.bob, plan, json!({ "text": "And jam" })).await;
    let done = format!("/v1/docs/{plan}/comments/{alone}/done");
    let r = f.c.put_json(&f.bob, &done, &json!({ "done": true })).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    // A page only he and those who run the workspace see, one he put into the bin, and one that
    // names somebody who can't see it.
    let his = f.page("His", "For Bob").await;
    f.set_access(
        his,
        json!({ "everyone": false, "people": [bob], "changers": "everyone" }),
    )
    .await;
    f.save(&f.bob, his, "Ask @cy").await;
    let kept_names = "SELECT count(*) FROM doc_names WHERE by_id = $1";
    let kept = async || f.count(kept_names, bob).await == 1;
    assert!(comes_true(kept).await, "looked at once he pauses");
    let binned = f.page("Binned", "Old").await;
    f.save(&f.bob, binned, "Older").await;
    f.sql(
        "UPDATE workspace_docs SET deleted_at = now(), deleted_with = id, \
         deleted_by = (SELECT id FROM users WHERE username = 'bob') WHERE id = $1",
        binned.as_uuid(),
    )
    .await;
    let mentions = async |token: &str| {
        let r = f.c.get(token, "/v1/account/doc-mentions").await;
        r.json::<DocMentionsResponse>().await.unwrap().mentions
    };
    assert_eq!(mentions(&f.cy.1).await.len(), 1);

    f.delete_bob().await;

    // Every page says what it did, by "Deleted account".
    for (doc, says) in [(plan, text.as_str()), (his, "Ask @cy")] {
        let page = f.read(&f.alice, doc).await;
        assert_eq!(page.text, says);
        let by = page.summary.changed_by.unwrap();
        assert_eq!((by.id, by.display_name.as_str()), (bob, "Deleted account"));
    }
    let r =
        f.c.get(&f.alice, &format!("/v1/docs/{plan}/versions"))
            .await;
    let versions = r.json::<DocVersionsResponse>().await.unwrap().versions;
    assert_eq!(versions.len(), 2);
    assert!(
        !serde_json::to_string(&versions)
            .unwrap()
            .contains("\"bob\"")
    );
    let r = f.c.get(&f.cy.1, &format!("/v1/docs/{his}")).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "nor opened to others");
    let bin = f.c.bin(&f.alice, f.ws).await;
    let by = bin[0].deleted_by.as_ref().unwrap();
    assert_eq!(by.display_name, "Deleted account");
    // Its pictures too, no longer with who added them.
    let picture = format!("/v1/docs/{plan}/pictures/{map}");
    let r = f.c.get(&f.cy.1, &picture).await;
    assert_eq!(r.status(), StatusCode::OK);

    // What he said about it, and what others answered.
    let threads = f.threads(&f.alice, plan).await;
    let said: Vec<_> = (threads.iter().flat_map(|t| &t.comments))
        .map(|c| (c.author.as_ref().unwrap().display_name.as_str(), &*c.text))
        .collect();
    let gone = "Deleted account";
    let expected = [
        (gone, "Which bread, @cy?"),
        ("Cy", "Rye, @bob"),
        (gone, "And jam"),
    ];
    assert_eq!(said, expected);
    assert_eq!(threads[1].done_by.as_ref().unwrap().display_name, gone);
    let to_cy = mentions(&f.cy.1).await;
    assert_eq!(to_cy[0].by.as_ref().unwrap().display_name, gone);

    // His edits stay for their week, as the page is made of them; what was only about him goes.
    let edits = "SELECT count(*) FROM workspace_doc_edits WHERE user_id = $1";
    assert!(f.count(edits, bob).await > 0);
    for (what, sql) in [
        (
            "names he wrote or was",
            "SELECT count(*) FROM doc_names WHERE $1 IN (user_id, by_id)",
        ),
        (
            "where he was mentioned",
            "SELECT count(*) FROM doc_mentions WHERE user_id = $1",
        ),
        (
            "the pages he's named on",
            "SELECT count(*) FROM workspace_doc_access WHERE user_id = $1",
        ),
        (
            "what he wrote in",
            "SELECT count(*) FROM workspace_doc_authors WHERE user_id = $1",
        ),
        (
            "his pictures",
            "SELECT count(*) FROM workspace_doc_pictures WHERE added_by = $1",
        ),
    ] {
        assert_eq!(f.count(sql, bob).await, 0, "{what}");
    }
}

/// Each of his comments has the word "quokka" in it, and nothing else has.
#[sqlx::test(migrations = "./migrations")]
async fn comments_go_with_the_messages_where_the_box_said_so(pool: PgPool) {
    let f = Fx::new(pool).await;
    let cy = &f.cy.1;
    let plan = f.page("Plan", "Bring bread and jam").await;
    f.save(&f.bob, plan, "Bring bread and jam today").await;
    // Answered by somebody else and himself, only by himself, and his own answer to Alice.
    let about = f.words(plan, 6, 11).await;
    let bread = json!({ "text": "Quokka bread, @cy?", "about": about });
    let bread = f.say(&f.bob, plan, bread).await;
    let rye = json!({ "text": "Rye", "thread": bread });
    f.say(cy, plan, rye).await;
    let more = json!({ "text": "Quokka rye, @cy", "thread": bread });
    f.say(&f.bob, plan, more).await;
    let alone = f.say(&f.bob, plan, json!({ "text": "Quokka jam" })).await;
    let more = json!({ "text": "Quokka honey, @cy", "thread": alone });
    f.say(&f.bob, plan, more).await;
    let tea = f.say(&f.alice, plan, json!({ "text": "Tea?" })).await;
    let me = json!({ "text": "Quokka tea", "thread": tea });
    f.say(&f.bob, plan, me).await;
    f.say(cy, plan, json!({ "text": "Thanks", "thread": tea }))
        .await;
    // On a page he can't see any more, and on one in the bin.
    let closed = f.page("Closed", "Not for Bob").await;
    let binned = f.page("Binned", "Old").await;
    for doc in [closed, binned] {
        let his = f.say(&f.bob, doc, json!({ "text": "Quokka here" })).await;
        f.say(cy, doc, json!({ "text": "Seen", "thread": his }))
            .await;
        f.say(&f.bob, doc, json!({ "text": "Quokka there" })).await;
    }
    f.set_access(closed, json!({ "everyone": false, "people": [f.cy.0] }))
        .await;
    let binning = "UPDATE workspace_docs SET deleted_at = now(), deleted_with = id WHERE id = $1";
    f.sql(binning, binned.as_uuid()).await;
    assert_eq!(
        f.tables_with("quokka").await,
        ["doc_comments", "doc_mentions"]
    );
    assert_eq!(f.mentions(cy).await, 3);
    // Cy has the page open.
    let speaks = ["docs.v1", "docs.live.v1", "docs.comments.v1"];
    let mut cys = f.c.gateway_with(cy, &speaks).await;
    let open = format!("/v1/docs/{plan}/open");
    let r = f.c.put_json(cy, &open, &json!({})).await;
    assert_eq!(r.status(), StatusCode::OK);

    assert_eq!(f.ask_as_bob(with_comments()).await, StatusCode::OK);
    f.bob_is_due().await;
    f.bob_is_done().await;

    // Nobody's answer is lost, and his words are nowhere: not in what Cy was told of either.
    let expected = [
        vec![by("", "Deleted"), by("Cy", "Rye")],
        vec![by("Alice", "Tea?"), by("Cy", "Thanks")],
    ];
    assert_eq!(f.said(plan).await, expected);
    let thread = &f.threads(&f.alice, plan).await[0];
    assert_eq!(thread.words, "bread", "the page's words, which stay");
    assert!(thread.at.is_some());
    f.sql(
        "UPDATE workspace_docs SET deleted_at = NULL, deleted_with = NULL WHERE id = $1",
        binned.as_uuid(),
    )
    .await;
    for doc in [closed, binned] {
        let expected = [vec![by("", "Deleted"), by("Cy", "Seen")]];
        assert_eq!(f.said(doc).await, expected);
    }
    assert_eq!(f.tables_with("quokka").await, Vec::<String>::new());
    assert_eq!(f.mentions(cy).await, 0);
    // What he wrote in the page is the page's.
    let page = f.read(&f.alice, plan).await;
    assert_eq!(page.text, "Bring bread and jam today");
    assert_eq!(page.summary.changed_by.unwrap().id, f.c.s.bob);
    // Open apps read both again.
    let mentions = |frame| matches!(frame, ServerFrame::DocMentions).then_some(());
    let comments = |frame| match frame {
        ServerFrame::DocComments { doc_id } => (doc_id == plan).then_some(()),
        _ => None,
    };
    next_matching(&mut cys, "doc.comments", comments).await;
    next_matching(&mut cys, "doc.mentions", mentions).await;
}

/// A request from before an update, as the server then wrote it.
#[sqlx::test(migrations = "./migrations")]
async fn whoever_asked_before_comments_went_along_keeps_them(pool: PgPool) {
    let f = Fx::new(pool).await;
    let plan = f.page("Plan", "Bring bread").await;
    f.say(&f.bob, plan, json!({ "text": "Which, @cy?" })).await;
    let asked = "INSERT INTO account_deletions (user_id, delete_messages, requested_at) \
                 VALUES ($1, true, now() - interval '8 days')";
    f.sql(asked, f.c.s.bob.as_uuid()).await;
    f.bob_is_done().await;
    let expected = [vec![by("Deleted account", "Which, @cy?")]];
    assert_eq!(f.said(plan).await, expected);
    assert_eq!(f.mentions(&f.cy.1).await, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn comments_stay_when_the_deletion_is_called_off(pool: PgPool) {
    let mut f = Fx::new(pool).await;
    let plan = f.page("Plan", "Bring bread").await;
    f.say(&f.bob, plan, json!({ "text": "Which, @cy?" })).await;
    assert_eq!(f.ask_as_bob(with_comments()).await, StatusCode::OK);
    let nearly = "UPDATE account_deletions SET requested_at = now() - interval '6 days 23 hours' \
                  WHERE user_id = $1 AND delete_comments";
    f.sql(nearly, f.c.s.bob.as_uuid()).await;
    f.bob = f.c.login("bob").await;
    let asked = "SELECT count(*) FROM account_deletions WHERE user_id = $1";
    assert_eq!(f.count(asked, f.c.s.bob).await, 0);
    assert_eq!(f.said(plan).await, [vec![by("Bob", "Which, @cy?")]]);
    assert_eq!(f.mentions(&f.cy.1).await, 1);

    // Asked for again, with a box that says they stay: what was said the first time is over.
    f.delete_bob().await;
    let expected = [vec![by("Deleted account", "Which, @cy?")]];
    assert_eq!(f.said(plan).await, expected);
}

/// The server stops between two pages, as it waits for its turn at the second.
#[sqlx::test(migrations = "./migrations")]
async fn deleting_comments_goes_on_after_a_restart(pool: PgPool) {
    let mut f = Fx::new(pool).await;
    let (one, two) = (f.page("One", "1").await, f.page("Two", "2").await);
    for doc in [one, two] {
        let his = f.say(&f.bob, doc, json!({ "text": "Quokka, @cy" })).await;
        f.say(&f.cy.1, doc, json!({ "text": "Yes", "thread": his }))
            .await;
        f.say(&f.bob, doc, json!({ "text": "Quokka too" })).await;
    }
    assert_eq!(f.ask_as_bob(with_comments()).await, StatusCode::OK);
    let whole = "SELECT 1 FROM workspace_docs WHERE id = ANY($1) FOR UPDATE";
    let held = f.c.hold(whole, &[two.as_uuid()]).await;
    f.bob_is_due().await;
    f.c.someone_waits().await;

    let config = f.c.srv.state().config.clone();
    let gone = [vec![by("", "Deleted"), by("Cy", "Yes")]];
    let there = [
        vec![by("Deleted account", "Quokka, @cy"), by("Cy", "Yes")],
        vec![by("Deleted account", "Quokka too")],
    ];
    let still_asked = "SELECT count(*) FROM account_deletions \
                       WHERE user_id = $1 AND purged_at IS NOT NULL AND delete_comments";
    f.c = f.c.restarted_as(Config::clone(&config)).await;
    // The one that was stopped is cut off where it stood.
    let cut = "SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity \
               WHERE datname = current_database() AND wait_event_type = 'Lock' \
               AND $1::uuid IS NOT NULL";
    assert!(f.count(cut, f.c.s.bob).await > 0);
    assert_eq!(f.said(one).await, gone);
    assert_eq!(f.said(two).await, there);
    assert_eq!(f.count(still_asked, f.c.s.bob).await, 1);

    held.commit().await.unwrap();
    f.bob_is_done().await;
    assert_eq!(f.said(one).await, gone, "the first is left as it is");
    assert_eq!(f.said(two).await, gone);
    assert_eq!(f.tables_with("quokka").await, Vec::<String>::new());
}

/// More pages than one round takes: whoever asked isn't forgotten before the last.
#[sqlx::test(migrations = "./migrations")]
async fn comments_on_many_pages_all_go(pool: PgPool) {
    let f = Fx::new(pool).await;
    let pages = "WITH docs AS (INSERT INTO workspace_docs (id, workspace_id) \
                 SELECT gen_random_uuid(), $1 FROM generate_series(1, 230) RETURNING id) \
                 INSERT INTO doc_comments (id, doc_id, author_id, text) \
                 SELECT gen_random_uuid(), docs.id, u.id, 'Quokka' FROM docs, users u \
                 WHERE u.username IN ('bob', 'cy')";
    f.sql(pages, f.ws.as_uuid()).await;
    assert_eq!(f.ask_as_bob(with_comments()).await, StatusCode::OK);
    f.bob_is_due().await;
    f.bob_is_done().await;
    let left = "SELECT count(*) FROM doc_comments WHERE author_id = $1";
    assert_eq!(f.count(left, f.c.s.bob).await, 0);
    assert_eq!(f.count(left, f.cy.0).await, 230, "only his own go");
}

#[sqlx::test(migrations = "./migrations")]
async fn comments_only_go_along_with_the_messages(pool: PgPool) {
    let f = Fx::new(pool).await;
    let alone = json!({ "delete_comments": true });
    assert_eq!(f.ask_as_bob(alone).await, StatusCode::BAD_REQUEST);
    let asked = "SELECT count(*) FROM account_deletions WHERE user_id = $1";
    assert_eq!(f.count(asked, f.c.s.bob).await, 0);
    // An app says that they go only where the server lists it, which one without docs doesn't.
    let features = ["account.v1", "account.comments.v1"];
    assert_eq!(f.c.server_lists(&f.bob, &features).await, features);
    let c = f.c.restarted_as(Config::default()).await;
    assert_eq!(c.server_lists(&f.bob, &features).await, ["account.v1"]);
}

/// `agent` makes a page in `parent` that shows a picture it added: that one's id.
async fn made_with_picture(a: &Agents, agent: &Linked, parent: DocId, title: &str) -> DocPictureId {
    let body = json!({ "request_id": DocEditId::new(), "parent": parent,
        "title": title, "text": format!("Words of {title}") });
    let r = a.c.post_json(&agent.token, "/v1/bot/docs", &body).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let page = r.json::<AgentDocDto>().await.unwrap().id;
    let url = a.c.url(&format!("/v1/bot/docs/{page}/pictures"));
    let sent = a.c.http.post(url).bearer_auth(&agent.token);
    let r = sent.body(plain(Kind::Png).to_vec()).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let picture = r.json::<DocPictureDto>().await.unwrap().id;
    let shown = format!("![A map]({})", picture_address(picture));
    let body = json!({ "request_id": DocEditId::new(),
        "changes": [{ "append": { "text": shown } }] });
    let edits = format!("/v1/bot/docs/{page}/edits");
    let _: Value = ok(a.c.post_json(&agent.token, &edits, &body).await).await;
    picture
}

/// Its pages are its owner's, as in the app, where they still see them. Nobody else gets them.
#[sqlx::test(migrations = "./migrations")]
async fn an_export_holds_what_your_agents_made(pool: PgPool) {
    let exports = tempfile::tempdir().unwrap();
    let config = Config {
        exports: exports_in(&exports),
        ..agent_support::config()
    };
    let a = Agents::with(pool, config).await;
    a.role(a.c.s.bob, "member").await;
    a.bob_is_staff(&["manage_apps"]).await;
    let plan = a.c.page(&a.alice, a.ws(), "Plan", None).await;
    let vault = a.c.page(&a.alice, a.ws(), "Vault", None).await;
    let atlas = a.linked(&a.bob, "Atlas").await;
    let quill = a.linked(&a.bob, "Quill").await;
    let hers = a.linked(&a.alice, "Forge").await;
    for (token, agent) in [(&a.bob, &atlas), (&a.bob, &quill), (&a.alice, &hers)] {
        a.let_in_to_write(token, agent, plan).await;
    }
    a.let_in_to_write(&a.bob, &atlas, vault).await;
    let shown = made_with_picture(&a, &atlas, plan, "Weekend").await;
    let of_removed = made_with_picture(&a, &quill, plan, "Older").await;
    made_with_picture(&a, &hers, plan, "Hers").await;
    made_with_picture(&a, &atlas, vault, "Hidden").await;
    a.close(vault, &[]).await;
    let quill = format!("/v1/installations/{}", quill.dto.installation_id);
    let removed = a.c.delete(&a.bob, &quill).await;
    assert!(removed.status().is_success());

    let zip = exported(&a.c, &a.bob).await;
    let pages = zip.pages();
    assert_eq!(pages.keys().collect::<Vec<_>>(), ["Older", "Weekend"]);
    let text = zip.text("docs/Workspace A/Weekend.md");
    assert!(text.contains("Words of Weekend"));
    assert_eq!(pages["Weekend"]["you_wrote_in"], json!([]));
    assert!(!zip.has("Words of Hers") && !zip.has("Words of Hidden"));
    // The one that Quill added is named by its page only: nothing says any more whose Quill was.
    let files = zip.under("files/");
    assert_eq!(files, [format!("files/{shown}-picture.png")]);
    assert!(
        pages["Older"]["text"]
            .as_str()
            .unwrap()
            .contains(&picture_address(of_removed))
    );

    let zip = exported(&a.c, &a.alice).await;
    assert!(zip.has("Words of Hers"));
    assert!(!zip.has("Words of Weekend") && !zip.has("Words of Older"));
}
