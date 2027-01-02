use std::sync::{Arc, Mutex};

use gpui::{Entity, TestAppContext, VisualTestContext};
use yapp_domain::Role;
use yapp_protocol::look::{BannerDto, LookDto};
use yapp_protocol::welcome::SuggestedChannelDto;

use super::*;
use crate::a11y_tree;
use crate::form::testing::{Asked, client_served, run_jobs_until};
use crate::shell_fixture::{Opened, open, workspace};

fn channel(name: &str, to_do: &str, done: bool) -> SuggestedChannelDto {
    SuggestedChannelDto {
        channel_id: ChannelId::new(),
        name: name.into(),
        topic: String::new(),
        to_do: to_do.into(),
        done,
    }
}

/// Rules that wait for you, and two things to do.
fn page() -> WelcomeDto {
    WelcomeDto {
        description: "We play late and never start on time.".into(),
        rules: "Be kind.\nNo spam.".into(),
        rules_version: 2,
        rules_changed_at: None,
        accepted_version: 1,
        must_accept: true,
        suggested: vec![
            channel("general", "Tell us your favourite game", true),
            channel("plans", "Say which nights suit you", false),
        ],
    }
}

struct Sheet<'a> {
    sheet: Entity<WelcomeSheet>,
    cx: &'a mut VisualTestContext,
    rt: tokio::runtime::Runtime,
    /// What the server was asked, as "POST /v1/…".
    asked: Arc<Mutex<Vec<String>>>,
    said: Arc<Mutex<Vec<&'static str>>>,
    _dir: tempfile::TempDir,
}

/// The sheet of a workspace whose server has `page` and takes what's sent.
fn sheet(cx: &mut TestAppContext, page: WelcomeDto) -> Sheet<'_> {
    sheet_by(cx, page, OpenedBy::You)
}

fn sheet_by(cx: &mut TestAppContext, page: WelcomeDto, opened_by: OpenedBy) -> Sheet<'_> {
    cx.update(crate::keys::bind_keys);
    let asked = Arc::<Mutex<Vec<String>>>::default();
    let (seen, page) = (asked.clone(), serde_json::to_string(&page).unwrap());
    let (rt, client, dir) = client_served(move |a: Asked| {
        let read = a.method == "GET" && a.path.ends_with("/welcome");
        let last = a.path.rsplit('/').next().unwrap_or_default().to_owned();
        seen.lock().unwrap().push(format!("{} {last}", a.method));
        let body = if read {
            page.clone()
        } else {
            r#"{"workspaces":[]}"#.into()
        };
        async move { (200, body) }
    });
    let ws = WorkspaceId::new();
    client.pretend_welcome_waits(ws);
    let handle = crate::job::Jobs::on(rt.handle());
    let (sheet, cx) = cx.add_window_view(|_, cx| {
        WelcomeSheet::new(
            handle,
            client,
            Theme::load(true),
            (ws, "Night Owls".into()),
            opened_by,
            cx,
        )
    });
    let said = Arc::<Mutex<Vec<&'static str>>>::default();
    let heard = said.clone();
    cx.update(|_, cx| {
        cx.subscribe(&sheet, move |_, event: &WelcomeEvent, _| {
            heard.lock().unwrap().push(match event {
                WelcomeEvent::Close => "close",
                WelcomeEvent::OpenChannel(_) => "open",
                WelcomeEvent::Agreed => "agreed",
                WelcomeEvent::StartRoom => "start a room",
                WelcomeEvent::Search => "search",
            });
        })
        .detach();
    });
    let mut shown = Sheet {
        sheet,
        cx,
        rt,
        asked,
        said,
        _dir: dir,
    };
    assert!(shown.until(|s| s.page.loaded().is_some()));
    shown.focus();
    shown
}

