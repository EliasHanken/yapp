//! Docs through the whole app, against a server on this computer that keeps them as ours
//! does.
#![allow(clippy::unwrap_used)]

mod at_rest;
mod beside;
mod from_for_you;
mod history;
mod in_the_bin;
mod list;
mod mentioned;
mod one_community;
mod typing_together;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{Modifiers, TestAppContext};
use serde::Serialize;
use time::OffsetDateTime;
use yapp_domain::{ChannelKind, DocChangers, DocId, DocKind, DocPictureId, WorkspaceId};
use yapp_protocol::docs::{
    DocAccessResponse, DocBinResponse, DocDto, DocInBinDto, DocPictureDto, DocSummaryDto,
    DocVersionsResponse, DocsResponse, MoveDocRequest, NewDocRequest, SaveDocRequest,
    SetDocAccessRequest, picture_address,
};
use yapp_protocol::docs_comments::{
    CantSeeResponse, DocCommentDto, DocCommentsResponse, DocMentionDto, DocMentionsResponse,
    DocThreadDoneRequest, DocThreadDto, NewDocCommentRequest, NewDocCommentResponse,
};
use yapp_protocol::docs_live::DocSelection;
use yapp_protocol::docs_search::{DocHitDto, DocSearchResponse};
use yapp_protocol::http::{ErrorBody, ErrorCode, ErrorDetail, ListMembersResponse, UserDto};
use yapp_protocol::roles::ListRolesResponse;

use crate::a11y_tree;
use crate::form::testing::{Asked, client_served, run_jobs_until};
use crate::role_look::tests::{a_member, a_role, built_ins};
use crate::rooms::shell_tests::{Opened, channel, two_workspaces};
use crate::shell::Shell;
use crate::shell_fixture::person;

mod pictures;
mod side_tree;
mod slow_answers;
mod way;
mod who_may;

/// The server's docs, each with its versions, oldest first.
#[derive(Default)]
struct Kept {
    docs: Vec<Vec<DocDto>>,
    /// What was deleted, each with what went with it, last first.
    bin: Vec<(DocInBinDto, Vec<Vec<DocDto>>)>,
    /// Only when asked what's in the bin.
    bin_broken: bool,
    /// You may write them, in every workspace.
    may_write: bool,
    /// But not in this one.
    only_read: Option<WorkspaceId>,
    /// Those who may write there may also say who does, unless this says no.
    only_writes: bool,
    /// It's from before every member wrote, and says nothing of who sets access or deletes.
    is_older: bool,
    /// It doesn't answer as it should.
    broken: bool,
    /// Only when asked for a picture.
    pictures_broken: bool,
    /// While it's there, what's written, moved or deleted is done and not answered yet.
    slow: Option<tokio::sync::watch::Sender<()>>,
    /// The same for the lists of pages, and how many were asked for.
    slow_lists: Option<tokio::sync::watch::Sender<()>>,
    lists_asked: usize,
    /// The same for the pages themselves.
    slow_pages: Option<tokio::sync::watch::Sender<()>>,
    /// What was searched for in the text of pages, whether that fails, and the same for its
    /// answers.
    searched: Vec<String>,
    searches_broken: bool,
    slow_searches: Option<tokio::sync::watch::Sender<()>>,
    /// How often the versions were.
    versions_asked: usize,
    /// What's written, moved or deleted is done, and the answer doesn't come.
    lost: bool,
    /// More was typed than the newest versions say.
    typing: bool,
    /// Who sees and changes a doc, once that's been set.
    access: Option<SetDocAccessRequest>,
    /// The workspace's roles beside its built-in ones and Raiders.
    more_roles: Vec<yapp_protocol::roles::RoleDto>,
    /// What's said about each doc.
    threads: Vec<DocThreadDto>,
    /// Those who are asked about and can’t see any.
    blind: Vec<UserDto>,
    /// How often that was asked.
    looked: usize,
    /// Who writes the comments that are sent.
    you: Option<UserDto>,
    /// Where you're mentioned.
    mentions: Vec<DocMentionDto>,
}

fn json(status: u16, body: &impl Serialize) -> (u16, String) {
    (status, serde_json::to_string(body).unwrap())
}

fn refused(status: u16, code: ErrorCode) -> (u16, String) {
    let error = ErrorDetail {
        code,
        message: "no".into(),
        limit: None,
        user_id: None,
        problems: Vec::new(),
        near: Vec::new(),
    };
    json(status, &ErrorBody { error })
}

fn version(of: &DocDto, version: u32, by: &str, title: String, text: String) -> DocDto {
    DocDto {
        summary: DocSummaryDto {
            title,
            version,
            changed_by: Some(person(by)),
            changed_at: OffsetDateTime::now_utc(),
            ..of.summary.clone()
        },
        text,
        number: None,
    }
}

/// What every picture that's sent is called.
const PICTURE: DocPictureId = DocPictureId::from_uuid(uuid::Uuid::from_u128(7));
/// Who sees and changes a doc, once set as `set`.
fn told_access(set: Option<&SetDocAccessRequest>) -> DocAccessResponse {
    let someone = |id: &yapp_domain::UserId| yapp_protocol::http::UserDto {
        id: *id,
        ..person("Tom")
    };
    DocAccessResponse {
        version: set.map_or(1, |s| s.from + 1),
        everyone: set.is_none_or(|s| s.everyone),
        roles: set.map_or(Vec::new(), |s| s.roles.clone()),
        people: set.map_or(Vec::new(), |s| s.people.iter().map(someone).collect()),
        changers: set.map_or(DocChangers::AsAbove, |s| s.changers),
        change_roles: set.map_or(Vec::new(), |s| s.change_roles.clone()),
        change_people: Vec::new(),
        agents: Vec::new(),
    }
}

impl Kept {
    fn add(&mut self, workspace: WorkspaceId, title: &str, text: &str) -> DocDto {
        self.add_in(workspace, None, DocKind::Page, title, text)
    }

    fn add_in(
        &mut self,
        workspace: WorkspaceId,
        parent: Option<DocId>,
        kind: DocKind,
        title: &str,
        text: &str,
    ) -> DocDto {
        let doc = DocDto {
            summary: DocSummaryDto {
                id: DocId::new(),
                workspace_id: workspace,
                kind,
                parent,
                closed: false,
                may_change: None,
                may_delete: None,
                title: title.into(),
                version: 1,
                changed_by: Some(person("Ada")),
                changed_at: OffsetDateTime::now_utc(),
                authors: Vec::new(),
                more_authors: 0,
            },
            text: text.into(),
            number: None,
        };
        self.docs.push(vec![doc.clone()]);
        doc
    }

