//! Docs through the whole app, against a server on this computer that keeps them as ours
//! does.
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use gpui::{Modifiers, TestAppContext};
use serde::Serialize;
use time::OffsetDateTime;
use yapp_domain::{ChannelKind, DocId, DocKind, DocPictureId, WorkspaceId};
use yapp_protocol::docs::{
    DocDto, DocPictureDto, DocSummaryDto, DocVersionsResponse, DocsResponse, NewDocRequest,
    SaveDocRequest, picture_address,
};
use yapp_protocol::http::{ErrorBody, ErrorCode, ErrorDetail};

use crate::a11y_tree;
use crate::form::testing::{Asked, client_served, run_jobs_until};
use crate::rooms::shell_tests::{Opened, channel, two_workspaces};
use crate::shell::Shell;
use crate::shell_fixture::person;

/// The server's docs, each with its versions, oldest first.
#[derive(Default)]
struct Kept {
    docs: Vec<Vec<DocDto>>,
    /// You may write them, in every workspace.
    may_write: bool,
    /// It doesn't answer as it should.
    broken: bool,
    /// Only when asked for a picture.
    pictures_broken: bool,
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
    }
}

/// What every picture that's sent is called.
const PICTURE: DocPictureId = DocPictureId::from_uuid(uuid::Uuid::from_u128(7));

