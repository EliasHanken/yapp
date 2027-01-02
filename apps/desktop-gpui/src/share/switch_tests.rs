//! Showing something else in a share that's on (issue #976), in the shell: where it's offered,
//! which of two it's for, and what becomes of the old one.

use gpui::{TestAppContext, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::{
    OnlySound, ProgramSound, ScreenShare, ShareError, ShareId, ShareStarted, ShareStop,
    ShareTarget, YourCamera,
};
use yapp_protocol::share::ShareSlot;

use super::SWITCH;
use super::shell_tests::{can_share, catch_up, share_is};
use crate::a11y_tree::tree;
use crate::keys::SWITCH_SHARE;
use crate::one_sign::shell_tests::{VISIBLE, back, elsewhere};
use crate::palette::Command;
use crate::shell_fixture::Opened;
use crate::stage::{TileAction, TileId};

const SCREEN: ScreenShare = ScreenShare::On(ShareTarget::Screen(1));
const NOTES: ScreenShare = ScreenShare::On(ShareTarget::Window(7));
const BUDGET: ShareTarget = ShareTarget::Window(9);
const ASKS: (&str, &str) = ("Dialog", "Switch what you share");

fn yours(o: &mut Opened<'_>) -> [ScreenShare; 2] {
    o.run_jobs();
    o.shell(|s, _, _| ShareSlot::BOTH.map(|slot| s.client.your_share(slot)))
}

/// Your screen is on in the first place, and Notes in the second.
fn both_on(o: &mut Opened<'_>) {
    o.shell(|s, _, _| s.client.pretend_server_lets_two_share(true));
    share_is(o, SCREEN);
    o.shell(|s, _, _| {
        (s.client).pretend_share_in(ShareSlot::Second, NOTES, ShareStarted::default())
    });
    o.run_jobs();
}

fn picks(o: &mut Opened<'_>, slot: ShareSlot, target: ShareTarget) {
    o.shell(|s, _, cx| s.start_switch(slot, target, Some("Budget".into()), false, cx));
}

fn asks(o: &mut Opened<'_>) -> bool {
    o.cx.run_until_parked();
    tree(o.cx).has(ASKS.0, ASKS.1)
}

fn offered(o: &mut Opened<'_>) -> [bool; 2] {
    o.cx.run_until_parked();
    o.shell(|s, _, cx| {
        let here = s.here(&[], cx).may_switch;
        let sign = s.your_sign().map(|sign| sign.switches).unwrap_or_default();
        ShareSlot::BOTH.map(|slot| {
            let id = ShareId::new(s.client.user_id(), slot);
            let on_tile = s.brings(TileId::Share(id)).is_some_and(|t| t.switches);
            let in_line = sign.iter().any(|one| one.slot == slot);
            let ix = usize::from(slot == ShareSlot::Second);
            assert_eq!([on_tile, in_line], [here[ix]; 2], "all say the same");
            here[ix]
        })
    })
}

fn the_key(o: &mut Opened<'_>) {
    let keys = o.cx.update(|_, cx| SWITCH_SHARE.here(cx));
    o.cx.simulate_keystrokes(&keys);
    o.cx.run_until_parked();
}

fn note(o: &mut Opened<'_>) -> Option<String> {
    o.shell(|s, _, _| s.follows_share(ShareSlot::First).note.clone())
}

#[gpui::test]
fn it_is_offered_for_each_share_that_is_on(cx: &mut TestAppContext) {
    let (mut o, _call) = can_share(cx, YourCamera::Off);
    assert_eq!(offered(&mut o), [false, false]);
    share_is(&mut o, ScreenShare::Starting(ShareTarget::Screen(1)));
    assert_eq!(offered(&mut o), [false, false], "not there yet");
    share_is(&mut o, SCREEN);
    assert_eq!(offered(&mut o), [true, false]);
    both_on(&mut o);
    assert_eq!(offered(&mut o), [true, true]);
    o.shell(|s, _, _| s.client.pretend_switching(ShareSlot::First, Some(BUDGET)));
    assert_eq!(offered(&mut o), [false, false], "one at a time");
}

#[gpui::test]
fn the_line_the_tile_the_search_and_the_key_all_ask_what_to_show(cx: &mut TestAppContext) {
    let (mut o, _call) = can_share(cx, YourCamera::Off);
    the_key(&mut o);
    assert!(!asks(&mut o), "nothing is shared");
    share_is(&mut o, SCREEN);
    assert!(!asks(&mut o));
    type Way = fn(&mut Opened<'_>);
    let ways: [(&str, Way); 4] = [
        ("the line", |o| {
            elsewhere(o);
            let button = o.cx.debug_bounds("sharing-switch").expect("the button");
            o.cx.simulate_click(button.center(), Default::default());
            back(o);
        }),
        ("the tile", |o| {
            o.shell(|s, window, cx| {
                let id = TileId::Share(s.client.user_id().into());
                s.tile_does(id, TileAction::Switch, window, cx)
            })
        }),
        ("the search", |o| {
            o.shell(|s, window, cx| s.run_command(Command::SwitchShare, window, cx))
        }),
        ("the key", the_key),
    ];
    for (way, press) in ways {
        press(&mut o);
        assert!(asks(&mut o), "{way}");
        o.shell(|s, window, cx| s.close_modal(window, cx));
        assert!(!asks(&mut o));
        assert_eq!(yours(&mut o)[0], SCREEN, "closed, nothing changes");
    }
}

#[gpui::test]
fn with_two_on_the_line_and_the_key_ask_which(cx: &mut TestAppContext) {
    let (mut o, _call) = can_share(cx, YourCamera::Off);
    both_on(&mut o);
    let rows = |o: &mut Opened<'_>| -> Vec<String> {
        o.cx.run_until_parked();
        let tree = tree(o.cx);
        let rows = tree.nodes.iter().filter(|n| n.role.starts_with("MenuItem"));
        rows.filter_map(|n| n.label.clone()).collect()
    };
    let which = ["Switch the first share…", "Switch the second share…"];
    elsewhere(&mut o);
    let button = o.cx.debug_bounds("sharing-switch").expect("the button");
    o.cx.simulate_click(button.center(), Default::default());
    assert_eq!(rows(&mut o), which);
    o.cx.simulate_keystrokes("escape");
    assert_eq!(rows(&mut o), [""; 0]);

    the_key(&mut o);
    assert_eq!(rows(&mut o), which);
    assert!(!asks(&mut o), "not before you say which");
    o.cx.simulate_keystrokes("end enter");
    assert!(asks(&mut o));
    o.shell(|s, window, cx| s.close_modal(window, cx));

    // Beside your tiles there's no line, and the key asks all the same.
    back(&mut o);
    assert!(o.cx.debug_bounds("sharing-bar").is_none());
    the_key(&mut o);
    assert_eq!(rows(&mut o), which);
    assert!(o.cx.debug_bounds("sharing-bar").is_none(), "nothing jumps");
    // A menu that asks which goes when there's one left.
    let stopped = ScreenShare::Stopped(ShareStop::You);
    o.shell(|s, _, _| {
        (s.client).pretend_share_in(ShareSlot::Second, stopped, ShareStarted::default())
    });
    o.run_jobs();
    assert_eq!(rows(&mut o), [""; 0]);
}

#[gpui::test]
fn only_the_one_you_switch_changes_and_the_line_names_the_new_one(cx: &mut TestAppContext) {
    for (slot, after) in [
        (ShareSlot::First, [ScreenShare::On(BUDGET), NOTES]),
        (ShareSlot::Second, [SCREEN, ScreenShare::On(BUDGET)]),
    ] {
        let (mut o, mut call) = can_share(cx, YourCamera::Off);
        both_on(&mut o);
        picks(&mut o, slot, BUDGET);
        catch_up(&mut o, &mut call);
        assert_eq!(yours(&mut o), after);
        assert_eq!(call.shares_started(), 0, "nothing stopped or started");
        let ends = o.shell(|s, _, _| s.your_sign().expect("you share").ends);
        let named = ends.iter().filter(|end| end.words.contains("Budget"));
        assert_eq!(named.count(), 1, "{ends:?}");
    }
}

#[gpui::test]
fn a_switch_that_fails_leaves_the_old_one_and_says_why(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    share_is(&mut o, SCREEN);
    call.refuse_switch(ShareError::Failed("no picture of it came".into()));
    picks(&mut o, ShareSlot::First, BUDGET);
    catch_up(&mut o, &mut call);
    assert_eq!(yours(&mut o)[0], SCREEN);
    let said = "Couldn't switch: no picture of it came. Others still see what you shared before.";
    assert_eq!(note(&mut o).as_deref(), Some(said));
    // Other news of the share comes, and it still says so.
    o.shell(|s, _, _| s.client.pretend_switching(ShareSlot::First, None));
    o.run_jobs();
    assert_eq!(note(&mut o).as_deref(), Some(said));

    // The next try takes it away, and calling one off says nothing.
    call.refuse_switch(ShareError::Cancelled);
    picks(&mut o, ShareSlot::First, BUDGET);
    catch_up(&mut o, &mut call);
    assert_eq!(yours(&mut o)[0], SCREEN);
    assert_eq!(note(&mut o), None);
}

#[gpui::test]
fn each_switch_says_anew_whether_others_see_yapp(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    share_is(&mut o, NOTES);
    let says = |o: &mut Opened<'_>| {
        o.cx.run_until_parked();
        let tree = tree(o.cx);
        tree.has("Status", VISIBLE)
    };
    assert!(!says(&mut o), "a window");
    for (screen, seen) in [(1, true), (2, false), (3, true)] {
        call.switch_to(ShareStarted {
            shows_this_app: seen,
            leaves_app_out: !seen,
            ..ShareStarted::default()
        });
        picks(&mut o, ShareSlot::First, ShareTarget::Screen(screen));
        catch_up(&mut o, &mut call);
        assert_eq!(says(&mut o), seen, "screen {screen}");
    }
    picks(&mut o, ShareSlot::First, BUDGET);
    catch_up(&mut o, &mut call);
    assert!(!says(&mut o), "a window again");
}

