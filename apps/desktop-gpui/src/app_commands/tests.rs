//! Commands that come and go while their channel is open. Nothing answers here, so a
//! fetch lasts until the test says what came.

use gpui::TestAppContext;
use yapp_domain::{InstallationId, Role as Standing};

use super::*;
use crate::a11y_tree;
use crate::shell_fixture::{Opened, open, person, workspace};

const LATER: Duration = Duration::from_secs(60);

fn command(name: &str) -> CommandDto {
    CommandDto {
        installation_id: InstallationId::new(),
        name: name.into(),
        description: "Ask who's in".into(),
        usage: None,
        options: Vec::new(),
        bot: person("Who's in?"),
    }
}

/// #general, open, with `commands` as they were when it opened a minute ago.
fn general(cx: &mut TestAppContext, commands: Vec<CommandDto>) -> Opened<'_> {
    let mut o = open(
        cx,
        vec![workspace("Acme", Standing::Owner, &["general"])],
        vec![],
    );
    assert!(looking(&mut o), "opening the channel asks");
    came(&mut o, Some(commands));
    o.cx.executor().advance_clock(LATER);
    o.shell(|s, window, cx| s.focus_composer_of(ComposeTarget::Channel, window, cx));
    o
}

fn looking(o: &mut Opened<'_>) -> bool {
    o.shell(|s, _, _| s.looking_for_commands(ComposeTarget::Channel))
}

fn came(o: &mut Opened<'_>, commands: Option<Vec<CommandDto>>) {
    o.shell(|s, _, cx| {
        let channel = s.channel.expect("a channel");
        s.commands_came(channel, commands, cx);
    });
}

fn draft(o: &mut Opened<'_>) -> String {
    o.shell(|s, _, cx| s.composer.draft_text(cx))
}

/// Whether anything on screen says `words`.
fn says(o: &mut Opened<'_>, words: &str) -> bool {
    let tree = a11y_tree::tree(o.cx);
    let mut labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
    labels.any(|l| l.contains(words))
}

fn denies_it(o: &mut Opened<'_>) -> bool {
    says(o, "No command /whosin") || says(o, "There's no /whosin")
}

/// Added by someone else while the channel is open: this app heard nothing of it.
#[gpui::test]
fn an_app_added_while_the_channel_is_open_is_found(cx: &mut TestAppContext) {
    let mut o = general(cx, vec![]);
    o.cx.simulate_input("/whosin");
    assert!(looking(&mut o), "typing a command asks again");
    assert!(!denies_it(&mut o));
    assert!(says(&mut o, "Looking for /whosin"));
    came(&mut o, Some(vec![command("whosin")]));
    assert!(says(&mut o, "Ask who's in"), "the list has it at once");
    o.cx.simulate_input(" tonight");
    let chip = o.shell(|s, _, _| s.composer.command().map(|c| c.name.clone()));
    assert_eq!(chip.as_deref(), Some("whosin"));
}

#[gpui::test]
fn the_command_before_your_words_is_there_for_a_screen_reader(cx: &mut TestAppContext) {
    let o = general(cx, vec![command("whosin")]);
    o.cx.simulate_input("/whosin tonight");
    let chip = "Command /whosin. Backspace turns it back into text";
    assert!(a11y_tree::tree(o.cx).has("Label", chip));
}

/// Pasted, so the name was never typed bit by bit.
#[gpui::test]
fn a_command_pasted_whole_is_looked_for_too(cx: &mut TestAppContext) {
    let mut o = general(cx, vec![]);
    o.shell(|s, _, cx| (s.composer.input).update(cx, |i, cx| i.insert("/whosin tonight", cx)));
    assert!(says(&mut o, "Looking for /whosin"));
    assert!(!denies_it(&mut o));
    came(&mut o, Some(vec![command("whosin")]));
    let chip = o.shell(|s, _, _| s.composer.command().map(|c| c.name.clone()));
    assert_eq!(chip.as_deref(), Some("whosin"));
}

