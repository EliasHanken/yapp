use std::sync::{Arc, Mutex};

use gpui::TestAppContext;
use yapp_domain::Role;
use yapp_protocol::http::WorkspaceDto;

use super::*;
use crate::a11y_tree;
use crate::form::testing::Asked;
use crate::palette::Command;
use crate::shell_fixture::{Opened, open, open_served, person, workspace};

const ALL: [AgentStopHow; 7] = [
    AgentStopHow::Asked,
    AgentStopHow::Stopping,
    AgentStopHow::SaysStopped,
    AgentStopHow::NoAnswer,
    AgentStopHow::NoComputer,
    AgentStopHow::Off,
    AgentStopHow::Unknown,
];

#[test]
fn it_says_they_have_stopped_only_once_all_said_so() {
    use AgentStopHow::{NoAnswer, NoComputer, SaysStopped, Stopping};
    let over = title(&[SaysStopped]);
    for other in ALL {
        let all = [SaysStopped, other];
        let may = matches!(other, SaysStopped | NoComputer);
        assert_eq!(title(&all) == over, may, "{other:?}");
        assert_eq!(word(other).contains("stopped"), other == SaysStopped);
    }
    assert_eq!(title(&[]), "You have no agents");
    assert_eq!(title(&[NoAnswer, Stopping]), "Stopping your agents…");
    let silent = [SaysStopped, NoAnswer];
    assert_eq!(title(&silent), "Not every agent has stopped");
    assert!(what_now(&silent).is_some_and(|says| says.contains("may still be at work")));
}

/// A server with your Atlas and Forge in Home, which stand as `hows` says now.
struct Made {
    hows: [&'static str; 2],
    /// The server can't be asked.
    down: bool,
    asked: Vec<String>,
}

type Server = Arc<Mutex<Made>>;

fn answer(made: &mut Made, home: &WorkspaceDto, asked: Asked) -> (u16, Vec<u8>) {
    if asked.path != "/v1/agents/stop" {
        let no = r#"{"error": {"code": "not_found", "message": "no"}}"#;
        return (404, no.into());
    }
    made.asked.push(asked.method);
    if made.down {
        let no = r#"{"error": {"code": "internal", "message": "no"}}"#;
        return (500, no.into());
    }
    let agents = ["Atlas", "Forge"].into_iter().zip(made.hows);
    let agents: Vec<_> = agents
        .map(|(name, how)| {
            serde_json::json!({ "bot": person(name), "workspace_id": home.id,
                "connected": true, "stop": { "id": home.id, "how": how,
                "asked_at": "2027-01-02T10:00:00Z" } })
        })
        .collect();
    let all = serde_json::json!({ "agents": agents });
    (200, all.to_string().into_bytes())
}

fn with_server(cx: &mut TestAppContext) -> (Opened<'_>, Server) {
    let home = workspace("Home", Role::Member, &["general"]);
    let server = Arc::new(Mutex::new(Made {
        hows: ["asked", "asked"],
        down: false,
        asked: Vec::new(),
    }));
    let (made, place) = (server.clone(), home.clone());
    let mut o = open_served(cx, vec![home], move |asked: Asked| {
        let answered = answer(&mut made.lock().unwrap(), &place, asked);
        async move { answered }
    });
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.client.pretend_server_agents_stop(true);
        cx.notify();
    });
    o.bring_to_front();
    (o, server)
}

fn says(o: &mut Opened<'_>, role: &str, words: &str) -> bool {
    a11y_tree::tree(o.cx).has(role, words)
}

/// Goes on, with time passing in the app, until the sheet says `words`.
fn until_says(o: &mut Opened<'_>, role: &str, words: &str) {
    for _ in 0..200 {
        if says(o, role, words) {
            return;
        }
        o.rt.block_on(async { tokio::time::sleep(Duration::from_millis(5)).await });
        o.cx.executor().advance_clock(Duration::from_millis(100));
        o.cx.run_until_parked();
    }
    let all = a11y_tree::tree(o.cx).nodes.into_iter();
    let all: Vec<_> = all.filter_map(|node| node.label).collect();
    panic!("never {role} {words:?}, but {all:?}");
}

#[gpui::test]
fn two_presses_stop_them_all_and_the_sheet_follows_each(cx: &mut TestAppContext) {
    let (mut o, server) = with_server(cx);
    o.cx.simulate_keystrokes("cmd-shift-a");
    assert!(server.lock().unwrap().asked.is_empty(), "it asks first");
    o.cx.simulate_keystrokes("enter");
    until_says(&mut o, "ListItem", "Atlas in Home: Telling it…");
    assert!(says(&mut o, "Status", "Stopping your agents…"));
    server.lock().unwrap().hows = ["stopping", "says_stopped"];
    until_says(&mut o, "ListItem", "Atlas in Home: Stopping…");
    assert!(says(&mut o, "ListItem", "Forge in Home: Says it stopped"));
    server.lock().unwrap().hows = ["says_stopped", "says_stopped"];
    until_says(&mut o, "Status", "Your agents say they've stopped");

    let asked = server.lock().unwrap().asked.clone();
    assert_eq!(asked.iter().filter(|one| *one == "POST").count(), 1);
    o.cx.executor().advance_clock(A_WHILE);
    o.run_jobs();
    assert_eq!(server.lock().unwrap().asked, asked, "nothing to ask for");
}