    /// `docs` were deleted with `id`, by Ada.
    fn put_in(&mut self, id: DocId, docs: Vec<Vec<DocDto>>) {
        let of = docs.iter().find(|d| d[0].summary.id == id).unwrap();
        let told = DocInBinDto {
            doc: of.last().unwrap().summary.clone(),
            inside: docs.len() - 1,
            place_gone: false,
            deleted_at: OffsetDateTime::now_utc(),
            deleted_by: Some(person("Ada")),
        };
        self.bin.insert(0, (told, docs));
        // What stood in one of those has no place to go back to.
        for (told, _) in &mut self.bin {
            let is_there = |p: DocId| self.docs.iter().any(|d| d[0].summary.id == p);
            told.place_gone |= told.doc.parent.is_some_and(|p| !is_there(p));
            told.doc.parent = told.doc.parent.filter(|_| !told.place_gone);
        }
    }

    /// The `at`th of the bin is restored.
    fn take_out(&mut self, at: usize) {
        let (told, mut docs) = self.bin.remove(at);
        for version in docs.iter_mut().flatten() {
            if version.summary.id == told.doc.id && told.place_gone {
                (version.summary.parent, version.summary.closed) = (None, true);
            }
        }
        self.docs.append(&mut docs);
    }

    fn save(&mut self, doc: usize, by: &str, title: String, text: String) -> DocDto {
        let last = self.docs[doc].last().unwrap();
        let next = version(last, last.summary.version + 1, by, title, text);
        self.docs[doc].push(next.clone());
        next
    }

    /// The newest texts, in the order they were made.
    fn texts(&self) -> Vec<&str> {
        let docs = self.docs.iter();
        docs.map(|d| d.last().unwrap().text.as_str()).collect()
    }

    fn answer(&mut self, asked: &Asked) -> (u16, String) {
        if self.broken {
            return refused(500, ErrorCode::Internal);
        }
        let (path, query) = asked.path.split_once('?').unwrap_or((&asked.path, ""));
        let told = query
            .strip_prefix("inside=")
            .map_or(0, |n| n.parse().unwrap());
        let parts: Vec<&str> = path.trim_start_matches("/v1/").split('/').collect();
        if let ["workspaces", ws, "docs"] = parts[..] {
            let ws: WorkspaceId = ws.parse().unwrap();
            if asked.method == "POST" {
                let new: NewDocRequest = serde_json::from_str(&asked.body).unwrap();
                let made = self.add_in(ws, new.parent, new.kind, &new.title, &new.text);
                return json(201, &made);
            }
            let newest = self.docs.iter().map(|d| d.last().unwrap().summary.clone());
            let docs = newest.filter(|d| d.workspace_id == ws).collect();
            let may_write = self.may_write && self.only_read != Some(ws);
            let may_set_access = (!self.is_older).then_some(may_write && !self.only_writes);
            let all = DocsResponse {
                docs,
                may_write,
                may_set_access,
            };
            return json(200, &all);
        }
        if let ["workspaces", ws, "docs", "search"] = parts[..] {
            let typed = query.strip_prefix("q=").unwrap().replace(['+'], " ");
            let typed = typed.replace("%20", " ").trim().to_owned();
            self.searched.push(typed.clone());
            if self.searches_broken {
                return refused(500, ErrorCode::Internal);
            }
            let ws: WorkspaceId = ws.parse().unwrap();
            let newest = self.docs.iter().map(|d| d.last().unwrap());
            let hits = newest.filter(|d| d.summary.workspace_id == ws);
            let words = yapp_domain::SearchWords::typed(&typed);
            let hits = hits.filter_map(|doc| {
                let at = words.places(&doc.text).first()?.at.start;
                let line = doc.text.lines().find(|l| !words.places(l).is_empty())?;
                Some(DocHitDto {
                    doc_id: doc.summary.id,
                    at: doc.text[..at].chars().count(),
                    piece: line.to_owned(),
                })
            });
            let hits = hits.collect();
            let has_more = false;
            return json(200, &DocSearchResponse { hits, has_more });
        }
        if let ["workspaces", ws, "docs", "bin"] = parts[..] {
            if self.bin_broken {
                return refused(500, ErrorCode::Internal);
            }
            let ws: WorkspaceId = ws.parse().unwrap();
            let bin = self.bin.iter().map(|(told, _)| told.clone());
            let bin = bin.filter(|told| self.may_write && told.doc.workspace_id == ws);
            let docs = bin.collect();
            return json(200, &DocBinResponse { docs });
        }
        if let ["workspaces", _, listed] = parts[..] {
            let raiders = a_role("Raiders", &[]);
            let roles = built_ins().into_iter().chain([raiders]);
            let roles = roles.chain(self.more_roles.clone()).collect();
            let members = vec![a_member("Tom", yapp_domain::Role::Member, &[])];
            return match listed {
                "roles" => json(200, &ListRolesResponse { roles }),
                _ => json(200, &ListMembersResponse { members }),
            };
        }
        if let ["account", "doc-mentions"] = parts[..] {
            let mentions = self.mentions.clone();
            return json(200, &DocMentionsResponse { mentions });
        }
        let ["docs", id, rest @ ..] = &parts[..] else {
            return refused(404, ErrorCode::NotFound);
        };
        let id: DocId = id.parse().unwrap();
        if rest == ["restore"] {
            let Some(at) = self.bin.iter().position(|(told, _)| told.doc.id == id) else {
                return refused(404, ErrorCode::NotFound);
            };
            if !self.may_write {
                return refused(403, ErrorCode::Forbidden);
            }
            self.take_out(at);
            return (204, String::new());
        }
        let Some(at) = self.docs.iter().position(|d| d[0].summary.id == id) else {
            return refused(404, ErrorCode::NotFound);
        };
        let versions = &self.docs[at];
        match (asked.method.as_str(), rest) {
            ("GET", ["cant-see"]) => {
                self.looked += 1;
                let names = query.strip_prefix("names=").unwrap().split(',');
                let names: Vec<&str> = names.collect();
                let people = self.blind.iter();
                let people = people.filter(|p| names.contains(&p.username.as_str()));
                let people = people.cloned().collect();
                json(200, &CantSeeResponse { people })
            }
            ("GET", []) => json(200, versions.last().unwrap()),
            // As it was before is only for those who may change it.
            ("GET", ["versions", ..]) if !self.may_write => refused(403, ErrorCode::Forbidden),
            ("GET", ["versions"]) => {
                self.versions_asked += 1;
                let versions = versions.iter().rev().map(|d| d.summary.clone()).collect();
                json(
                    200,
                    &DocVersionsResponse {
                        versions,
                        changed_since: self.typing,
                    },
                )
            }
            ("GET", ["versions", n]) => {
                let n: u32 = n.parse().unwrap();
                match versions.iter().find(|d| d.summary.version == n) {
                    Some(version) => json(200, version),
                    None => refused(404, ErrorCode::NotFound),
                }
            }
            ("GET", ["pictures", _]) if self.pictures_broken => refused(500, ErrorCode::Internal),
            ("POST", ["pictures"]) => {
                let (id, width, height) = (PICTURE, 1, 1);
                json(201, &DocPictureDto { id, width, height })
            }
            ("GET", ["access"]) => json(200, &told_access(self.access.as_ref())),
            ("PUT", ["access"]) => {
                let set: SetDocAccessRequest = serde_json::from_str(&asked.body).unwrap();
                for version in &mut self.docs[at] {
                    version.summary.closed = !set.everyone;
                }
                self.access = Some(set);
                json(200, &told_access(self.access.as_ref()))
            }
            ("PUT", ["place"]) => {
                let to: MoveDocRequest = serde_json::from_str(&asked.body).unwrap();
                for version in &mut self.docs[at] {
                    version.summary.parent = to.parent;
                }
                (204, String::new())
            }
            ("PUT", []) => {
                let new: SaveDocRequest = serde_json::from_str(&asked.body).unwrap();
                match new.version == versions.last().unwrap().summary.version {
                    true => json(200, &self.save(at, "You", new.title, new.text)),
                    false => refused(409, ErrorCode::Conflict),
                }
            }
            ("DELETE", []) => {
                let mut going = vec![id];
                while let Some(next) = (self.docs.iter()).map(|d| &d[0].summary).find(|d| {
                    d.parent.is_some_and(|p| going.contains(&p)) && !going.contains(&d.id)
                }) {
                    going.push(next.id);
                }
                if told != going.len() - 1 {
                    return refused(409, ErrorCode::Conflict);
                }
                let goes = |d: &Vec<DocDto>| going.contains(&d[0].summary.id);
                let gone = self.docs.iter().filter(|d| goes(d)).cloned().collect();
                self.docs.retain(|d| !goes(d));
                self.put_in(id, gone);
                (204, String::new())
            }
            (method, ["comments", rest @ ..]) => self.answer_comments(method, rest, &asked.body),
            _ => refused(404, ErrorCode::NotFound),
        }
    }