#[gpui::test]
fn the_line_says_that_another_is_on_its_way(cx: &mut TestAppContext) {
    let (mut o, _call) = can_share(cx, YourCamera::Off);
    share_is(&mut o, SCREEN);
    for (to, words) in [
        (ShareTarget::SystemPicker, "Choose what to show instead"),
        (BUDGET, "Switching to another screen or window…"),
    ] {
        o.shell(|s, _, _| s.client.pretend_switching(ShareSlot::First, Some(to)));
        o.run_jobs();
        o.cx.run_until_parked();
        let tree = tree(o.cx);
        let mut labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
        assert!(
            labels.any(|label| label.contains(words)),
            "{words}: {:#?}",
            tree.nodes
        );
        assert!(!tree.has("Button", SWITCH));
    }
}

#[gpui::test]
fn the_line_stays_one_line_with_the_button(cx: &mut TestAppContext) {
    let (mut o, _call) = can_share(cx, YourCamera::Off);
    both_on(&mut o);
    elsewhere(&mut o);
    for wide in [1440.0, 1100.0, 720.0, 560.0] {
        o.cx.simulate_resize(size(px(wide), px(500.0)));
        o.cx.run_until_parked();
        let bar = o.cx.debug_bounds("sharing-bar").expect("the line");
        assert!(
            bar.size.height <= px(crate::theme::LAYOUT.header_height),
            "{wide} wide: {bar:?}"
        );
        for button in ["sharing-switch", "sharing-more", "sharing-stop"] {
            let button = o.cx.debug_bounds(button).expect(button);
            assert!(button.left() >= bar.left() && button.right() <= bar.right());
        }
    }
}

