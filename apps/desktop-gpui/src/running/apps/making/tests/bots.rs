use yapp_protocol::interactions::CommandDto;

use super::*;
use crate::running::apps::tests::poll;

/// The page to make one, on a server that makes bots too, with the bot chosen.
fn to_make_a_bot(cx: &mut TestAppContext, server: Server) -> Opened<'_> {
    let mut o = open(cx, server, |here, cx| {
        here.client.pretend_server_makes_bots(true);
        Making::new(here, places_to_go(), None, cx)
    });
    o.press("A bot that answers");
    o
}

/// The page of one made before, called Plants.
fn made_before(cx: &mut TestAppContext, server: Server) -> Opened<'_> {
    open(cx, server, |here, cx| {
        Making::made(
            here,
            (InstallationId::new(), "Plants".into()),
            Kind::Bot,
            cx,
        )
    })
}

fn is(heard_at: Option<OffsetDateTime>, trying: bool) -> Server {
    let server = Server::default();
    server.link.lock().unwrap().computer = Some(laptop(90, false));
    *server.bot.lock().unwrap() = Some(MadeBotDto {
        command: "plants".into(),
        trying,
        heard_at,
    });
    server
}

/// What the page asked of the page around it.
fn hears(o: &mut Opened<'_>) -> (Arc<Mutex<Vec<String>>>, Subscription) {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let says = heard.clone();
    let sub = (o.cx).update(|_, cx| {
        cx.subscribe(&o.page, move |_, event, _| {
            says.lock().unwrap().push(match event {
                MakingEvent::Made => "made".to_owned(),
                MakingEvent::Open(..) => "open".to_owned(),
                MakingEvent::Try(_, command) => format!("try {command}"),
                MakingEvent::Changed => "changed".to_owned(),
                MakingEvent::Confirm(confirmation) => confirmation.ask.title.clone(),
                MakingEvent::Remove(_, name) => format!("remove {name}"),
            });
        })
    });
    (heard, sub)
}

#[gpui::test]
fn an_older_server_offers_only_the_panel(cx: &mut TestAppContext) {
    let mut o = to_make(cx, Server::default());
    assert!(!o.says("A bot that answers") && !o.says("What do you want to make?"));
}

#[gpui::test]
fn what_people_write_is_said_while_its_named(cx: &mut TestAppContext) {
    let server = Server::default();
    server.commands.lock().unwrap().push(CommandDto {
        installation_id: InstallationId::new(),
        name: "lunch".into(),
        description: "Lunch".into(),
        usage: None,
        options: vec![],
        bot: poll().bot,
    });
    let mut o = to_make_a_bot(cx, server);
    assert!(o.says("Its name is also what people write to it."));
    o.name_it("Treningsøkt");
    assert!(o.says("People write /treningsokt"));
    assert!(
        o.what_it_gets()
            .starts_with("This adds a bot called Treningsøkt to Friends.")
    );

    o.name_it("Lunch");
    o.comes_to_say("Poll has /lunch too.");
    // It can be another word than its name.
    o.press("Change what people write");
    o.cx.simulate_input("time");
    assert!(o.says("People write /lunchtime") && !o.says("too. People"));

    // A name without a letter for it asks what they write.
    let mut o = to_make_a_bot(o.cx, Server::default());
    o.name_it("Бегуны");
    assert!(o.says("What do people write?") && o.says("its name has none of them"));
    o.name_it("YAPP official");
    assert!(o.says("so that nobody takes it for YAPP's own"));
}

#[gpui::test]
fn made_tried_and_let_out_by_keyboard(cx: &mut TestAppContext) {
    let mut o = to_make_a_bot(cx, Server::default());
    let (heard, _sub) = hears(&mut o);
    o.name_it("Plants");
    o.press("Everyone there too");
    o.press("Make it");
    o.comes_to_say("--link K7QM-4M2B");
    let asked = o.server.asked("POST", "/bots/make");
    assert_eq!(asked, [r#"{"name":"Plants","writes":true}"#]);
    assert!(o.says("Step 3: Try it"));
    assert!(o.says("Waiting for your computer…") && !o.says("Try it in"));
    assert!(o.says("Only you can use it."));

    o.press("Copy for your AI");
    let copied = (o.cx).update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    let copied = copied.expect("a text");
    assert!(
        copied.starts_with("# Make a bot for YAPP that answers"),
        "{copied}"
    );
    assert!(copied.contains("`/plants who needs water?`"), "{copied}");

    let heard_at = OffsetDateTime::now_utc();
    o.server.bot.lock().unwrap().as_mut().unwrap().heard_at = Some(heard_at);
    o.comes_to_say("It's running.");
    assert!(o.says("Step 3, done"));
    o.press("Try it");
    o.press("Let everyone use it");
    let expected = ["made", "try plants", "Let everyone in Friends use Plants?"];
    assert_eq!(*heard.lock().unwrap(), expected);
    // Asked once, and only a yes does it.
    assert!(o.server.asked("POST", "/open").is_empty());
    o.page.update(o.cx, |page, cx| page.open_bot(cx));
    o.comes_to_say("Everyone in Friends can use it.");
    assert_eq!(o.server.asked("POST", "/open").len(), 1);
    assert!(!o.says("Let everyone use it"));
    assert_eq!(heard.lock().unwrap().last().unwrap(), "changed");
    o.press("Uninstall Plants");
    assert_eq!(heard.lock().unwrap().last().unwrap(), "remove Plants");
}

#[gpui::test]
fn opened_again_it_says_first_since_when_it_isnt_running(cx: &mut TestAppContext) {
    let mut o = made_before(cx, is(Some(datetime!(2026-12-25 14:05 UTC)), false));
    o.comes_to_say("Not running since 25 Dec, 14:05.");
    assert!(
        !o.says("Step 1"),
        "it isn't gone through from the top again"
    );
    o.comes_to_say("yapp-panel");
    let labels: Vec<String> = (o.tree().nodes.iter())
        .filter_map(|n| n.label.clone())
        .collect();
    let at = |words: &str| labels.iter().position(|label| label.contains(words));
    assert!(at("Not running since") < at("New code"), "{labels:?}");
}

#[gpui::test]
fn one_that_may_not_answer_says_why_whether_it_runs_or_not(cx: &mut TestAppContext) {
    let server = is(Some(OffsetDateTime::now_utc()), true);
    let forbidden = r#"{"error":{"code":"forbidden","message":"-"}}"#;
    *server.installations.lock().unwrap() = Some((403, forbidden.into()));
    let mut o = made_before(cx, server);
    o.comes_to_say("You no longer manage apps here, so it answers nobody.");
    assert!(!o.says("It's running.") && !o.says("Let everyone use it"));
}

#[gpui::test]
fn while_the_server_is_away_it_isnt_said_to_run(cx: &mut TestAppContext) {
    let mut o = made_before(cx, is(Some(OffsetDateTime::now_utc()), true));
    o.comes_to_say("It's running.");
    o.page.update(o.cx, |page, cx| {
        page.pause();
        page.came(Err(ClientError::Closed), cx);
    });
    assert!(o.says("Can't reach the server now."));
    assert!(o.says("It isn't known now whether it's running."));
    assert!(!o.says("It's running.") && !o.says("Try it in"));
}