    fn answer_comments(&mut self, method: &str, rest: &[&str], body: &str) -> (u16, String) {
        match (method, rest) {
            ("GET", []) => {
                let threads = self.threads.clone();
                json(200, &DocCommentsResponse { number: 0, threads })
            }
            ("POST", []) => {
                let new: NewDocCommentRequest = serde_json::from_str(body).unwrap();
                let comment = DocCommentDto {
                    id: new.id,
                    author: self.you.clone(),
                    text: new.text.clone(),
                    at: OffsetDateTime::now_utc(),
                    may_delete: true,
                };
                let is_there = |t: &DocThreadDto| t.comments.iter().any(|c| c.id == new.id);
                if self.threads.iter().any(is_there) {
                } else if let Some(id) = new.thread {
                    let mut threads = self.threads.iter_mut();
                    let thread = threads.find(|t| t.id == id).unwrap();
                    thread.comments.push(comment);
                } else {
                    let text = self.docs[0].last().unwrap().text.chars();
                    let words = new.about.map(|at| text.skip(at.from).take(at.to - at.from));
                    self.threads.push(DocThreadDto {
                        id: new.id,
                        at: new.about.map(|at| DocSelection {
                            from: at.from,
                            to: at.to,
                        }),
                        words: words.map_or(String::new(), Iterator::collect),
                        done_at: None,
                        done_by: None,
                        comments: vec![comment],
                    });
                }
                let cant_see = match new.text.contains("@jonas") {
                    true => vec![person("Jonas")],
                    false => Vec::new(),
                };
                json(201, &NewDocCommentResponse { cant_see })
            }
            ("PUT", [thread, "done"]) => {
                let asked: DocThreadDoneRequest = serde_json::from_str(body).unwrap();
                let mut threads = self.threads.iter_mut();
                let thread = threads.find(|t| t.id.to_string() == *thread).unwrap();
                thread.done_at = asked.done.then(OffsetDateTime::now_utc);
                thread.done_by = self.you.clone().filter(|_| asked.done);
                (204, String::new())
            }
            ("DELETE", [comment]) => {
                self.threads.retain(|t| t.id.to_string() != *comment);
                for thread in &mut self.threads {
                    thread.comments.retain(|c| c.id.to_string() != *comment);
                }
                (204, String::new())
            }
            _ => refused(404, ErrorCode::NotFound),
        }
    }
}

struct Fx<'a> {
    o: Opened<'a>,
    kept: Arc<Mutex<Kept>>,
    /// Gamers.
    ws: WorkspaceId,
}

const RULES: &str =
    "# Be kind\n\n- [x] Read this\n- [ ] Say hi\n\nMore on [our site](https://a.example).";

/// Longer than the app waits for more of others' changes to a list.
const A_MOMENT: Duration = Duration::from_secs(2);

/// Someone in Work and Gamers, which has the doc House rules; they may write docs or not.
fn gamers(cx: &mut TestAppContext, may_write: bool) -> Fx<'_> {
    let kept = Arc::<Mutex<Kept>>::default();
    let at = kept.clone();
    let served = client_served(move |asked| {
        let mut kept = at.lock().unwrap();
        let mut answer = kept.answer(&asked);
        if kept.lost && asked.method != "GET" {
            answer = refused(500, ErrorCode::Internal);
        }
        let is_list = asked.method == "GET" && asked.path.ends_with("/docs");
        kept.lists_asked += usize::from(is_list);
        let is_search = asked.path.contains("/docs/search");
        let slow = match is_list {
            true => kept.slow_lists.as_ref(),
            false if is_search => kept.slow_searches.as_ref(),
            false if asked.method == "GET" => kept.slow_pages.as_ref(),
            false => kept.slow.as_ref(),
        };
        let slow = slow.map(|slow| slow.subscribe());
        async move {
            if let Some(mut slow) = slow {
                // Until it's taken away.
                let _ = slow.changed().await;
            }
            answer
        }
    });
    let (o, list) = Opened::with(cx, served, |_| {
        two_workspaces(|ws| channel(ws, "plans", ChannelKind::Public))
    });
    let ws = list.workspaces[1].id;
    kept.lock().unwrap().may_write = may_write;
    kept.lock().unwrap().add(ws, "House rules", RULES);
    let mut f = Fx { o, kept, ws };
    f.shell(|s, _, cx| {
        s.client.pretend_docs(true);
        s.client.pretend_doc_pictures();
        cx.notify();
    });
    f
}