#[gpui::test]
fn an_app_removed_while_the_channel_is_open_is_gone(cx: &mut TestAppContext) {
    let mut o = general(cx, vec![command("whosin")]);
    o.cx.simulate_input("/whosin tonight");
    assert!(looking(&mut o));
    came(&mut o, Some(vec![]));
    assert_eq!(draft(&mut o), "/whosin tonight", "what you wrote stays");
    let chip = o.shell(|s, _, _| s.composer.command().is_some());
    assert!(!chip, "it's text again");
    assert!(says(&mut o, "There's no /whosin here"));
    o.cx.simulate_keystrokes("enter");
    o.cx.simulate_input(" at 9");
    assert_eq!(draft(&mut o), "/whosin tonight at 9");
}

/// Enter before the answer keeps the draft, and neither posts nor denies it.
#[gpui::test]
fn enter_waits_for_a_slow_answer(cx: &mut TestAppContext) {
    let mut o = general(cx, vec![]);
    o.cx.simulate_input("/whosin");
    o.cx.simulate_keystrokes("enter");
    assert_eq!(draft(&mut o), "/whosin");
    assert!(says(&mut o, "Looking for /whosin"));
    assert!(!denies_it(&mut o));
    came(&mut o, Some(vec![command("whosin")]));
    assert!(says(&mut o, "Ask who's in"), "offered, for Enter to run");
    assert!(!says(&mut o, "Looking for"));
    assert_eq!(draft(&mut o), "/whosin");
}

#[gpui::test]
fn an_answer_without_it_says_so(cx: &mut TestAppContext) {
    let mut o = general(cx, vec![]);
    o.cx.simulate_input("/whosin");
    came(&mut o, Some(vec![]));
    assert!(says(&mut o, "No command /whosin"));
    o.cx.simulate_keystrokes("enter");
    assert!(says(&mut o, "There's no /whosin here"));
    assert!(!looking(&mut o), "it was asked a moment ago");
    // A draft left standing: the app may have been added since.
    o.cx.executor().advance_clock(LATER);
    o.cx.simulate_keystrokes("enter");
    assert!(looking(&mut o));
    assert!(!denies_it(&mut o));
    // No answer at all: what was known stands.
    came(&mut o, None);
    assert!(says(&mut o, "There's no /whosin here"));
    assert_eq!(draft(&mut o), "/whosin");
}

/// Once when it starts, however long the typing takes.
#[gpui::test]
fn typing_on_doesnt_ask_again(cx: &mut TestAppContext) {
    let mut o = general(cx, vec![]);
    o.cx.simulate_input("/");
    assert!(looking(&mut o));
    came(&mut o, Some(vec![]));
    for bit in ["w", "h", "o", " is", " in"] {
        o.cx.executor().advance_clock(LATER);
        o.cx.simulate_input(bit);
        assert!(!looking(&mut o), "after {bit}");
    }
    // Starting over at once doesn't either; a while later does.
    let start_over = |o: &mut Opened<'_>| {
        o.shell(|s, window, cx| (s.composer.input).update(cx, |i, cx| i.clear(window, cx)));
        o.cx.simulate_input("/");
        looking(o)
    };
    assert!(start_over(&mut o));
    came(&mut o, Some(vec![]));
    assert!(!start_over(&mut o));
    o.cx.executor().advance_clock(LATER);
    assert!(start_over(&mut o));
}

#[gpui::test]
fn a_message_asks_nothing(cx: &mut TestAppContext) {
    let mut o = general(cx, vec![]);
    for text in ["hello", "//whosin", "and /whosin", "/ hello"] {
        o.shell(|s, window, cx| {
            s.composer.input.update(cx, |i, cx| {
                i.clear(window, cx);
                i.insert(text, cx);
            })
        });
        assert!(!looking(&mut o), "{text}");
    }
}
