//! A sound that's half made isn't lost by leaving Run or its page, whichever way: that asks
//! once, and Enter keeps it.

use gpui::{Modifiers, point, px};

use super::*;

const ASKS: &str = "Discard this sound?";

fn begin(run: &mut RunPanel, cx: &mut Context<RunPanel>) {
    let sounds = run.setup.sounds.clone().expect("theirs");
    sounds.update(cx, |page, cx| sounds::tests::fill_in(page, true, cx));
}

fn leave(o: &mut Opened<'_>, way: &str) {
    match way {
        // Its entry in the list and the arrow back: both are called that.
        "Sounds" => {
            o.tab_to(way);
            o.press("enter");
        }
        "the other Sounds" => {
            o.tab_to("Sounds");
            o.tab_to("Sounds");
            o.press("enter");
        }
        "a click outside" => {
            let outside = point(px(3.0), px(3.0));
            o.cx.simulate_click(outside, Modifiers::none());
        }
        "Cancel" | "Roles" => {
            o.tab_to(way);
            o.press("enter");
        }
        keys => o.cx.simulate_keystrokes(keys),
    }
    o.cx.run_until_parked();
}

#[gpui::test]
fn every_way_out_asks_once(cx: &mut TestAppContext) {
    let mut o = shell(cx, Role::Owner);
    for (way, closes) in [
        ("Cancel", false),
        ("Sounds", false),
        ("the other Sounds", false),
        ("Roles", false),
        ("escape", true),
        ("cmd-,", true),
        ("a click outside", true),
    ] {
        let run = o.shell(|s, window, cx| {
            let run = s.open_run(0, RunPage::Sounds, window, cx).expect("yours");
            run.update(cx, begin);
            run
        });
        o.cx.run_until_parked();
        let begun =
            |o: &mut Opened<'_>| run.read_with(o.cx, |run, cx| run.inner_page(cx).is_some());
        leave(&mut o, way);
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(tree.buttons_in(ASKS), ["Keep it", "Discard"], "{way}");
        o.cx.simulate_keystrokes("enter");
        assert!(begun(&mut o), "{way}: kept");
        assert!(o.shell(|s, _, _| s.run_panel().is_some()), "{way}: kept");
        leave(&mut o, way);
        o.tab_to("Discard");
        o.press("enter");
        o.cx.run_until_parked();
        // On its own page too, for who comes back to that.
        run.update(o.cx, |run, cx| run.select_tab(RunPage::Sounds, cx));
        assert!(!begun(&mut o), "{way}: gone");
        assert_eq!(o.shell(|s, _, _| s.run_panel().is_none()), closes, "{way}");
        if !closes {
            o.shell(|s, window, cx| s.close_modal(window, cx));
        }
    }
}