impl Fx<'_> {
    fn shell<R>(
        &mut self,
        f: impl FnOnce(&mut Shell, &mut gpui::Window, &mut gpui::Context<Shell>) -> R,
    ) -> R {
        let shell = self.o.shell.clone();
        let done = (self.o.cx).update(|window, cx| shell.update(cx, |s, cx| f(s, window, cx)));
        self.o.cx.run_until_parked();
        done
    }

    /// The server says that others changed the list of Gamers, and it's asked for.
    fn others_changed_the_list(&mut self) {
        let ws = self.ws;
        self.shell(|s, _, cx| s.doc_list_changed(ws, cx));
        self.o.cx.executor().advance_clock(A_MOMENT);
        self.o.cx.run_until_parked();
    }

    fn has(&mut self, role: &str, label: &str) -> bool {
        a11y_tree::tree(self.o.cx).has(role, label)
    }

    /// Whether the question on show says `words` under its title.
    fn warns(&mut self, words: &str) -> bool {
        let tree = a11y_tree::tree(self.o.cx);
        let under = tree.one("AlertDialog").description.as_deref();
        under.is_some_and(|d| d.contains(words))
    }

    /// Wait until it's there.
    fn sees(&mut self, role: &str, label: &str) {
        let came = run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            a11y_tree::tree(cx).has(role, label)
        });
        assert!(came, "no {role} {label:?}: {:#?}", self.named());
    }

    /// Wait until it isn't there any more.
    fn gone(&mut self, role: &str, label: &str) {
        let went = run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            !a11y_tree::tree(cx).has(role, label)
        });
        assert!(went, "still {role} {label:?}");
    }

    fn named(&mut self) -> Vec<String> {
        let nodes = a11y_tree::tree(self.o.cx).nodes.into_iter();
        nodes
            .filter_map(|n| Some(format!("{} {}", n.role, n.label?)))
            .collect()
    }

    fn click(&mut self, what: &'static str) {
        let at = self.o.cx.debug_bounds(what).expect(what);
        self.o.cx.simulate_click(at.center(), Modifiers::none());
        self.o.cx.run_until_parked();
    }

    fn keys(&mut self, keys: &str) {
        self.o.cx.simulate_keystrokes(keys);
        self.o.cx.run_until_parked();
    }

    fn types(&mut self, words: &str) {
        self.o.cx.simulate_input(words);
        self.o.cx.run_until_parked();
    }

    fn texts(&self) -> Vec<String> {
        let kept = self.kept.lock().unwrap();
        kept.texts().into_iter().map(str::to_owned).collect()
    }

    /// Someone else saves House rules.
    fn meanwhile(&mut self, text: &str) {
        let mut kept = self.kept.lock().unwrap();
        kept.save(0, "Tom", "House rules".into(), text.into());
    }

    fn copied(&mut self) -> Option<String> {
        (self.o.cx).update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()))
    }

    /// The Docs page, once House rules is listed.
    fn at_docs(&mut self) {
        self.click("open-docs");
        self.sees("TreeItem", "House rules. Ada, just now");
    }

    /// A new "Page" or "Folder", from the New button.
    fn makes(&mut self, what: &str) {
        self.click("docs-new");
        self.click(match what {
            "Folder" => "menu: Folder",
            _ => "menu: Page",
        });
    }

    /// House rules, open.
    fn at_rules(&mut self) {
        self.at_docs();
        self.click("doc-House rules");
        self.sees("Heading", "Be kind");
    }
}

#[gpui::test]
fn docs_are_in_the_sidebar_only_on_a_server_that_has_them(cx: &mut TestAppContext) {
    let all = vec![crate::shell_fixture::workspace(
        "Home",
        yapp_domain::Role::Member,
        &["general"],
    )];
    let mut o = crate::shell_fixture::open(cx, all, vec![]);
    assert!(!a11y_tree::tree(o.cx).has("Button", "Docs"));
    o.shell(|s, window, cx| s.open_docs(window, cx));
    assert!(!o.shell(|s, _, _| s.page_open()));
    o.shell(|s, _, cx| {
        s.client.pretend_docs(true);
        cx.notify();
    });
    assert!(a11y_tree::tree(o.cx).has("Button", "Docs"));
}

#[gpui::test]
fn a_doc_is_opened_read_and_left_with_the_keys(cx: &mut TestAppContext) {
    let mut f = gamers(cx, false);
    let ws = f.ws;
    f.kept.lock().unwrap().add(ws, "Join", "`mc.example:25565`");
    f.at_docs();
    assert!(f.has("Group", "Gamers") && !f.has("Group", "Work"));
    f.keys("down enter");
    f.sees("Paragraph", "mc.example:25565");
    f.keys("escape up enter");
    f.sees("Heading", "Be kind");
    assert!(f.has("ListItem", "Done: Read this"));
    assert!(f.has("ListItem", "Not done: Say hi"));
    f.keys("escape");
    assert!(f.has("Heading", "Docs"), "{:#?}", f.named());
}

/// The list has Enter for the doc its keys are at, and a button inside the list has its own.
#[gpui::test]
fn enter_on_a_button_over_the_list_presses_it(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_docs();
    let at_it = (0..80).any(|_| {
        f.keys("tab");
        let tree = crate::a11y_tree::tree(f.o.cx);
        let mut on = (tree.nodes.iter()).filter(|n| Some(&n.key) == tree.focus.as_ref());
        on.any(|n| n.label.as_deref() == Some("New in Gamers"))
    });
    assert!(at_it, "Tab never gets to it");
    f.keys("enter");
    let keystroke = gpui::Keystroke::parse("enter").unwrap();
    f.o.cx.simulate_event(gpui::KeyUpEvent { keystroke });
    f.o.cx.run_until_parked();
    assert!(f.has("MenuItem", "Page"), "{:#?}", f.named());
}

#[gpui::test]
fn a_member_only_reads(cx: &mut TestAppContext) {
    let mut f = gamers(cx, false);
    f.meanwhile("new");
    f.click("open-docs");
    f.sees("TreeItem", "House rules. Tom, just now");
    assert!(!f.has("Button", "New in Gamers"));
    f.click("doc-House rules");
    f.sees("Paragraph", "new");
    assert!(!f.has("Button", "Edit") && !f.has("Button", "Delete the page"));
    assert!(!f.has("Button", "History"), "old versions aren't theirs");
    f.click("docs-copy");
    assert_eq!(f.copied().as_deref(), Some("new"));
}

#[gpui::test]
fn in_the_narrowest_window_every_button_is_inside_it(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    let wide = gpui::px(crate::NARROWEST_WINDOW);
    (f.o.cx).simulate_resize(gpui::size(wide, gpui::px(400.0)));
    f.o.lay_sidebar_over();
    f.at_rules();
    for button in ["docs-copy", "docs-history", "docs-edit", "docs-delete"] {
        let at = f.o.cx.debug_bounds(button).expect(button);
        assert!(at.right() <= wide, "{button} ends at {:?}", at.right());
    }
    assert!(f.has("Button", "History") && f.has("Button", "Edit"));
    f.click("docs-edit");
    for button in ["doc-add-picture", "doc-preview", "doc-leave", "doc-save"] {
        let at = f.o.cx.debug_bounds(button).expect(button);
        assert!(at.right() <= wide, "{button} ends at {:?}", at.right());
    }
    f.click("doc-leave");
    f.click("docs-history");
    f.sees("Heading", "History of House rules");
}

