use std::sync::{Arc, Mutex};

use gpui::TestAppContext;
use serde_json::json;
use yapp_client_core::ConnectionState;
use yapp_domain::Role;
use yapp_protocol::http::{UserDto, WorkspaceDto};

use super::*;
use crate::a11y_tree;
use crate::form::testing::Asked;
use crate::shell_fixture::{Opened, open_served, person, workspace};

const ON: &str = "Agents in Home";
const STOP: &str = "Stop all agents here";

/// A server with Ola's Atlas in Home.
struct Made {
    /// The stop that holds, by its number, and who pressed it.
    stopped: Option<(u8, &'static str)>,
    how: &'static str,
    down: bool,
    /// What was asked, but for how they stand.
    asked: Vec<String>,
}

type Server = Arc<Mutex<Made>>;

fn id(nth: u8) -> String {
    format!("01890a5d-ac96-774b-bcce-b302099a80{nth:02}")
}

fn answer(made: &mut Made, home: &WorkspaceDto, asked: Asked) -> (u16, Vec<u8>) {
    let error = |status: u16, code: &str| {
        let error = json!({ "error": { "code": code, "message": "Somebody stopped them again." } });
        (status, error.to_string().into_bytes())
    };
    let path = format!("/v1/workspaces/{}/agents", home.id);
    let Some(what) = asked.path.strip_prefix(&path) else {
        return error(404, "not_found");
    };
    if made.down {
        return error(500, "internal");
    }
    match what {
        "/stop" => {
            made.asked.push("stop".into());
            let nth = made.stopped.map_or(1, |(nth, _)| nth + 1);
            (made.stopped, made.how) = (Some((nth, "Ida")), "asked");
        }
        "/go-on" => {
            let (nth, _) = made.stopped.expect("stopped");
            made.asked.push("go on".into());
            if !asked.body.contains(&id(nth)) {
                return error(409, "conflict");
            }
            made.stopped = None;
        }
        _ => {}
    }
    let at = "2027-01-02T10:00:00Z";
    let bot = UserDto {
        bot: true,
        ..person("Atlas")
    };
    let mut atlas = json!({ "bot": bot, "installation_id": home.id,
        "owner": person("Ola"), "connected": true, "places": [] });
    let mut all = json!({});
    if let Some((nth, by)) = made.stopped {
        atlas["stop"] = json!({ "id": id(nth), "how": made.how, "asked_at": at });
        all["stopped"] = json!({ "stop": id(nth), "since": at, "by": person(by) });
    }
    all["agents"] = json!([atlas]);
    (200, all.to_string().into_bytes())
}

fn with_server(cx: &mut TestAppContext, role: Role) -> (Opened<'_>, Server) {
    let home = workspace("Home", role, &["general"]);
    let server = Arc::new(Mutex::new(Made {
        stopped: None,
        how: "asked",
        down: false,
        asked: Vec::new(),
    }));
    let (made, place) = (server.clone(), home.clone());
    let mut o = open_served(cx, vec![home], move |asked: Asked| {
        let answered = answer(&mut made.lock().unwrap(), &place, asked);
        async move { answered }
    });
    o.shell(|s, _, cx| {
        s.connection = ConnectionState::Online;
        s.client.pretend_online();
        s.client.pretend_server_has_agents(true);
        s.client.pretend_server_agents_stop(true);
        cx.notify();
    });
    o.bring_to_front();
    (o, server)
}

fn says(o: &mut Opened<'_>, role: &str, words: &str) -> bool {
    a11y_tree::tree(o.cx).has(role, words)
}

fn goes_on(o: &mut Opened<'_>) {
    o.rt.block_on(async { tokio::time::sleep(Duration::from_millis(5)).await });
    o.cx.executor().advance_clock(Duration::from_millis(100));
    o.cx.run_until_parked();
}

fn until_says(o: &mut Opened<'_>, role: &str, words: &str) {
    for _ in 0..200 {
        if says(o, role, words) {
            return;
        }
        goes_on(o);
    }
    let all = a11y_tree::tree(o.cx).nodes.into_iter();
    let all: Vec<_> = all.filter_map(|node| node.label).collect();
    panic!("never {role} {words:?}, but {all:?}");
}

fn opens(o: &mut Opened<'_>) {
    o.shell(|s, window, cx| {
        let (home, _) = s.workspace_and_standing().expect("Home");
        s.open_agents_here(home, window, cx)
    });
}

fn presses(o: &mut Opened<'_>, button: &str) {
    // What was pressed just before doesn't count twice.
    o.cx.executor().advance_clock(COUNTS_AFTER);
    o.tab_to(button);
    o.press("enter");
}

#[gpui::test]
fn all_of_them_are_stopped_and_turned_on_again(cx: &mut TestAppContext) {
    let (mut o, server) = with_server(cx, Role::Owner);
    opens(&mut o);
    until_says(&mut o, "ListItem", "Atlas, ola's");
    assert!(says(&mut o, "Status", ON));
    presses(&mut o, STOP);
    until_says(&mut o, "ListItem", "Atlas, ola's: Telling it…");
    server.lock().unwrap().how = "no_answer";
    until_says(&mut o, "Status", "Not every agent here has stopped");
    server.lock().unwrap().how = "says_stopped";
    until_says(&mut o, "Status", "The agents here say they've stopped");
    presses(&mut o, "Turn on again");
    until_says(&mut o, "Status", ON);
    assert_eq!(server.lock().unwrap().asked, ["stop", "go on"]);
}

#[gpui::test]
fn a_double_click_doesnt_turn_them_on_again(cx: &mut TestAppContext) {
    let (mut o, server) = with_server(cx, Role::Owner);
    opens(&mut o);
    until_says(&mut o, "ListItem", "Atlas, ola's");
    presses(&mut o, STOP);
    let sheet = o.shell(|s, _, _| s.modal_view::<AgentsStopHere>(ModalKind::AgentsHere));
    let sheet = sheet.expect("open");
    let answered = |_: &mut Shell| !server.lock().unwrap().asked.is_empty();
    assert!(o.until(answered));
    for _ in 0..5 {
        o.rt.block_on(async { tokio::time::sleep(Duration::from_millis(5)).await });
        o.cx.run_until_parked();
    }
    let stop = id(1).parse().expect("an id");
    o.cx.update(|_, cx| sheet.update(cx, |s, cx| s.press(Press::TurnOn(stop), cx)));
    o.run_jobs();
    assert_eq!(server.lock().unwrap().asked, ["stop"]);
}

/// The stop that was on screen isn't the one that holds any more.
#[gpui::test]
fn a_newer_stop_holds_on(cx: &mut TestAppContext) {
    let (mut o, server) = with_server(cx, Role::Owner);
    server.lock().unwrap().stopped = Some((1, "Ola"));
    opens(&mut o);
    until_says(&mut o, "ListItem", "Atlas, ola's: Telling it…");
    let sheet = o.shell(|s, _, _| s.modal_view::<AgentsStopHere>(ModalKind::AgentsHere));
    let sheet = sheet.expect("open");
    server.lock().unwrap().stopped = Some((2, "Ola"));
    let seen = id(1).parse().expect("an id");
    o.cx.update(|_, cx| sheet.update(cx, |s, cx| s.press(Press::TurnOn(seen), cx)));
    for _ in 0..40 {
        goes_on(&mut o);
    }
    let (trouble, still) = o.cx.update(|_, cx| {
        let sheet = sheet.read(cx);
        let stopped = sheet.known.as_ref().and_then(|known| known.stopped.clone());
        (sheet.trouble.clone(), stopped.expect("stopped").stop)
    });
    assert!(trouble.is_some_and(|why| why.starts_with("Couldn't turn them on")));
    assert_eq!(still.to_string(), id(2));
}

#[gpui::test]
fn a_stop_that_didnt_arrive_is_said(cx: &mut TestAppContext) {
    let (mut o, server) = with_server(cx, Role::Owner);
    opens(&mut o);
    until_says(&mut o, "ListItem", "Atlas, ola's");
    server.lock().unwrap().down = true;
    presses(&mut o, STOP);
    let sheet = o.shell(|s, _, _| s.modal_view::<AgentsStopHere>(ModalKind::AgentsHere));
    let sheet = sheet.expect("open");
    for _ in 0..20 {
        goes_on(&mut o);
    }
    let trouble = o.cx.update(|_, cx| sheet.read(cx).trouble.clone());
    assert!(trouble.is_some_and(|why| why.contains("may still be at work")));
    assert!(says(&mut o, "Button", STOP), "to press again");
}

#[gpui::test]
fn only_who_manages_apps_is_offered_it(cx: &mut TestAppContext) {
    let offered = |o: &mut Opened<'_>| o.shell(|s, _, cx| s.here(&[], cx).stops_agents_here);
    let (mut o, _) = with_server(cx, Role::Member);
    assert!(!offered(&mut o));
    drop(o);
}

#[gpui::test]
fn and_who_does_finds_it_in_the_search(cx: &mut TestAppContext) {
    let (mut o, _) = with_server(cx, Role::Owner);
    assert!(o.shell(|s, _, cx| s.here(&[], cx).stops_agents_here));
    o.shell(|s, window, cx| s.run_command(crate::palette::Command::StopAgentsHere, window, cx));
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::AgentsHere)));
}