impl Kept {
    fn add(&mut self, workspace: WorkspaceId, title: &str, text: &str) -> DocDto {
        let doc = DocDto {
            summary: DocSummaryDto {
                id: DocId::new(),
                workspace_id: workspace,
                kind: DocKind::Page,
                parent: None,
                closed: false,
                may_change: None,
                title: title.into(),
                version: 1,
                changed_by: Some(person("Ada")),
                changed_at: OffsetDateTime::now_utc(),
            },
            text: text.into(),
        };
        self.docs.push(vec![doc.clone()]);
        doc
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
        let parts: Vec<&str> = asked.path.trim_start_matches("/v1/").split('/').collect();
        if let ["workspaces", ws, "docs"] = parts[..] {
            let ws: WorkspaceId = ws.parse().unwrap();
            if asked.method == "POST" {
                let new: NewDocRequest = serde_json::from_str(&asked.body).unwrap();
                return json(201, &self.add(ws, &new.title, &new.text));
            }
            let newest = self.docs.iter().map(|d| d.last().unwrap().summary.clone());
            let docs = newest.filter(|d| d.workspace_id == ws).collect();
            let may_write = self.may_write;
            return json(200, &DocsResponse { docs, may_write });
        }
        let ["docs", id, rest @ ..] = &parts[..] else {
            return refused(404, ErrorCode::NotFound);
        };
        let id: DocId = id.parse().unwrap();
        let Some(at) = self.docs.iter().position(|d| d[0].summary.id == id) else {
            return refused(404, ErrorCode::NotFound);
        };
        let versions = &self.docs[at];
        match (asked.method.as_str(), rest) {
            ("GET", []) => json(200, versions.last().unwrap()),
            ("GET", ["versions"]) => {
                let versions = versions.iter().rev().map(|d| d.summary.clone()).collect();
                json(200, &DocVersionsResponse { versions })
            }
            ("GET", ["versions", n]) => {
                let n: u32 = n.parse().unwrap();
                json(
                    200,
                    versions.iter().find(|d| d.summary.version == n).unwrap(),
                )
            }
            ("GET", ["pictures", _]) if self.pictures_broken => refused(500, ErrorCode::Internal),
            ("POST", ["pictures"]) => {
                let (id, width, height) = (PICTURE, 1, 1);
                json(201, &DocPictureDto { id, width, height })
            }
            ("PUT", []) => {
                let new: SaveDocRequest = serde_json::from_str(&asked.body).unwrap();
                match new.version == versions.last().unwrap().summary.version {
                    true => json(200, &self.save(at, "You", new.title, new.text)),
                    false => refused(409, ErrorCode::Conflict),
                }
            }
            ("DELETE", []) => {
                self.docs.remove(at);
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

/// Someone in Work and Gamers, which has the doc House rules; they may write docs or not.
fn gamers(cx: &mut TestAppContext, may_write: bool) -> Fx<'_> {
    let kept = Arc::<Mutex<Kept>>::default();
    let at = kept.clone();
    let served = client_served(move |asked| {
        let answer = at.lock().unwrap().answer(&asked);
        async move { answer }
    });
    let (o, list) = Opened::with(cx, served, |_| {
        two_workspaces(|ws| channel(ws, "plans", ChannelKind::Public))
    });
    let ws = list.workspaces[1].id;
    kept.lock().unwrap().may_write = may_write;
    kept.lock().unwrap().add(ws, "House rules", RULES);
    let mut f = Fx { o, kept, ws };
    f.shell(|s, _, cx| {
        s.client.pretend_docs();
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

    fn has(&mut self, role: &str, label: &str) -> bool {
        a11y_tree::tree(self.o.cx).has(role, label)
    }

    /// Wait until it's there.
    fn sees(&mut self, role: &str, label: &str) {
        let came = run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            a11y_tree::tree(cx).has(role, label)
        });
        assert!(came, "no {role} {label:?}: {:#?}", self.named());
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
        self.sees("ListItem", "House rules. Ada, just now");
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
        s.client.pretend_docs();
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
    assert!(f.has("Group", "Work") && f.has("Group", "Gamers"));
    f.keys("down enter");
    f.sees("Paragraph", "mc.example:25565");
    f.keys("escape up enter");
    f.sees("Heading", "Be kind");
    assert!(f.has("ListItem", "Done: Read this"));
    assert!(f.has("ListItem", "Not done: Say hi"));
    f.keys("escape");
    assert!(f.has("Heading", "Docs"), "{:#?}", f.named());
}

#[gpui::test]
fn a_member_only_reads(cx: &mut TestAppContext) {
    let mut f = gamers(cx, false);
    f.meanwhile("new");
    f.click("open-docs");
    f.sees("ListItem", "House rules. Tom, just now");
    assert!(!f.has("Button", "New doc in Gamers"));
    f.click("doc-House rules");
    f.sees("Paragraph", "new");
    assert!(!f.has("Button", "Edit") && !f.has("Button", "Delete the doc"));
    f.click("docs-history");
    f.sees("ListItem", "Version 1. Ada, just now");
    f.click("doc-version-1");
    f.sees("Heading", "Be kind");
    assert!(!f.has("Button", "Restore"));
    f.click("docs-copy");
    assert_eq!(f.copied().as_deref(), Some(RULES));
}

#[gpui::test]
fn in_the_narrowest_window_every_button_is_inside_it(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    let wide = gpui::px(crate::NARROWEST_WINDOW);
    (f.o.cx).simulate_resize(gpui::size(wide, gpui::px(400.0)));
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
fn a_new_doc_is_written_previewed_and_saved(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_docs();
    f.click("docs-new-1");
    assert!(f.has("Heading", "New doc in Gamers"));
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
    f.sees("ListItem", "Game night. Ada, just now");
}

#[gpui::test]
fn a_doc_without_a_title_isnt_saved_and_says_why(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_docs();
    f.click("docs-new-1");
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
    f.sees("ListItem", "Version 2. Tom, just now");
}

#[gpui::test]
fn an_older_version_is_put_back_on_top(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.meanwhile("oops");
    f.click("open-docs");
    f.sees("ListItem", "House rules. Tom, just now");
    f.click("doc-House rules");
    f.sees("Paragraph", "oops");
    f.click("docs-history");
    f.sees("ListItem", "Version 2, the newest. Tom, just now");
    f.keys("down enter");
    f.sees("Heading", "Be kind");
    assert!(f.has("Heading", "House rules, version 1"));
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
    f.sees("Button", "Try again");
    f.kept.lock().unwrap().broken = false;
    f.click("docs-retry-all");
    f.sees("ListItem", "House rules. Ada, just now");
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
    f.click("docs-new-1");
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
    f.click("docs-new-1");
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
    f.click("docs-new-1");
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
    f.sees("ListItem", "House rules. Tom, just now");
    f.click("doc-House rules");
    f.sees("Image", "Couldn’t load: The way in");
    f.kept.lock().unwrap().pictures_broken = false;
    f.click("doc-picture-retry-1");
    f.sees("Image", "Not in this page any more: The way in");
}