#[gpui::test]
fn a_version_names_those_who_wrote_it(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_rules();
    {
        let mut kept = f.kept.lock().unwrap();
        let rules = kept
            .docs
            .iter_mut()
            .flatten()
            .find(|d| d.summary.title == "House rules");
        let about = &mut rules.unwrap().summary;
        about.authors = ["Ada", "Tom", "Mo"].map(person).to_vec();
        about.more_authors = 2;
    }
    f.click("docs-history");
    f.sees_version(1, "Ada, Tom, Mo and 2 more, Today, ");
}

#[gpui::test]
fn the_newest_version_can_be_restored_while_more_is_typed(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.kept.lock().unwrap().typing = true;
    f.at_rules();
    f.click("docs-history");
    f.sees_version(1, "Ada, ");
    assert!(!f.has("Button", "Restore"), "what's written now is shown");
    f.click("doc-version-1");
    f.sees("Button", "Restore");
}

#[gpui::test]
fn a_new_doc_is_written_previewed_and_saved(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_docs();
    f.makes("Page");
    assert!(f.has("Heading", "New page in Gamers"));
    f.types("Game night");
    f.keys("enter");
    f.types("# Friday");
    f.keys("enter");
    f.types("- snacks");
    f.click("doc-preview");
    assert!(f.has("Heading", "Friday") && f.has("ListItem", "snacks"));
    f.click("doc-preview");
    f.types("!");
    f.keys("cmd-s");
    f.sees("Button", "History");
    assert!(f.has("Heading", "Friday"));
    assert_eq!(f.texts(), [RULES, "# Friday\n- snacks!"]);
    f.keys("escape");
    f.sees("TreeItem", "Game night. Ada, just now");
}

#[gpui::test]
fn a_doc_without_a_title_isnt_saved_and_says_why(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_docs();
    f.makes("Page");
    f.keys("enter");
    f.types("words");
    f.click("doc-save");
    let alert = a11y_tree::tree(f.o.cx).one("Alert").label.clone();
    assert!(alert.is_some_and(|why| why.contains("title")));
    assert_eq!(f.texts(), [RULES]);
}

#[gpui::test]
fn what_you_wrote_stays_when_someone_saved_first(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_rules();
    f.click("docs-edit");
    f.types(" Mine.");
    f.meanwhile("# Theirs");
    f.click("doc-save");
    f.sees("Button", "Show theirs");
    assert_eq!(f.texts(), ["# Theirs"], "not saved over");
    assert!(f.o.says("Tom saved this doc while you were writing"));
    f.click("doc-theirs");
    assert!(f.has("Heading", "Theirs"));
    f.keys("cmd-s");
    f.sees("Button", "History");
    assert_eq!(f.texts(), [format!("{RULES} Mine.")]);
    f.click("docs-history");
    f.sees_version(2, "Tom, ");
}

#[gpui::test]
fn an_older_version_is_put_back_on_top(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.meanwhile("oops");
    f.click("open-docs");
    f.sees("TreeItem", "House rules. Tom, just now");
    f.click("doc-House rules");
    f.sees("Paragraph", "oops");
    f.click("docs-history");
    f.sees_version(2, "Tom, ");
    assert!(!f.has("Button", "Restore"), "it's what the page says");
    f.keys("down enter");
    f.sees("Heading", "Be kind");
    assert!(f.has("Button", "Restore"));
    f.click("docs-restore");
    f.sees("Button", "Edit");
    assert_eq!(f.texts(), [RULES]);
    assert_eq!(f.kept.lock().unwrap().docs[0].len(), 3, "oops is kept too");
}

#[gpui::test]
fn deleting_asks_first(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_rules();
    f.click("docs-delete");
    assert!(f.o.says("Delete House rules?"));
    f.keys("escape");
    assert_eq!(f.texts().len(), 1);
    f.click("docs-delete");
    f.keys("enter");
    f.sees("Heading", "Docs");
    assert!(f.texts().is_empty());
    f.gone("TreeItem", "House rules. Ada, just now");
    // It can be undone.
    f.keys("cmd-z");
    f.is_told("It’s back.");
    f.sees("TreeItem", "House rules. Ada, just now");
    assert_eq!(f.texts(), [RULES]);
}

#[gpui::test]
fn whats_unsaved_is_asked_about_and_waits_while_youre_elsewhere(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_rules();
    f.click("docs-edit");
    f.click("doc-leave");
    assert!(
        f.has("Button", "Edit"),
        "nothing to lose, so it doesn't ask"
    );
    f.click("docs-edit");
    f.types(" Mine.");
    f.click("row-plans");
    assert!(!f.shell(|s, _, _| s.page_open()));
    f.click("open-docs");
    assert!(f.has("Heading", "Edit House rules"), "{:#?}", f.named());
    f.types(" Still.");
    f.keys("escape");
    assert!(f.o.says("Discard what you wrote?"));
    f.keys("enter");
    assert!(f.has("Heading", "Edit House rules"), "Enter keeps it");
    f.click("doc-save");
    f.sees("Button", "History");
    assert_eq!(f.texts(), [format!("{RULES} Mine. Still.")]);
}

#[gpui::test]
fn a_link_says_where_it_goes_before_it_opens(cx: &mut TestAppContext) {
    let mut f = gamers(cx, false);
    f.at_rules();
    let page = f.shell(|s, _, _| s.docs_page().cloned().unwrap());
    let link = super::page::DocsAsk::OpenLink("our site".into(), "https://a.example".into());
    f.o.cx
        .update(|_, cx| page.update(cx, |_, cx| cx.emit(link)));
    f.o.cx.run_until_parked();
    assert!(f.o.says("Open a link to a.example?"));
    assert_eq!(f.o.cx.opened_url(), None);
}

#[gpui::test]
fn a_server_that_doesnt_answer_is_tried_again(cx: &mut TestAppContext) {
    let mut f = gamers(cx, false);
    f.kept.lock().unwrap().broken = true;
    f.click("open-docs");
    // Each workspace has one of its own until the last has failed too.
    let all_failed = run_jobs_until(&f.o.rt, f.o.cx, |cx| {
        cx.debug_bounds("docs-retry-all").is_some()
    });
    assert!(all_failed, "{:#?}", f.named());
    f.kept.lock().unwrap().broken = false;
    f.click("docs-retry-all");
    f.sees("TreeItem", "House rules. Ada, just now");
}

/// Gamers also has the folder Raids with the page Bosses in it, which holds The first.
fn with_raids(cx: &mut TestAppContext, may_write: bool) -> Fx<'_> {
    let f = gamers(cx, may_write);
    let mut kept = f.kept.lock().unwrap();
    let raids = kept.add_in(f.ws, None, DocKind::Folder, "Raids", "");
    let raids = Some(raids.summary.id);
    let bosses = kept.add_in(f.ws, raids, DocKind::Page, "Bosses", "All of them");
    let bosses = Some(bosses.summary.id);
    kept.add_in(f.ws, bosses, DocKind::Page, "The first", "It bites");
    drop(kept);
    f
}