#[gpui::test]
fn one_that_says_nothing_is_not_stopped(cx: &mut TestAppContext) {
    let (mut o, server) = with_server(cx);
    server.lock().unwrap().hows = ["no_answer", "says_stopped"];
    o.shell(|s, window, cx| s.stop_agents(window, cx));
    until_says(
        &mut o,
        "ListItem",
        "Atlas in Home: Hasn't answered, it may still be at work",
    );
    assert!(says(&mut o, "Status", "Not every agent has stopped"));
    // It was only away.
    server.lock().unwrap().hows = ["says_stopped", "says_stopped"];
    until_says(&mut o, "Status", "Your agents say they've stopped");
}

#[gpui::test]
fn without_the_server_nobody_was_told_and_it_says_so(cx: &mut TestAppContext) {
    let (mut o, server) = with_server(cx);
    server.lock().unwrap().down = true;
    o.shell(|s, window, cx| s.stop_agents(window, cx));
    until_says(&mut o, "Status", "Couldn't tell your agents to stop");
    server.lock().unwrap().down = false;
    o.tab_to("Try again");
    o.press("enter");
    until_says(&mut o, "ListItem", "Atlas in Home: Telling it…");
}

#[gpui::test]
fn what_was_known_stays_while_the_server_is_away(cx: &mut TestAppContext) {
    let (mut o, server) = with_server(cx);
    server.lock().unwrap().hows = ["stopping", "says_stopped"];
    o.shell(|s, window, cx| s.stop_agents(window, cx));
    until_says(&mut o, "ListItem", "Forge in Home: Says it stopped");
    server.lock().unwrap().down = true;
    o.shell(|_, _, _| ());
    for _ in 0..40 {
        o.rt.block_on(async { tokio::time::sleep(Duration::from_millis(5)).await });
        o.cx.executor().advance_clock(Duration::from_millis(100));
        o.cx.run_until_parked();
    }
    assert!(says(&mut o, "ListItem", "Forge in Home: Says it stopped"));
    let sheet = o.shell(|s, _, _| s.modal_view::<StopAgents>(ModalKind::StopAgents));
    let sheet = sheet.expect("open");
    let stale = o.cx.update(|_, cx| match &sheet.read(cx).now {
        Now::Told { stale, .. } => stale.is_some(),
        _ => false,
    });
    assert!(stale, "and it says that it's from before");
}

#[gpui::test]
fn closed_it_asks_no_more(cx: &mut TestAppContext) {
    let (mut o, server) = with_server(cx);
    o.shell(|s, window, cx| s.stop_agents(window, cx));
    until_says(&mut o, "ListItem", "Atlas in Home: Telling it…");
    o.cx.simulate_keystrokes("escape");
    assert!(!o.shell(|s, _, _| s.modal_is(ModalKind::StopAgents)));
    let asked = server.lock().unwrap().asked.len();
    o.cx.executor().advance_clock(A_WHILE);
    o.run_jobs();
    assert_eq!(server.lock().unwrap().asked.len(), asked);
}

#[gpui::test]
fn its_in_the_search_and_on_your_card_where_the_server_can(cx: &mut TestAppContext) {
    let mut o = open(
        cx,
        vec![workspace("Home", Role::Member, &["general"])],
        vec![],
    );
    let offered = |o: &mut Opened<'_>| o.shell(|s, _, cx| s.here(&[], cx).stops_agents);
    assert!(!offered(&mut o));
    let sheet = |o: &mut Opened<'_>| o.shell(|s, _, _| s.modal_is(ModalKind::StopAgents));
    o.bring_to_front();
    o.cx.simulate_keystrokes("cmd-shift-a enter");
    assert!(!sheet(&mut o), "a server that can't");

    o.shell(|s, _, cx| {
        s.client.pretend_server_agents_stop(true);
        let atlas = crate::ai_field::made_up::agent("Atlas", s.client.user_id(), true);
        s.pretend_agents(vec![atlas], cx);
    });
    assert!(offered(&mut o));
    let card = |o: &mut Opened<'_>| {
        o.shell(|s, window, cx| {
            let bar = crate::profile_card::Opener::ProfileBar;
            s.toggle_your_card(bar, None, window, cx)
        });
        o.cx.run_until_parked();
    };
    card(&mut o);
    let button = o.cx.debug_bounds("StopAgents").expect("on your card");
    o.cx.simulate_click(button.center(), gpui::Modifiers::none());
    assert!(sheet(&mut o));

    o.shell(|s, window, cx| {
        s.close_modal(window, cx);
        s.run_command(Command::StopAgents, window, cx)
    });
    assert!(sheet(&mut o));
}
