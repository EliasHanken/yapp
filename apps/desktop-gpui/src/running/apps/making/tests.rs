//! "Make your own" against a made-up server. What only a bot has is in [`bots`].

use std::sync::{Arc, Mutex};

use gpui::{TestAppContext, VisualTestContext};
use time::OffsetDateTime;
use time::macros::datetime;
use yapp_domain::Role;
use yapp_helper_program::copy;
use yapp_protocol::http::WorkspaceDto;
use yapp_protocol::making::{MadeBotDto, MadeBotResponse, MadePanelResponse, MakeBotRequest};

use super::*;
use crate::a11y_tree::{self, A11yTree};
use crate::form::testing::{
    Asked as Request, ClosesWindow, client_served, run_jobs, run_jobs_until, step,
};
use crate::password_sheet::testing::give;
use crate::shell_fixture::workspace;

mod bots;
mod games;
#[cfg(unix)]
mod here;

const RUNS_OUT: OffsetDateTime = datetime!(2026-12-25 19:52 UTC);

fn a_code(code: &str) -> LinkCodeDto {
    LinkCodeDto {
        code: code.into(),
        runs_out_at: RUNS_OUT,
    }
}

/// `ADA-LAPTOP`, linked `minutes` before the code would have run out.
fn laptop(minutes: i64, sent_a_page: bool) -> LinkedComputerDto {
    LinkedComputerDto {
        name: "ADA-LAPTOP".into(),
        linked_at: RUNS_OUT - time::Duration::minutes(minutes),
        sent_a_page,
    }
}