impl Fx<'_> {
    /// The rows of the list, as a screen reader is told them.
    fn rows(&mut self) -> Vec<String> {
        let nodes = a11y_tree::tree(self.o.cx).nodes.into_iter();
        let rows = nodes
            .filter(|n| n.role == "TreeItem")
            .filter_map(|n| n.label);
        let mut rows: Vec<String> = rows.collect();
        rows.sort();
        rows
    }
}

const CLOSED: [&str; 2] = ["House rules. Ada, just now", "Raids. Folder, 1 inside"];

#[gpui::test]
fn the_tree_opens_and_closes_with_the_keys(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.at_docs();
    assert!(a11y_tree::tree(f.o.cx).with_role("Tree").len() == 1);
    assert_eq!(f.rows(), CLOSED);
    f.keys("down right");
    assert_eq!(f.rows()[0], "Bosses. Ada, just now, 1 inside");
    // Once open, → goes in; ← goes out, and then closes.
    f.keys("right right right");
    assert_eq!(f.rows().len(), 4);
    f.keys("enter");
    f.sees("Paragraph", "It bites");
    f.keys("escape left");
    assert_eq!(f.rows().len(), 4, "only gone out to Bosses");
    f.keys("left");
    assert_eq!(f.rows().len(), 3);
    f.keys("left left");
    assert_eq!(f.rows(), CLOSED);
    // Enter does it too, for a folder: there's nothing to read.
    f.keys("enter");
    assert_eq!(f.rows().len(), 3);
}

#[gpui::test]
fn something_new_is_made_inside_from_the_menu(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.keys("down shift-f10");
    assert!(f.has("MenuItem", "New page inside"), "{:#?}", f.named());
    f.keys("down down enter");
    assert!(f.has("Heading", "New page in Raids"));
    f.types("Loot");
    f.click("doc-save");
    f.sees("Link", "Raids");
    f.keys("escape");
    f.sees("TreeItem", "Loot. Ada, just now");
    let made = f.kept.lock().unwrap().docs.last().unwrap()[0]
        .summary
        .clone();
    let raids = f.kept.lock().unwrap().docs[1][0].summary.id;
    assert_eq!(made.parent, Some(raids));
}

#[gpui::test]
fn a_folder_gets_a_name_and_another_one(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_docs();
    f.makes("Folder");
    assert!(f.has("Dialog", "New folder in Gamers"));
    f.types("Raids");
    f.keys("enter");
    f.sees("TreeItem", "Raids. Folder, Empty");
    f.keys("shift-f10");
    f.keys("down down down down enter");
    assert!(f.has("Dialog", "Rename the folder"), "{:#?}", f.named());
    f.types("!");
    f.keys("enter");
    f.sees("TreeItem", "Raids!. Folder, Empty");
}

#[gpui::test]
fn deleting_says_how_many_go_with_it(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.keys("down shift-f10 up enter");
    assert!(f.warns("this folder and the 2 docs in it"));
    // Someone puts another in it before the answer: nothing goes, and it says why.
    let (ws, raids) = (f.ws, f.kept.lock().unwrap().docs[1][0].summary.id);
    let mut kept = f.kept.lock().unwrap();
    kept.add_in(ws, Some(raids), DocKind::Page, "Loot", "");
    drop(kept);
    f.keys("enter");
    f.sees("TreeItem", "Raids. Folder, 2 inside");
    assert_eq!(a11y_tree::tree(f.o.cx).with_role("Alert").len(), 1);
    assert_eq!(f.texts().len(), 5);
    f.keys("shift-f10 up enter");
    assert!(f.warns("this folder and the 3 docs in it"));
    f.keys("enter");
    let gone = run_jobs_until(&f.o.rt, f.o.cx, |cx| {
        a11y_tree::tree(cx).with_role("TreeItem").len() == 1
    });
    assert!(gone, "{:#?}", f.named());
    assert_eq!(f.texts(), [RULES]);
}

#[gpui::test]
fn a_member_has_no_menu_and_an_older_server_no_folders(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.at_docs();
    assert!(!f.has("Button", "Menu for Raids"));
    f.keys("shift-f10");
    assert!(a11y_tree::tree(f.o.cx).with_role("Menu").is_empty());
    f.kept.lock().unwrap().may_write = true;
    f.shell(|s, window, cx| {
        s.client.pretend_docs(false);
        s.open_docs(window, cx)
    });
    f.sees("Button", "Menu for House rules");
    f.click("docs-new");
    assert!(f.has("MenuItem", "Page") && !f.has("MenuItem", "Folder"));
    f.keys("escape");
    f.keys("shift-f10");
    assert!(f.has("MenuItem", "Rename") && !f.has("MenuItem", "New page inside"));
}

#[gpui::test]
fn the_deepest_row_fits_the_narrowest_window(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    let mut parent = None;
    for n in 1..=yapp_domain::MAX_DOC_DEPTH {
        let mut kept = f.kept.lock().unwrap();
        let made = kept.add_in(f.ws, parent, DocKind::Page, &format!("Level {n}"), "");
        parent = Some(made.summary.id);
    }
    let wide = gpui::px(crate::NARROWEST_WINDOW);
    (f.o.cx).simulate_resize(gpui::size(wide, gpui::px(600.0)));
    f.o.lay_sidebar_over();
    f.at_docs();
    f.keys("down right right right right right right right right right right");
    let last = f.o.cx.debug_bounds("doc-Level 6").expect("shown");
    assert!(last.right() <= wide, "{last:?}");
    let more = f.o.cx.debug_bounds("doc-more-Level 6").expect("shown");
    assert!(more.right() <= last.right() && more.left() > last.left() + gpui::px(100.0));
}

#[gpui::test]
fn a_page_is_moved_to_a_place_found_by_typing(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.keys("shift-f10");
    f.click("menu: Move…");
    assert!(f.has("Dialog", "Move House rules to"), "{:#?}", f.named());
    assert!(!f.has("ListItem", "The top of Gamers"), "it's there");
    assert!(f.has("ListItem", "The first, in Raids › Bosses"));
    f.types("raids bos");
    f.keys("down enter");
    f.sees("TreeItem", "The first. Ada, just now, 1 inside");
    let kept = f.kept.lock().unwrap();
    assert_eq!(
        kept.docs[0][0].summary.parent,
        Some(kept.docs[3][0].summary.id)
    );
}