/// Picks `name` on a tab of the app's picker, as you do: `switching`, nothing is picked
/// before.
fn picks_there(o: &mut Opened<'_>, tab: &'static str, name: &str, switching: bool) {
    o.run_jobs();
    if switching {
        o.cx.run_until_parked();
        let tab = o.cx.debug_bounds(tab).expect("the tab");
        o.cx.simulate_click(tab.center(), Default::default());
    }
    let is_picked = |o: &mut Opened<'_>| {
        o.cx.run_until_parked();
        tree(o.cx).labelled(name).toggled.as_deref() == Some("True")
    };
    for _ in 0..3 {
        if !is_picked(o) {
            o.cx.simulate_keystrokes("down");
        }
    }
    assert!(is_picked(o), "{name}");
    o.cx.simulate_keystrokes("enter");
    o.cx.run_until_parked();
}

/// What the picker marks as shared now.
fn marked(o: &mut Opened<'_>, slot: ShareSlot) -> Vec<String> {
    o.shell(|s, window, cx| s.switch_share(slot, window, cx));
    o.run_jobs();
    o.cx.run_until_parked();
    let shown = tree(o.cx);
    let rows = shown.with_role("RadioButton").into_iter();
    let mut marked: Vec<_> = rows
        .filter_map(|row| row.label.as_deref()?.strip_suffix(", shared now"))
        .map(str::to_owned)
        .collect();
    marked.sort();
    o.shell(|s, window, cx| s.close_modal(window, cx));
    marked
}

