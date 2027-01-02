use yapp_app_manifest::bounds::NAME_CHARS;
use yapp_protocol::interactions::CommandDto;

use super::*;
use crate::running::apps::making::bot::Standing;
use crate::running::apps::status::State;
use crate::running::apps::tests::poll;

/// The page to make one, on a server that makes bots too, with the bot chosen.
fn to_make_a_bot(cx: &mut TestAppContext, server: Server) -> Opened<'_> {
    let mut o = open(cx, server, |here, cx| {
        here.client.pretend_server_makes_bots(true);
        let places = places_to_go(&here);
        Making::new(here, places, None, cx)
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
fn a_name_too_long_is_said_once_and_not_at_each_key(cx: &mut TestAppContext) {
    let mut o = to_make_a_bot(cx, Server::default());
    let mut said = Vec::new();
    for over in [1, 2, 30] {
        o.name_it(&"x".repeat(NAME_CHARS + over));
        assert!(o.says(&format!("That name is {over} too long")));
        let tree = o.tree();
        let now = tree.said().into_iter();
        said.push(now.map(|(_, words)| words.to_owned()).collect::<Vec<_>>());
    }
    assert!(said[0].contains(&"Too long".to_owned()), "{said:?}");
    assert!(said.iter().all(|now| *now == said[0]), "{said:?}");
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
    assert!(o.says("Step 3: Try it in #volleyball"));
    assert!(o.says("Waiting for your computer…") && !o.offers("Try it"));
    assert!(o.says("Only you can use it, and only you see what it answers."));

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
    assert!(o.says("Nobody can use it while you don't manage apps here."));
    assert!(!o.says("Only you can use it"));
}

#[gpui::test]
fn while_its_switched_off_nobody_is_said_to_use_it(cx: &mut TestAppContext) {
    for (trying, says) in [
        (false, "Everyone in Friends can use it once it's on again."),
        (true, "Only you can use it, once it's on again."),
    ] {
        let mut o = made_before(cx, is(Some(OffsetDateTime::now_utc()), trying));
        o.comes_to_say("It's running.");
        o.page.update(o.cx, |page, cx| {
            let Step::Start(start) = &mut page.step else {
                panic!("it's made")
            };
            start.bot.as_mut().unwrap().standing = Standing::Off(State::Off);
            page.pause();
            cx.notify();
        });
        assert!(o.says(says) && o.says("so it answers nobody"), "{says}");
        assert!(!o.says("Let everyone use it") && !o.says("To stop it for a while"));
    }
}

/// Another page is on screen: what's asked for there still comes, and no more.
#[gpui::test]
fn its_not_asked_about_while_another_page_is_on_screen(cx: &mut TestAppContext) {
    let mut o = made_before(cx, is(Some(OffsetDateTime::now_utc()), true));
    o.comes_to_say("It's running.");
    o.page.update(o.cx, |page, cx| {
        page.pause();
        page.open_bot(cx);
        page.watch(cx);
    });
    o.comes_to_say("Everyone in Friends can use it.");
    let asked = o.server.asked("GET", "/bot").len();
    for _ in 0..5 {
        o.cx.executor().advance_clock(ASK_EVERY);
        run_jobs(&o.rt, o.cx);
    }
    // One could be on its way when the page went off the screen.
    let since = o.server.asked("GET", "/bot").len();
    assert!(since <= asked + 1, "{since} after {asked}");
    let asked = since;
    o.page.update(o.cx, |page, cx| page.resume(cx));
    let server = o.server.clone();
    let more = run_jobs_until(&o.rt, o.cx, |_| server.asked("GET", "/bot").len() > asked);
    assert!(more, "it's asked again once it's back");
}

/// It may not be in the private channels you see.
#[gpui::test]
fn without_an_open_channel_it_says_where_to_try_it(cx: &mut TestAppContext) {
    let mut o = made_before(cx, is(Some(OffsetDateTime::now_utc()), true));
    // One where you see no channel at all.
    (o.page).update(o.cx, |page, _| page.workspace = WorkspaceId::new());
    o.comes_to_say("It's running.");
    assert!(o.says("There's no open channel here to try it in."));
    assert!(o.cx.debug_bounds("making-try").is_none());
}

#[gpui::test]
fn a_yes_while_a_code_is_made_isnt_lost(cx: &mut TestAppContext) {
    let mut o = made_before(cx, is(Some(OffsetDateTime::now_utc()), true));
    o.comes_to_say("It's running.");
    o.page.update(o.cx, |page, cx| {
        page.new_code(cx);
        page.open_bot(cx);
    });
    assert!(o.says("Letting everyone use it…"));
    o.comes_to_say("Everyone in Friends can use it.");
    assert_eq!(o.server.asked("POST", "/link").len(), 1);
    assert_eq!(o.server.asked("POST", "/open").len(), 1);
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
    assert!(!o.says("It's running.") && !o.offers("Try it"));
    assert!(o.says("It isn't known now who can use it."));
    assert!(!o.says("Only you can use it") && !o.says("Let everyone use it"));
}

/// Only the server's yes makes it: what was filled in stays as long as there's none.
#[gpui::test]
fn making_a_bot_takes_your_password(cx: &mut TestAppContext) {
    let mut o = to_make_a_bot(cx, Server::default());
    let (client, (asked, question, _sub)) = questions(&mut o);
    o.press("Make it");
    assert!(question.borrow().is_none(), "it has no name yet");
    o.name_it("Plants");
    o.press("Everyone there too");
    o.press("Make it");
    assert!(o.server.asked("POST", "/bots/make").is_empty());
    assert!(o.what_it_gets().contains("called Plants"));
    let first = question.borrow_mut().take().expect("a question");
    let _sheet = give(&first, "right", &o.rt, &client, o.cx);
    o.comes_to_say("--link K7QM-4M2B");
    let sent = o.server.asked("POST", "/bots/make");
    let expected = r#"{"name":"Plants","writes":true,"proof":{"password":"right"}}"#;
    assert_eq!(sent, [expected]);
    assert_eq!(*asked.lock().unwrap(), ["Make Plants in Friends?"]);
}