impl Sheet<'_> {
    fn until(&mut self, done: impl Fn(&WelcomeSheet) -> bool) -> bool {
        let sheet = self.sheet.clone();
        run_jobs_until(&self.rt, self.cx, |cx| sheet.read_with(cx, |s, _| done(s)))
    }

    /// The keys are in the sheet, as when it opens.
    fn focus(&mut self) {
        let sheet = self.sheet.clone();
        self.cx.update(|window, cx| {
            let focus = sheet.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        self.cx.run_until_parked();
    }

    /// Tab to the button called `label` and press it.
    fn press(&mut self, label: &str) {
        for _ in 0..12 {
            self.cx.simulate_keystrokes("tab");
            let tree = a11y_tree::tree(self.cx);
            let on = tree
                .nodes
                .iter()
                .find(|n| Some(&n.key) == tree.focus.as_ref());
            if on.and_then(|n| n.label.as_deref()) == Some(label) {
                crate::reach_tests::press(self.cx, "enter");
                return self.cx.run_until_parked();
            }
        }
        panic!("Tab never reached {label}");
    }

    fn headings(&mut self) -> Vec<String> {
        let tree = a11y_tree::tree(self.cx);
        let all = tree.with_role("Heading");
        all.iter().filter_map(|h| h.label.clone()).collect()
    }
}

#[gpui::test]
fn rules_come_first_and_agreeing_goes_on_to_what_to_do(cx: &mut TestAppContext) {
    let mut s = sheet(cx, page());
    assert_eq!(s.headings(), ["Welcome to Night Owls", "Rules"]);
    let agree = agree_label("Night Owls");
    assert_eq!(a11y_tree::tree(s.cx).labelled(&agree).role, "Button");
    s.press(&agree);
    assert!(s.until(|s| s.agreed_now));
    s.cx.run_until_parked();
    let three = "Three things to do first";
    assert_eq!(
        s.headings(),
        ["Welcome to Night Owls", three, "New to YAPP?"]
    );
    assert_eq!(*s.said.lock().unwrap(), ["agreed"], "it stays open");
    a11y_tree::tree(s.cx).labelled("Read the rules, You agreed just now, done");

    // The rules once more, and back with the keys.
    s.press("Read the rules again");
    assert_eq!(s.headings(), ["The rules"], "said once");
    s.press("Back to Welcome");
    assert_eq!(
        s.headings(),
        ["Welcome to Night Owls", three, "New to YAPP?"]
    );

    s.press("Go to #plans");
    assert_eq!(*s.said.lock().unwrap(), ["agreed", "open"]);
}

#[gpui::test]
fn the_server_hears_once_that_its_seen(cx: &mut TestAppContext) {
    let mut s = sheet(cx, page());
    assert!(s.until(|s| !s.client.welcome_waits(s.workspace)));
    let told = |s: &Sheet| {
        let asked = s.asked.lock().unwrap();
        asked.iter().filter(|a| *a == "POST seen").count()
    };
    assert_eq!(told(&s), 1);
    let again = s.sheet.clone();
    (s.cx).update(|_, cx| again.update(cx, |s, cx| s.load(cx)));
    crate::form::testing::run_jobs(&s.rt, s.cx);
    assert_eq!(told(&s), 1);
}

#[gpui::test]
fn rules_alone_close_once_you_agree(cx: &mut TestAppContext) {
    let only = WelcomeDto {
        suggested: Vec::new(),
        ..page()
    };
    let mut s = sheet(cx, only);
    s.press(&agree_label("Night Owls"));
    assert!(s.until(|s| s.agreed_now));
    s.cx.run_until_parked();
    assert_eq!(*s.said.lock().unwrap(), ["agreed", "close"]);
}

/// In a low window the buttons stay in view, and the keys move the words.
#[gpui::test]
fn long_rules_are_read_with_the_keys(cx: &mut TestAppContext) {
    let long = WelcomeDto {
        rules: vec!["Be kind to everyone here."; 50].join("\n"),
        ..page()
    };
    let mut s = sheet(cx, long);
    s.cx.simulate_resize(gpui::size(px(900.0), px(400.0)));
    s.cx.run_until_parked();
    let at = |s: &mut Sheet| {
        let sheet = s.sheet.clone();
        s.cx.read(|cx| f32::from(sheet.read(cx).scroll.offset().y))
    };
    assert_eq!(at(&mut s), 0.0);
    s.cx.simulate_keystrokes("down");
    assert_eq!(at(&mut s), -scroll_keys::A_LINE);
    s.cx.simulate_keystrokes("pagedown");
    assert!(at(&mut s) < -2.0 * scroll_keys::A_LINE);
    for _ in 0..60 {
        s.cx.simulate_keystrokes("pagedown");
    }
    let sheet = s.sheet.clone();
    let end =
        s.cx.read(|cx| -f32::from(sheet.read(cx).scroll.max_offset().y));
    assert_eq!(at(&mut s), end, "no further than its end");
    for _ in 0..60 {
        s.cx.simulate_keystrokes("pageup");
    }
    s.cx.simulate_keystrokes("up");
    assert_eq!(at(&mut s), 0.0);
}

/// The workspace's banner is across the top, where there's room for it.
#[gpui::test]
fn the_banner_is_across_the_top_unless_its_low(cx: &mut TestAppContext) {
    let mut s = sheet(cx, page());
    let banner = |s: &mut Sheet<'_>, high: f32| {
        s.cx.simulate_resize(gpui::size(px(900.0), px(high)));
        s.cx.run_until_parked();
        s.cx.debug_bounds("workspace-banner")
    };
    assert_eq!(banner(&mut s, 800.0), None, "nobody chose one");
    s.sheet.update(s.cx, |sheet, cx| {
        let look = LookDto {
            banner: BannerDto::Drawn,
            ..LookDto::default()
        };
        sheet.client.pretend_look(sheet.workspace, look);
        cx.notify();
    });
    let shown = banner(&mut s, 800.0).expect("a banner");
    assert_eq!(shown.size.width, px(WIDE - 2.0 * LINE));
    assert_eq!(banner(&mut s, 600.0), None, "the words need the room");
}