/// What a server says, and what it was asked.
#[derive(Clone, Default)]
struct Server {
    asked: Arc<Mutex<Vec<(String, String, String)>>>,
    link: Arc<Mutex<AppLinkDto>>,
    /// How the bot that was made is.
    bot: Arc<Mutex<Option<MadeBotDto>>>,
    /// The commands others have.
    commands: Arc<Mutex<Vec<yapp_protocol::interactions::CommandDto>>>,
    /// Said to whoever asks for the list of apps, if not that there are none.
    installations: Arc<Mutex<Option<(u16, String)>>>,
    /// Said to everything else, if anything.
    refuses: Option<(u16, &'static str)>,
}

impl Server {
    fn answer(&self, request: &Request) -> (u16, String) {
        let Request { method, path, body } = request;
        let asked = (method.clone(), path.clone(), body.clone());
        self.asked.lock().unwrap().push(asked);
        if let Some((status, body)) = self.refuses {
            return (status, body.to_owned());
        }
        if path.ends_with("/apps") {
            let said = self.installations.lock().unwrap().clone();
            return said.unwrap_or((200, r#"{"installations":[]}"#.into()));
        }
        let said = match (method.as_str(), path.rsplit('/').next()) {
            ("POST", Some("make")) if path.ends_with("/bots/make") => {
                let asked: MakeBotRequest = serde_json::from_str(body).unwrap();
                let command = asked.command.or(yapp_domain::command_name(&asked.name));
                let command = command.expect("a command");
                *self.bot.lock().unwrap() = Some(MadeBotDto {
                    command: command.clone(),
                    trying: true,
                    heard_at: None,
                });
                self.link.lock().unwrap().code_runs_out_at = Some(RUNS_OUT);
                serde_json::to_string(&MadeBotResponse {
                    installation_id: InstallationId::new(),
                    command,
                    link: a_code("K7QM-4M2B"),
                })
            }
            ("GET", Some("bot")) => serde_json::to_string(&*self.bot.lock().unwrap()),
            ("POST", Some("open")) => {
                self.bot.lock().unwrap().as_mut().unwrap().trying = false;
                return (204, String::new());
            }
            ("GET", Some("commands")) => {
                let commands = self.commands.lock().unwrap();
                Ok(serde_json::json!({ "commands": *commands }).to_string())
            }
            ("POST", Some("make")) => {
                let made = MadePanelResponse {
                    installation_id: InstallationId::new(),
                    panel_id: "panel".into(),
                    link: a_code("K7QM-4M2B"),
                };
                self.link.lock().unwrap().code_runs_out_at = Some(RUNS_OUT);
                serde_json::to_string(&made)
            }
            ("POST", Some("link")) if body.contains("wrong") => {
                let said = r#"{"error":{"code":"wrong_password","message":"-"}}"#;
                return (403, said.to_owned());
            }
            ("POST", Some("link")) => serde_json::to_string(&a_code("QQQQ-2222")),
            ("GET", Some("link")) => serde_json::to_string(&*self.link.lock().unwrap()),
            _ => return (200, r#"{"text":"First run this command."}"#.into()),
        };
        (200, said.unwrap())
    }

    /// What was asked of doors ending in `door` with `method`: the bodies.
    fn asked(&self, method: &str, door: &str) -> Vec<String> {
        let asked = self.asked.lock().unwrap();
        let there = asked
            .iter()
            .filter(|(m, path, _)| m == method && path.ends_with(door));
        there.map(|(_, _, body)| body.clone()).collect()
    }
}

impl Making {
    /// The server takes its time over something.
    pub(in crate::running::apps) fn pretend_asking(&mut self, cx: &mut Context<Self>) {
        self.ask(Given::nothing(), std::future::pending(), |_, (), _| {}, cx);
    }
}

struct Opened<'a> {
    _closes: ClosesWindow,
    rt: tokio::runtime::Runtime,
    cx: &'a mut VisualTestContext,
    page: Entity<Making>,
    server: Server,
    dir: tempfile::TempDir,
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    server: Server,
    make: impl FnOnce(Here, &mut Context<Making>) -> Making,
) -> Opened<'a> {
    cx.update(crate::keys::bind_keys);
    let says = server.clone();
    let (rt, client, dir) = client_served(move |request| {
        let answer = says.answer(&request);
        async move { answer }
    });
    let friends = friends();
    let id = friends.id;
    let cache = client.cache_for_tests();
    let kept = cache.upsert_directory(vec![friends], Vec::new());
    rt.block_on(async { kept.await.expect("kept") });
    let here = Here {
        rt: Jobs::on(rt.handle()),
        client,
        theme: Theme::load(false),
        workspace: (id, "Friends".into()),
        any_name: false,
        behind: None,
    };
    // A helper beside the app, and a place for its copy.
    let app = dir.path().join("YAPP");
    std::fs::write(app.with_file_name(copy::PROGRAM), "helper").unwrap();
    let data_dir = dir.path().join("data");
    cx.update(|cx| cx.set_global(PanelHelper { app, data_dir }));
    let (page, cx) = cx.add_window_view(|_, cx| {
        let mut page = make(here, cx);
        page.tz = TimeZone::UTC;
        page
    });
    cx.update(|window, cx| {
        window.focus(&page.focus_handle(cx), cx);
        window.activate_window();
    });
    Opened {
        _closes: ClosesWindow::of(cx),
        rt,
        cx,
        page,
        server,
        dir,
    }
}

/// `#volleyball`, which is open, and `team-chat`, which isn't.
fn friends() -> WorkspaceDto {
    let mut friends = workspace("Friends", Role::Owner, &["volleyball", "team-chat"]);
    friends.channels[1].kind = ChannelKind::Private;
    friends
}

fn places_to_go(here: &Here) -> Vec<Place> {
    places(&here.client, here.workspace.0)
}

fn to_make(cx: &mut TestAppContext, server: Server) -> Opened<'_> {
    open(cx, server, |here, cx| {
        let places = places_to_go(&here);
        Making::new(here, places, None, cx)
    })
}

impl Opened<'_> {
    fn tree(&mut self) -> A11yTree {
        a11y_tree::tree(self.cx)
    }

    fn says(&mut self, words: &str) -> bool {
        let tree = self.tree();
        let mut labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
        labels.any(|label| label.contains(words))
    }

    /// Whether something is called just that, as a button is.
    fn offers(&mut self, name: &str) -> bool {
        let tree = self.tree();
        let mut labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
        labels.any(|label| label == name)
    }

    fn comes_to_say(&mut self, words: &str) {
        self.comes_to(words, |label| label.contains(words));
    }

    /// Until something is called just that. "Start" is in other words on the page too, while its
    /// button is still "Stop".
    #[cfg(unix)]
    fn comes_to_offer(&mut self, name: &str) {
        self.comes_to(name, |label| label == name);
    }

    fn comes_to(&mut self, what: &str, is_it: impl Fn(&str) -> bool) {
        let there = run_jobs_until(&self.rt, self.cx, |cx| {
            cx.executor().advance_clock(ASK_EVERY);
            let tree = a11y_tree::tree(cx);
            let mut labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
            labels.any(&is_it)
        });
        assert!(there, "{what}: {:?}", self.tree().nodes);
    }

    fn name_it(&mut self, name: &str) {
        self.page.update(self.cx, |page, cx| {
            let Step::Say(say) = &page.step else {
                panic!("it's made already")
            };
            let field = say.name.clone();
            field.update(cx, |field, cx| field.set_text(name, cx));
        });
    }