#[gpui::test]
fn a_page_is_closed_to_all_but_a_role_and_someone_added(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.shell(|s, _, _| {
        let ws = s.workspaces[1].id;
        let me = yapp_domain::Standing::built_in(yapp_domain::Role::Owner);
        s.client.pretend_all_to_run(ws, me)
    });
    f.at_docs();
    f.keys("down right down shift-f10 up up enter");
    assert!(
        f.has("Dialog", "Who can see and change Bosses"),
        "{:#?}",
        f.named()
    );
    f.sees("RadioButton", "Everyone who sees Raids");
    assert!(f.has("RadioButton", "As what it’s in"));
    assert!(
        !f.has("CheckBox", "Raiders"),
        "only once it isn't for everyone"
    );
    f.click("doc-access-see-some");
    f.click("doc-access-see-Raiders");
    f.click("doc-access-change-everyone");
    f.click("doc-access-save");
    f.sees(
        "TreeItem",
        "Bosses. Ada, just now, 1 inside, only for Raiders",
    );
    let kept = f.kept.lock().unwrap();
    let set = kept.access.as_ref().unwrap();
    assert!(!set.everyone && set.roles.len() == 1 && set.from == 1);
    assert_eq!(set.changers, DocChangers::Everyone);
}

#[gpui::test]
fn who_sees_a_doc_is_offered_only_to_those_who_may_set_it(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_rules();
    assert!(f.has("Button", "Who can see and change it"));
    f.shell(|s, _, cx| {
        s.client.pretend_docs(false);
        cx.notify();
    });
    f.keys("escape");
    f.click("doc-House rules");
    f.sees("Heading", "Be kind");
    assert!(
        !f.has("Button", "Who can see and change it"),
        "an older server"
    );
}

#[gpui::test]
fn a_wide_table_moves_sideways_by_itself(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    let names: Vec<String> = (0..12).map(|i| format!("Raid number {i}")).collect();
    let text = format!("|{}|\n{}|\n|Zul|", names.join("|"), "|--".repeat(12));
    let ws = f.ws;
    f.kept.lock().unwrap().add(ws, "Tries", &text);
    f.at_docs();
    f.click("doc-Tries");
    f.sees("ColumnHeader", "Raid number 0");
    assert!(f.has("Cell", "Raid number 0: Zul"));
    let table = f.o.cx.debug_bounds("doc-table-0").unwrap();
    let window = f.o.cx.update(|window, _| window.viewport_size());
    assert!(table.right() < window.width, "{table:?} in {window:?}");
    // Tab goes round until it's at the table.
    let first = |f: &mut Fx<'_>| f.o.cx.debug_bounds("doc-cell-0-0").unwrap();
    let before = first(&mut f);
    let moved = (0..60).any(|_| {
        f.keys("tab right");
        first(&mut f).left() < before.left()
    });
    assert!(moved, "no key moved the table");
    f.keys("left");
    assert_eq!(first(&mut f), before);
}

#[gpui::test]
fn a_table_shows_in_the_preview_before_its_saved(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_docs();
    f.makes("Page");
    f.keys("tab");
    f.types("| Boss | Tries |\n|:--|--:|\n| Zul | 12 |");
    f.click("doc-preview");
    f.sees("ColumnHeader", "Tries");
    assert!(f.has("Cell", "Tries: 12"), "{:#?}", f.named());
}

/// What a program puts on the test's clipboard when a picture is copied, with `words` beside it.
fn copied_picture(f: &mut Fx<'_>, words: Option<&str>) {
    use yapp_picture_notes::{Kind, samples::plain};
    let png = gpui::Image::from_bytes(gpui::ImageFormat::Png, plain(Kind::Png).to_vec());
    let mut item = gpui::ClipboardItem::new_image(&png);
    if let Some(words) = words {
        item.entries
            .extend(gpui::ClipboardItem::new_string(words.into()).entries);
    }
    f.o.cx.write_to_clipboard(item);
}

#[gpui::test]
fn a_pasted_picture_stands_on_a_line_of_its_own_to_say_what_it_shows(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_rules();
    f.click("docs-edit");
    copied_picture(&mut f, None);
    f.keys("cmd-v");
    f.sees("Button", "Save");
    f.types("The way in");
    f.click("doc-preview");
    // This server has forgotten it, so its place says so.
    f.sees("Image", "Not in this page any more: The way in");
    f.click("doc-save");
    f.sees("Button", "Edit");
    f.sees("Image", "Not in this page any more: The way in");
    let line = format!("![The way in]({})", picture_address(PICTURE));
    let kept = f.kept.lock().unwrap();
    assert_eq!(kept.texts()[0], format!("{RULES}\n{line}"));
}

#[gpui::test]
fn a_chosen_picture_is_named_after_its_file_until_you_say_more(cx: &mut TestAppContext) {
    use yapp_picture_notes::{Kind, samples::plain};
    let mut f = gamers(cx, true);
    let dir = tempfile::tempdir().unwrap();
    let chosen = dir.path().join("cave_map.png");
    std::fs::write(&chosen, plain(Kind::Png)).unwrap();
    f.at_rules();
    f.click("docs-edit");
    // From the title: what's typed next still says what the picture shows.
    f.keys("shift-tab");
    f.click("doc-add-picture");
    f.o.cx.simulate_path_prompt_response(|_| Some(vec![chosen]));
    f.sees("Button", "Save");
    f.types(", level 2");
    f.click("doc-save");
    f.sees("Button", "Edit");
    f.sees("Image", "Not in this page any more: cave map, level 2");
}

#[gpui::test]
fn words_copied_with_a_picture_of_them_are_pasted_as_words(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_docs();
    f.makes("Page");
    f.keys("tab");
    copied_picture(&mut f, Some("Boss\r\nZul"));
    f.keys("cmd-v");
    f.click("doc-preview");
    f.sees("Paragraph", "Boss\nZul");
}

#[gpui::test]
fn a_new_doc_is_saved_before_it_has_pictures(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_docs();
    f.makes("Page");
    f.click("doc-add-picture");
    assert!(!f.o.cx.did_prompt_for_paths());
    let says = "Save it once first. Then it can have pictures.";
    let named = f.named();
    assert!(named.iter().any(|n| n.contains(says)), "{named:#?}");
}

#[gpui::test]
fn a_picture_that_couldnt_be_loaded_is_tried_again(cx: &mut TestAppContext) {
    let mut f = gamers(cx, false);
    f.meanwhile(&format!(
        "Look\n![The way in]({})",
        picture_address(PICTURE)
    ));
    f.kept.lock().unwrap().pictures_broken = true;
    f.click("open-docs");
    f.sees("TreeItem", "House rules. Tom, just now");
    f.click("doc-House rules");
    f.sees("Image", "Couldn’t load: The way in");
    f.kept.lock().unwrap().pictures_broken = false;
    f.click("doc-picture-retry-1");
    f.sees("Image", "Not in this page any more: The way in");
}