/// Anyone here: why an agent doesn't answer, and that they're on again.
#[gpui::test]
fn the_field_says_who_stopped_them_until_they_are_on_again(cx: &mut TestAppContext) {
    let (mut o, server) = with_server(cx, Role::Member);
    o.shell(|s, window, cx| {
        let general = s.workspaces[0].channels[0].id;
        s.select_channel(general, cx);
        let atlas = crate::ai_field::made_up::agent("Atlas", s.client.user_id(), true);
        s.pretend_agents(vec![atlas], cx);
        s.turn_to_ai(true, window, cx);
    });
    let why = |s: &mut Shell| {
        let asked = s.asks_agent().is_some();
        asked.then(|| s.why_cant_ask()).flatten()
    };
    server.lock().unwrap().stopped = Some((1, "Ola"));
    o.shell(|s, _, cx| s.look_at_agents(cx));
    let says = |s: &mut Shell| why(s).is_some_and(|why| why.starts_with("Ola stopped all agents"));
    assert!(o.until(says));
    server.lock().unwrap().stopped = None;
    o.cx.executor()
        .advance_clock(crate::agents_here::ASKED_AGAIN);
    let over = |s: &mut Shell| !why(s).is_some_and(|why| why.contains("stopped all"));
    assert!(o.until(over), "nobody has to open anything");
}