fn opened(cx: &mut TestAppContext) -> Opened<'_> {
    let both = ["Home", "Work"].map(|name| workspace(name, Role::Member, &["general"]));
    open(cx, both.into(), vec![])
}

/// Someone new sees it once, without rules to agree to; the others never by itself.
#[gpui::test]
fn it_opens_by_itself_once_for_someone_new(cx: &mut TestAppContext) {
    let mut o = opened(cx);
    assert!(!o.shell(|s, _, _| s.has_modal()), "nobody new here");
    o.shell(|s, _, cx| {
        s.client.pretend_welcome_waits(s.workspaces[0].id);
        cx.notify();
    });
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Welcome)));
    a11y_tree::tree(o.cx).labelled("Welcome to Home");
    o.cx.simulate_keystrokes("escape");
    o.shell(|_, _, cx| cx.notify());
    assert!(!o.shell(|s, _, _| s.has_modal()), "Esc closes it for good");
}

/// Someone may be kept out of the only channel it speaks of.
#[gpui::test]
fn one_with_nothing_for_you_goes_again(cx: &mut TestAppContext) {
    let s = sheet_by(cx, WelcomeDto::default(), OpenedBy::Itself);
    let seen = s.asked.clone();
    assert!(run_jobs_until(&s.rt, s.cx, |_| {
        seen.lock().unwrap().iter().any(|a| a == "POST seen")
    }));
    assert_eq!(*s.said.lock().unwrap(), ["close"]);
}

#[gpui::test]
fn a_screen_reader_gets_what_it_says(cx: &mut TestAppContext) {
    let page = WelcomeDto {
        // The same line twice is two lines.
        rules: "Be kind.\n\nNo spam.\nBe kind.".into(),
        rules_changed_at: Some(time::macros::datetime!(2026-12-18 12:00 UTC)),
        ..page()
    };
    let s = sheet(cx, page);
    let tree = a11y_tree::tree(s.cx);
    tree.explains(&["No spam.", "Updated 18 Dec"]);
    assert_eq!(tree.times_said("Be kind."), 2);
    assert!(!tree.has("Note", ""), "an empty line says nothing");
}