#[gpui::test]
fn quitting_and_signing_out_ask_before_whats_written_is_lost(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_docs();
    f.makes("Page");
    let quit = std::rc::Rc::new(std::cell::Cell::new(0));
    let try_to = |f: &mut Fx<'_>| {
        let quit = quit.clone();
        f.shell(|s, window, cx| {
            s.before_quitting(window, cx, move |_, _| quit.set(quit.get() + 1))
        });
    };
    try_to(&mut f);
    assert_eq!(quit.get(), 1, "nothing is written yet");
    f.types("Raids");
    // Also while something else is shown, where nobody sees it.
    f.click("row-plans");
    try_to(&mut f);
    assert!(f.warns("It isn't saved yet"));
    f.keys("escape");
    assert_eq!(quit.get(), 1);
    f.shell(|s, window, cx| s.ask_to_sign_out(window, cx));
    assert!(f.warns("What you wrote last in Docs isn't saved"));
    f.keys("escape");
    try_to(&mut f);
    f.keys("enter");
    assert_eq!(quit.get(), 2);
}

#[gpui::test]
fn where_everyone_writes_only_your_own_pages_are_yours_to_delete(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    {
        let mut kept = f.kept.lock().unwrap();
        kept.only_writes = true;
        let folder = kept.add_in(f.ws, None, DocKind::Folder, "Mine", "");
        kept.add_in(f.ws, Some(folder.summary.id), DocKind::Page, "Theirs", "");
        for (doc, may) in [(0, false), (1, true), (2, false)] {
            kept.docs[doc][0].summary.may_delete = Some(may);
        }
    }
    f.at_docs();
    f.keys("shift-f10");
    assert!(f.has("Menu", "House rules"), "{:#?}", f.named());
    assert!(f.has("MenuItem", "Rename") && f.has("MenuItem", "Move…"));
    assert!(!f.has("MenuItem", "Delete"));
    assert!(!f.has("MenuItem", "Who can see and change it…"));
    // Nor with somebody else's page in it.
    f.keys("escape down shift-f10");
    assert!(f.has("Menu", "Mine"), "{:#?}", f.named());
    assert!(!f.has("MenuItem", "Delete"));
    f.keys("escape");
    f.kept.lock().unwrap().docs[2][0].summary.may_delete = Some(true);
    f.shell(|s, window, cx| s.open_docs(window, cx));
    f.o.cx.run_until_parked();
    f.sees("TreeItem", "Mine. Folder, 1 inside");
    f.keys("shift-f10");
    f.sees("MenuItem", "Delete");
}

#[gpui::test]
fn who_only_writes_is_offered_no_place_that_opens_or_hides_a_page(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    {
        let mut kept = f.kept.lock().unwrap();
        kept.only_writes = true;
        // House rules is 0.
        for name in ["Closed", "Open"] {
            kept.add_in(f.ws, None, DocKind::Folder, name, "");
        }
        let closed = kept.docs[1][0].summary.id;
        kept.add_in(f.ws, Some(closed), DocKind::Page, "Secret", "");
        kept.docs[1][0].summary.closed = true;
        for versions in &mut kept.docs {
            versions[0].summary.may_delete = Some(false);
        }
    }
    let offered = |f: &mut Fx<'_>, doc: &str, to_move: &str| {
        f.keys("shift-f10");
        assert!(f.has("Menu", doc), "{:#?}", f.named());
        f.keys(to_move);
        assert!(
            f.has("Dialog", &format!("Move {doc} to")),
            "{:#?}",
            f.named()
        );
        let tree = a11y_tree::tree(f.o.cx);
        let places = tree.children_of(tree.labelled("Where it can go"));
        let places = places.into_iter().filter(|n| n.role == "ListItem");
        places.filter_map(|n| n.label.clone()).collect::<Vec<_>>()
    };
    f.at_docs();
    assert_eq!(offered(&mut f, "House rules", "up enter"), ["Open"]);
    // Into Closed.
    f.keys("escape down right right");
    assert!(offered(&mut f, "Secret", "up enter").is_empty());
    // Their own they may close off.
    f.keys("escape");
    f.kept.lock().unwrap().docs[0][0].summary.may_delete = Some(true);
    f.shell(|s, window, cx| s.open_docs(window, cx));
    f.o.cx.run_until_parked();
    // Once that's here.
    f.keys("up up shift-f10");
    f.sees("MenuItem", "Delete");
    f.keys("escape");
    assert_eq!(
        offered(&mut f, "House rules", "up up enter"),
        ["Closed", "Secret, in Closed", "Open"]
    );
}

#[gpui::test]
fn moving_to_the_top_says_that_everyone_can_change_it_there(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.keys("down right right shift-f10");
    assert!(f.has("Menu", "Bosses"), "{:#?}", f.named());
    f.keys("up up up enter");
    let says = |f: &mut Fx<'_>| {
        let tree = a11y_tree::tree(f.o.cx);
        tree.one("Dialog").description.clone().unwrap_or_default()
    };
    let top = "What’s inside goes along. Everyone in Gamers sees it there and can change it, \
               unless its own access says otherwise.";
    assert_eq!(says(&mut f), top);
    // Elsewhere it goes by the place.
    f.keys("down");
    let place = "What’s inside goes along. Whoever sees the new place sees it there, and whoever \
                 changes that can change it, unless its own access says otherwise.";
    assert_eq!(says(&mut f), place);
}

#[gpui::test]
fn at_the_top_everyone_changes_a_page_unless_its_said(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.shell(|s, _, _| {
        let ws = s.workspaces[1].id;
        let me = yapp_domain::Standing::built_in(yapp_domain::Role::Owner);
        s.client.pretend_all_to_run(ws, me)
    });
    f.at_docs();
    f.keys("shift-f10 up up enter");
    f.sees("RadioButton", "All who see it");
    assert!(!f.has("RadioButton", "As what it’s in"));
    f.click("doc-access-change-managers");
    f.click("doc-access-save");
    let kept = f.kept.clone();
    let set = run_jobs_until(&f.o.rt, f.o.cx, |_| kept.lock().unwrap().access.is_some());
    assert!(set, "{:#?}", f.named());
    let changers = kept.lock().unwrap().access.as_ref().unwrap().changers;
    assert_eq!(changers, DocChangers::Managers);
}

impl Fx<'_> {
    /// Everything that can be pressed in the window now, which shows `what`, is reached by key.
    fn can_be_walked(&mut self, what: &str) {
        self.o.cx.update(|window, _| window.activate_window());
        self.o.cx.run_until_parked();
        let wrong = crate::reach_tests::pages::wrongs(self.o.cx);
        assert!(wrong.is_empty(), "{what}: {wrong:#?}");
    }
}

#[gpui::test]
fn docs_and_a_page_can_be_walked(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.can_be_walked("the list");
    f.click("doc-House rules");
    f.sees("Heading", "Be kind");
    f.can_be_walked("a page");
}

#[gpui::test]
fn a_page_you_write_can_be_walked(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_docs();
    f.makes("Page");
    f.can_be_walked("a new page");
}