/// Beside the chat anyone reads why none answers. Only who may turn them on again gets the button.
fn beside(cx: &mut TestAppContext, role: Role) -> (bool, bool) {
    let (mut o, server) = with_server(cx, role);
    server.lock().unwrap().stopped = Some((1, "Ola"));
    o.cx.simulate_resize(gpui::size(gpui::px(1400.0), gpui::px(900.0)));
    o.shell(|s, _, cx| {
        let general = s.workspaces[0].channels[0].id;
        s.select_channel(general, cx);
        s.left_at.details_open = true;
        s.look_at_agents(cx);
        cx.notify();
    });
    let known = |s: &mut Shell| s.agents_here.stopped(s.workspaces[0].id).is_some();
    assert!(o.until(known));
    o.shell(|s, _, cx| {
        let agents = s
            .agents_here
            .of(s.workspaces[0].id)
            .expect("known")
            .to_vec();
        let bots = agents.iter().map(|agent| agent.bot.clone()).collect();
        s.pretend_beside(bots, agents, cx);
    });
    crate::motion::frames::a_second(o.cx);
    let all = a11y_tree::tree(o.cx);
    let atlas = all.with_role("ListItem").into_iter();
    let atlas: Vec<_> = atlas.filter_map(|line| line.label.clone()).collect();
    let never_ready = |line: &String| line.contains("Atlas") && line.ends_with("Telling it…");
    assert!(atlas.iter().any(never_ready), "{atlas:?}");
    let said = (all.nodes.iter()).any(|node| {
        let label = node.label.as_deref().or(node.value.as_deref());
        label.is_some_and(|label| label.starts_with("Ola stopped all agents here"))
    });
    (said, all.has("Button", "See, or turn on again"))
}

#[gpui::test]
fn a_member_reads_beside_the_chat_who_stopped_them(cx: &mut TestAppContext) {
    assert_eq!(beside(cx, Role::Member), (true, false));
}

#[gpui::test]
fn who_manages_apps_can_open_it_from_there(cx: &mut TestAppContext) {
    assert_eq!(beside(cx, Role::Owner), (true, true));
}