/// The line, its menu, the tile and the picker name the same thing, whatever comes after what.
#[gpui::test]
fn everything_names_the_same_after_a_start_and_after_each_switch(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    o.shell(|s, _, _| s.client.pretend_server_lets_two_share(true));
    // Where it is in the picker, how the picker calls it, and how the line does.
    let (screens, windows) = ("share-tab-0", "share-tab-1");
    let one = (screens, "Screen 1", "Screen 1");
    let two = (screens, "Screen 2", "Screen 2");
    let notes = (windows, "Notes", "“Notes”");
    // The first ends on Screen 1, which the second can't show then.
    let turns = [vec![two, notes, one, notes, one], vec![two, notes, two]];
    for (slot, turns) in ShareSlot::BOTH.into_iter().zip(turns) {
        for (nth, (tab, name, in_line)) in turns.into_iter().enumerate() {
            let switching = nth > 0;
            o.shell(|s, window, cx| match (switching, slot) {
                (true, _) => s.switch_share(slot, window, cx),
                (false, ShareSlot::First) => s.share_from_keys(window, cx),
                (false, ShareSlot::Second) => s.share_another(window, cx),
            });
            picks_there(&mut o, tab, name, switching);
            let says = |o: &mut Opened<'_>, when: &str| {
                let (line, ends, tile) = o.shell(|s, _, _| {
                    let sign = s.your_sign().expect("you share");
                    let id = TileId::Share(ShareId::new(s.client.user_id(), slot));
                    let ends: Vec<_> = sign.ends.into_iter().map(|end| end.words).collect();
                    (sign.line, ends, s.brings(id).expect("its tile").name)
                });
                assert!(line.contains(in_line), "{when}: {line}, not {in_line}");
                let end = format!("Stop sharing {in_line}");
                assert!(ends.contains(&end), "{when}: {ends:?}, not {end}");
                let kind = match name {
                    "Notes" => "window",
                    _ => "screen",
                };
                assert!(tile.ends_with(kind), "{when}: {tile}, not a {kind}");
            };
            // It's on, and the app hasn't heard of it yet.
            call.catch_up();
            says(&mut o, "at once");
            o.run_jobs();
            says(&mut o, "once it heard");
            // And what the first shows, where that's on the same tab.
            let mut shared = vec![name];
            if slot.is_second() && name == "Screen 2" {
                shared.insert(0, "Screen 1");
            }
            assert_eq!(marked(&mut o, slot), shared, "{slot:?} {nth}");
        }
    }
    let line = o.shell(|s, _, _| s.your_sign().expect("you share").line);
    assert!(
        line.starts_with("Sharing Screen 1 and Screen 2 in "),
        "{line}"
    );
}