    /// By Tab and Enter.
    fn press(&mut self, label: &str) {
        for _ in 0..20 {
            let tree = self.tree();
            let on = tree
                .nodes
                .iter()
                .find(|n| Some(&n.key) == tree.focus.as_ref());
            if on.and_then(|n| n.label.as_deref()) == Some(label) {
                self.cx.simulate_keystrokes("enter");
                let keystroke = gpui::Keystroke::parse("enter").expect("a key");
                self.cx.simulate_event(gpui::KeyUpEvent { keystroke });
                return;
            }
            step(self.cx);
        }
        panic!("Tab never reached {label}");
    }

    fn what_it_gets(&mut self) -> String {
        self.page.read_with(self.cx, |page, cx| match &page.step {
            Step::Say(say) => page.what_it_gets(say, cx),
            Step::Start(_) => panic!("it's made already"),
        })
    }
}

#[gpui::test]
fn what_it_gets_is_said_before_its_made_and_starts_with_little(cx: &mut TestAppContext) {
    let mut o = to_make(cx, Server::default());
    o.name_it("Thursday");
    assert_eq!(
        o.what_it_gets(),
        "This adds a bot called Thursday to Friends. It can show panels in the channels it can \
         see. It can't read or write messages."
    );
    let row = o.tree().labelled(WRITES).clone();
    assert_eq!(
        (row.role.as_str(), row.toggled.as_deref()),
        ("CheckBox", Some("False"))
    );
    o.press(WRITES);
    let gets = o.what_it_gets();
    assert!(gets.contains("write messages in the channels it can see"));
    assert!(gets.ends_with("It can't read messages."), "{gets}");
}

