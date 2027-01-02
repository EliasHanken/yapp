use yapp_protocol::games::GameDto;

use super::*;

fn to_make_a_game(cx: &mut TestAppContext) -> Opened<'_> {
    let mut o = open(cx, Server::default(), |here, cx| {
        here.client.pretend_games(Vec::<GameDto>::new());
        let places = places_to_go(&here);
        Making::new(here, places, None, cx)
    });
    o.press("A game");
    o
}

fn copied(o: &mut Opened<'_>) -> String {
    let copied = (o.cx).update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    copied.expect("something copied")
}

#[gpui::test]
fn a_game_is_written_and_tried_without_asking_the_server(cx: &mut TestAppContext) {
    let mut o = to_make_a_game(cx);
    o.comes_to_say("Then paste this line.");
    o.name_it("Snow fight");
    o.press("Copy for your AI");
    let text = copied(&mut o);
    assert!(text.starts_with("# Make a game for YAPP"), "{text}");
    assert!(text.contains("- What it's called: \"Snow fight\""));
    assert!(o.offers("Copied"));
    // Another name isn't in what was copied.
    o.name_it("Snowball fight");
    assert!(o.offers("Copy for your AI"));

    o.press("Copy the line");
    let line = copied(&mut o);
    assert!(line.ends_with(" play"), "{line}");
    assert!(text.contains(&line));
    for step in [
        "Step 1: Have your AI",
        "Step 2: Try it on",
        "Step 3: Play it with",
    ] {
        assert!(o.says(step), "{step}");
    }
    assert!(!o.offers("Make it"));
    assert_eq!(o.server.asked("POST", ""), Vec::<String>::new());
}

#[gpui::test]
fn going_back_to_a_panel_is_as_if_nothing_was(cx: &mut TestAppContext) {
    let mut o = to_make_a_game(cx);
    o.press("A panel");
    assert!(o.offers("Make it") && !o.offers("Copy for your AI"));
    o.name_it("Thursday");
    o.press("Make it");
    o.comes_to_say("--link K7QM-4M2B");
}

#[gpui::test]
fn the_computer_that_was_chosen_is_there_after_a_look_at_a_game(cx: &mut TestAppContext) {
    let mut o = to_make_a_game(cx);
    o.press("A panel");
    let other = System::ALL
        .into_iter()
        .find(|one| *one != System::this_one());
    let system = |o: &mut Opened<'_>| o.page.update(o.cx, |page, _| page.system);
    o.page.update(o.cx, |page, _| page.system = other.unwrap());
    o.press("A game");
    assert!(system(&mut o) == System::this_one());
    o.press("A panel");
    assert!(system(&mut o) == other.unwrap());
}

#[gpui::test]
fn a_server_without_games_has_none_to_make(cx: &mut TestAppContext) {
    let mut o = to_make(cx, Server::default());
    assert!(!o.offers("A game"));
}