#[gpui::test]
fn one_you_opened_yourself_stays_though_its_empty(cx: &mut TestAppContext) {
    let s = sheet(cx, WelcomeDto::default());
    // How to begin in YAPP is the page then.
    assert!(a11y_tree::tree(s.cx).has("List", "New to YAPP?"));
    assert!(s.said.lock().unwrap().is_empty());
}

/// You left the workspace and came back while the app ran.
#[gpui::test]
fn coming_back_it_opens_again(cx: &mut TestAppContext) {
    let mut o = opened(cx);
    let home = o.shell(|s, _, _| s.workspaces[0].clone());
    o.shell(|s, _, cx| {
        s.client.pretend_welcome_waits(home.id);
        cx.notify();
    });
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Welcome)));
    o.cx.simulate_keystrokes("escape");
    o.shell(|s, _, cx| {
        let without: Vec<_> = s.workspaces[1..].to_vec();
        s.welcome_shown.keep_only(&without);
        cx.notify();
    });
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Welcome)), "anew");
}

#[gpui::test]
fn one_that_waits_elsewhere_opens_when_you_go_there(cx: &mut TestAppContext) {
    let mut o = opened(cx);
    o.shell(|s, _, cx| {
        s.client.pretend_welcome_waits(s.workspaces[1].id);
        cx.notify();
    });
    assert!(!o.shell(|s, _, _| s.has_modal()));
    let there = o.shell(|s, _, _| s.workspaces[1].channels[0].id);
    o.shell(|s, _, cx| s.select_channel(there, cx));
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Welcome)));
    a11y_tree::tree(o.cx).labelled("Welcome to Work");
}

#[test]
fn rules_hold_you_back_in_the_same_words_everywhere() {
    assert_eq!(
        rules_line("Games", "post"),
        "Agree to the rules of Games to post."
    );
    assert_eq!(
        rules_line("Games", "speak"),
        "Agree to the rules of Games to speak."
    );
}

struct Silenced;

impl Render for Silenced {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        call_rules_note("Games", &Theme::load(true), |_, _, _| {})
    }
}

#[gpui::test]
fn someone_silenced_by_rules_can_read_them_from_the_call(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, _| Silenced);
    let tree = a11y_tree::tree(cx);
    tree.labelled("Rules to agree to");
    tree.explains(&["Agree to the rules of Games to speak."]);
    tree.labelled("Read the rules");
}

#[gpui::test]
fn the_help_for_someone_new_comes_last_and_leads_there(cx: &mut TestAppContext) {
    let agreed = WelcomeDto {
        must_accept: false,
        accepted_version: 2,
        ..page()
    };
    let mut s = sheet(cx, agreed);
    s.press("Search");
    assert_eq!(*s.said.lock().unwrap(), ["search"]);
    let (sheet, room) = (s.sheet.clone(), ChannelId::new());
    sheet.update(s.cx, |sheet, cx| {
        sheet.rooms = vec![(room, "hangout".into())];
        cx.notify();
    });
    s.press("Go to hangout");
    assert_eq!(*s.said.lock().unwrap(), ["search", "open"]);
}

#[gpui::test]
fn while_rules_wait_theres_only_the_rules(cx: &mut TestAppContext) {
    let mut waits = WelcomeDto {
        must_accept: true,
        rules: "Be kind.".into(),
        rules_version: 1,
        ..page()
    };
    let s = sheet(cx, waits.clone());
    let helps = |cx: &mut gpui::VisualTestContext| a11y_tree::tree(cx).has("List", "New to YAPP?");
    assert!(!helps(s.cx));
    waits.must_accept = false;
    waits.accepted_version = 1;
    waits.suggested.clear();
    s.sheet
        .update(s.cx, |sheet, cx| sheet.pretend_page(waits, cx));
    assert!(helps(s.cx), "under the rules you agreed to");
}