#[gpui::test]
fn made_and_started_by_keyboard_each_step_ticks_itself_off(cx: &mut TestAppContext) {
    let mut o = to_make(cx, Server::default());
    // A name and Make it are all there is to do.
    o.name_it("  Thursday ");
    o.press("Make it");
    o.comes_to_say("--link K7QM-4M2B");
    let asked = o.server.asked("POST", "/panels/make");
    assert_eq!(asked, [r#"{"name":"Thursday"}"#]);
    let on_page = (o.cx).update(|window, cx| o.page.read(cx).focus.is_focused(window));
    assert!(on_page, "the keys start at the top of the next page");
    assert!(o.says("Step 2: Start it"));
    assert!(o.says("Waiting for it to start"));
    assert!(o.says("It makes a folder with two files in it."));
    assert!(o.says("Then paste this line."));
    assert_eq!(o.tree().notes_said_twice(), Vec::<&str>::new());

    o.press("Copy the line");
    let copied = (o.cx).update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    let copied = copied.expect("a line");
    assert!(
        copied.contains(" run --server http://127.0.0.1:"),
        "{copied}"
    );
    let program = copy::place(&o.dir.path().join("data"));
    assert!(copied.contains(&*program.to_string_lossy()), "{copied}");
    // It isn't where this user's own things are, so what the AI gets says so.
    assert!(o.says(&program.parent().unwrap().to_string_lossy()));
    assert_eq!(std::fs::read_to_string(program).unwrap(), "helper");
    assert!(copied.ends_with(" --link K7QM-4M2B"), "{copied}");
    assert!(o.says("Copied"));

    // The computer used it, and then its first page came.
    let used = |sent_a_page| AppLinkDto {
        code_runs_out_at: None,
        computer: Some(laptop(8, sent_a_page)),
        panel: Some(MadeWhereDto {
            channel_id: ChannelId::new(),
            panel_id: "panel".into(),
        }),
    };
    *o.server.link.lock().unwrap() = used(false);
    o.comes_to_say("The code was used, by ADA-LAPTOP at 19:44.");
    assert!(o.says("Step 2, done"));
    assert!(o.says("Waiting for it to start") && !o.says("Open it"));
    *o.server.link.lock().unwrap() = used(true);
    o.comes_to_say("ADA-LAPTOP has sent its page.");
    assert!(o.says("Step 3, done"));

    let opened = Arc::new(Mutex::new(Vec::new()));
    let hears = opened.clone();
    let _sub = (o.cx).update(|_, cx| {
        cx.subscribe(&o.page, move |_, event, _| {
            if let MakingEvent::Open(_, key) = event {
                hears.lock().unwrap().push(key.panel.clone());
            }
        })
    });
    o.press("Open it");
    assert_eq!(*opened.lock().unwrap(), ["panel"]);
}

/// The panel's name and its kind of computer are in what's copied. People paste it unread into
/// an AI that may run commands, so it's the app's own text: the server isn't asked for any.
#[gpui::test]
fn what_an_ai_needs_is_copied_with_the_panels_name_in_it(cx: &mut TestAppContext) {
    let mut o = open(cx, Server::default(), |here, cx| {
        Making::made(
            here,
            (InstallationId::new(), "Thursday".into()),
            Kind::Panel,
            cx,
        )
    });
    let system = |o: &mut Opened<'_>, system| {
        o.page.update(o.cx, |page, cx| {
            page.system = system;
            cx.notify();
        });
    };
    system(&mut o, System::Windows);
    o.press("Copy for your AI");
    o.comes_to_say("Copied");
    let copied = (o.cx).update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    let copied = copied.expect("a text");
    assert!(copied.starts_with("# Make a panel for YAPP"), "{copied}");
    assert!(!copied.contains("First run this command"));
    assert!(copied.contains("\"Thursday\"") && copied.contains("Windows"));
    let here = System::this_one() == System::Windows;
    assert_eq!(copied.contains("yapp-panel"), here, "{copied}");
    let asked = o.server.asked.lock().unwrap().clone();
    let only_the_link = asked.iter().all(|(_, path, _)| path.ends_with("/link"));
    assert!(only_the_link, "{asked:?}");

    // For another computer it's another text.
    system(&mut o, System::Linux);
    assert!(o.says("Copy for your AI"));
}

#[gpui::test]
fn a_no_is_said_and_what_was_typed_stays(cx: &mut TestAppContext) {
    let refuses = Some((403, r#"{"error":{"code":"forbidden","message":"-"}}"#));
    let mut o = to_make(
        cx,
        Server {
            refuses,
            ..Server::default()
        },
    );
    o.press("Make it");
    assert!(o.says("Give it a name."));
    o.name_it("Thursday");
    o.press("Make it");
    o.comes_to_say("Make it");
    assert!(o.what_it_gets().contains("called Thursday"));
    assert!(o.tree().nodes.iter().any(|n| n.role == "Alert"));
}

#[gpui::test]
fn opened_again_it_says_which_computer_and_makes_a_code_when_asked(cx: &mut TestAppContext) {
    let server = Server::default();
    server.link.lock().unwrap().computer = Some(laptop(90, true));
    let mut o = open(cx, server, |here, cx| {
        Making::made(
            here,
            (InstallationId::new(), "Thursday".into()),
            Kind::Panel,
            cx,
        )
    });
    o.comes_to_say("ADA-LAPTOP has sent its page.");
    o.comes_to_say("yapp-panel");
    assert!(!o.says("--link"));
    assert!(o.says("It's linked to ADA-LAPTOP. To start it there again"));
    assert!(o.says("To move it to another computer, make a code."));
    o.press("Copy the line");
    let copied = (o.cx).update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert!(copied.is_some_and(|line| line.ends_with(" run")));
    assert!(o.server.asked("POST", "/link").is_empty());

    o.server.link.lock().unwrap().code_runs_out_at = Some(RUNS_OUT);
    o.press("New code");
    o.comes_to_say("--link QQQQ-2222");
    assert_eq!(o.server.asked("POST", "/link").len(), 1);
}

/// The panel is made all the same, and the page says what to do.
#[gpui::test]
fn without_the_helper_it_says_where_to_get_it(cx: &mut TestAppContext) {
    let mut o = open(cx, Server::default(), |here, cx| {
        let PanelHelper { app, .. } = cx.global::<PanelHelper>();
        std::fs::remove_file(app.with_file_name(copy::PROGRAM)).unwrap();
        Making::made(
            here,
            (InstallationId::new(), "Thursday".into()),
            Kind::Panel,
            cx,
        )
    });
    o.press("New code");
    o.comes_to_say(crate::updates::HOW_TO_GET_IT);
    assert!(o.says("Your panel is there."));
    assert!(!o.says("--link") && !o.says("Copy the line"));
    assert!(!o.tree().nodes.iter().any(|n| n.role == "Alert"));
    o.press("Go to the download");
    assert_eq!(
        o.cx.opened_url().as_deref(),
        Some(crate::updates::DOWNLOAD_PAGE)
    );
}

/// This computer's own path is no use on another.
#[gpui::test]
fn for_another_computer_the_line_is_copied_there(cx: &mut TestAppContext) {
    let mut o = to_make(cx, Server::default());
    o.name_it("Thursday");
    o.press("Make it");
    o.comes_to_say("--link K7QM-4M2B");
    let other = System::ALL.into_iter().find(|s| *s != System::this_one());
    o.page.update(o.cx, |page, cx| {
        page.system = other.unwrap();
        cx.notify();
    });
    assert!(!o.says("--link") && !o.says("Copy the line"));
}

#[gpui::test]
fn one_that_was_removed_says_so_and_stops_asking(cx: &mut TestAppContext) {
    let refuses = Some((404, r#"{"error":{"code":"not_found","message":"-"}}"#));
    let server = Server {
        refuses,
        ..Server::default()
    };
    let mut o = open(cx, server, |here, cx| {
        Making::made(
            here,
            (InstallationId::new(), "Thursday".into()),
            Kind::Panel,
            cx,
        )
    });
    o.comes_to_say("Thursday isn't here any more.");
    let asked = o.server.asked("GET", "/link").len();
    crate::form::testing::run_jobs(&o.rt, o.cx);
    o.cx.executor().advance_clock(ASK_EVERY * 3);
    crate::form::testing::run_jobs(&o.rt, o.cx);
    assert_eq!(o.server.asked("GET", "/link").len(), asked);
}

/// The server's word on its codes: this computer's clock isn't asked.
#[test]
fn what_became_of_the_code() {
    let start = |code: Option<&str>, waits, computer| Start {
        code: code.map(a_code),
        link: Some(AppLinkDto {
            code_runs_out_at: waits,
            computer,
            panel: None,
        }),
        ..Start::new(InstallationId::new(), "Thursday".into())
    };
    let (mine, just, long_ago) = (Some("K7QM-4M2B"), laptop(8, false), laptop(90, true));
    let less_exact = RUNS_OUT - time::Duration::microseconds(3);
    let newer = RUNS_OUT + time::Duration::minutes(4);
    let is = |start: Start, now: Code<'_>| assert_eq!(start.code_now(), now);
    is(start(None, None, None), Code::None);
    is(
        start(None, None, Some(long_ago.clone())),
        Code::Linked(&long_ago),
    );
    is(start(mine, Some(less_exact), None), Code::Waits(less_exact));
    // The computer from before runs on until the new code is used.
    is(
        start(mine, Some(RUNS_OUT), Some(long_ago.clone())),
        Code::Waits(RUNS_OUT),
    );
    is(start(mine, None, Some(just.clone())), Code::Used(&just));
    is(start(mine, None, None), Code::Over);
    is(start(mine, None, Some(long_ago)), Code::Over);
    is(start(mine, Some(newer), None), Code::Over);
}

/// The questions that the page asks, and the last of them.
type Questions = (
    Arc<Mutex<Vec<String>>>,
    std::rc::Rc<std::cell::RefCell<Option<Confirmation>>>,
    Subscription,
);

/// On a server that takes your password for it.
fn questions(o: &mut Opened<'_>) -> (ClientHandle, Questions) {
    let client = o.page.read_with(o.cx, |page, _| page.client.clone());
    client.pretend_server_has_keys(true);
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let question = std::rc::Rc::new(std::cell::RefCell::new(None));
    let (log, last) = (asked.clone(), question.clone());
    let sub = (o.cx).update(|_, cx| {
        cx.subscribe(&o.page, move |_, event, _| {
            if let MakingEvent::Confirm(question) = event {
                log.lock().unwrap().push(question.ask.title.clone());
                *last.borrow_mut() = Some(question.clone());
            }
        })
    });
    (client, (asked, question, sub))
}

/// Making one and a new code ask first, and what was filled in stays when nothing comes of it.
#[gpui::test]
fn making_one_and_a_new_code_take_your_password(cx: &mut TestAppContext) {
    let mut o = to_make(cx, Server::default());
    let (client, (asked, question, _sub)) = questions(&mut o);
    o.name_it("Thursday");
    o.press("Make it");
    assert!(o.server.asked("POST", "/panels/make").is_empty());
    assert!(o.what_it_gets().contains("called Thursday"));
    let first = question.borrow_mut().take().expect("a question");
    let _sheet = give(&first, "right", &o.rt, &client, o.cx);
    o.comes_to_say("--link K7QM-4M2B");
    let sent = o.server.asked("POST", "/panels/make");
    assert_eq!(
        sent,
        [r#"{"name":"Thursday","proof":{"password":"right"}}"#]
    );

    o.press("New code");
    let second = question.borrow_mut().take().expect("a question");
    let _sheet = give(&second, "right", &o.rt, &client, o.cx);
    let server = o.server.clone();
    let sent = |_: &mut VisualTestContext| !server.asked("POST", "/link").is_empty();
    assert!(run_jobs_until(&o.rt, o.cx, sent));
    assert_eq!(
        o.server.asked("POST", "/link"),
        [r#"{"proof":{"password":"right"}}"#]
    );
    assert_eq!(
        *asked.lock().unwrap(),
        [
            "Make Thursday in Friends?",
            "Make a code for Thursday in Friends?"
        ]
    );
}