/// It was given up, and came just then after all.
#[gpui::test]
fn one_that_came_after_it_was_given_up_has_its_name(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    share_is(&mut o, SCREEN);
    call.refuse_switch(ShareError::Failed("it took too long".into()));
    picks(&mut o, ShareSlot::First, BUDGET);
    catch_up(&mut o, &mut call);
    share_is(&mut o, ScreenShare::On(BUDGET));
    let line = o.shell(|s, _, _| s.your_sign().expect("you share").line);
    assert!(line.starts_with("Sharing “Budget” in "), "{line}");
    assert_eq!(note(&mut o), None, "nothing failed");
}

/// The line's Stop is for all you share, a program's sound too.
#[gpui::test]
fn stop_in_the_line_ends_a_programs_sound_too(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    share_is(&mut o, SCREEN);
    o.shell(|s, _, cx| {
        s.client.pretend_only_sound(OnlySound::On {
            of: ProgramSound::new(3, "Player"),
            silenced: false,
            unheard: None,
        });
        s.on_event(Some(ClientEvent::ShareChanged), cx);
    });
    o.cx.run_until_parked();
    // A sound has no tile, so the line is there beside your screen's too.
    let button = o.cx.debug_bounds("sharing-stop").expect("the button");
    o.cx.simulate_click(button.center(), Default::default());
    o.cx.simulate_keystrokes("end enter");
    catch_up(&mut o, &mut call);
    assert!(yours(&mut o)[0].target().is_none());
    assert!(o.shell(|s, _, _| s.client.only_sound().of().is_none()));
}

/// In the system's picker, what's shared before and after a switch reads the same.
const PICKED: ShareTarget = ShareTarget::SystemPicker;

/// You picked a minimized window, say: no picture of it comes.
#[gpui::test]
fn one_from_the_systems_picker_that_never_came_says_so(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    share_is(&mut o, ScreenShare::On(PICKED));
    call.refuse_switch(ShareError::Failed("no picture of it came".into()));
    o.shell(|s, _, cx| s.start_switch(ShareSlot::First, PICKED, None, false, cx));
    catch_up(&mut o, &mut call);
    let says = "Couldn't switch: no picture of it came. Others still see what you shared before.";
    assert_eq!(note(&mut o).as_deref(), Some(says));
    // News of something else about it leaves that there.
    o.shell(|s, _, cx| s.on_event(Some(ClientEvent::ShareChanged), cx));
    assert_eq!(note(&mut o).as_deref(), Some(says));
    // It came after all, late.
    share_is(&mut o, ScreenShare::On(PICKED));
    assert_eq!(note(&mut o), None);
    // And the next one goes well.
    o.shell(|s, _, cx| s.start_switch(ShareSlot::First, PICKED, None, false, cx));
    catch_up(&mut o, &mut call);
    assert_eq!(note(&mut o), None);
}

/// Its window closes while the picker is open, and you pick another all the same.
#[gpui::test]
fn switching_a_share_that_ended_meanwhile_says_so(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    share_is(&mut o, NOTES);
    let closed = ScreenShare::Stopped(ShareStop::SourceClosed);
    share_is(&mut o, closed.clone());
    let why = note(&mut o).expect("why it stopped");
    assert!(why.contains("the window closed"), "{why}");
    picks(&mut o, ShareSlot::First, BUDGET);
    catch_up(&mut o, &mut call);
    assert_eq!(note(&mut o), Some(why), "it stays");
    assert_eq!(yours(&mut o)[0], closed);

    // You closed that note, and pick then.
    o.shell(|s, _, _| s.follows_share(ShareSlot::First).note = None);
    picks(&mut o, ShareSlot::First, BUDGET);
    catch_up(&mut o, &mut call);
    let said = "Your share had already stopped. Share again.";
    assert_eq!(note(&mut o).as_deref(), Some(said));
}
