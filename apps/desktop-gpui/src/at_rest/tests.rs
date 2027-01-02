//! That [`wrongs`](super::wrongs) catches what it's for, and says who it was.

use gpui::{AnimationExt as _, InteractiveElement as _, TestAppContext};

use super::*;
use crate::motion::SMALL;
use crate::wake::{Wake, again, rings};

const A_SECOND: Duration = Duration::from_secs(1);

/// Something that never comes to rest, in one of the ways there are.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    Frames,
    /// Asked for past [`again`].
    Untold,
    Wakes,
    /// A spring that's a new one in each frame.
    Springs,
    Clock,
    /// A clock that says so.
    Rings,
}

struct Faulty {
    is: Fault,
    wake: Wake,
    nth: usize,
    _clock: Option<gpui::Task<()>>,
}

impl Faulty {
    fn new(is: Fault, cx: &mut Context<Self>) -> Self {
        let clock = matches!(is, Fault::Clock | Fault::Rings).then(|| ticks(is, cx));
        Faulty {
            is,
            wake: Wake::default(),
            nth: 0,
            _clock: clock,
        }
    }
}

fn ticks(is: Fault, cx: &mut Context<Faulty>) -> gpui::Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(A_SECOND).await;
            if is == Fault::Rings {
                rings();
            }
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                return;
            }
        }
    })
}

impl Render for Faulty {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.nth += 1;
        match self.is {
            Fault::Frames => again(window),
            Fault::Untold => window.request_animation_frame(),
            Fault::Wakes => {
                let due = cx.background_executor().now() + A_SECOND;
                self.wake.at(due, window, cx);
            }
            Fault::None | Fault::Springs | Fault::Clock | Fault::Rings => {}
        }
        let id = match self.is {
            Fault::Springs => self.nth,
            _ => 0,
        };
        div().child(div().id("one").with_spring(id, SMALL.once(), |one, _| one))
    }
}

fn faults(cx: &mut TestAppContext, is: Fault, may: &[May]) -> Vec<String> {
    let (view, cx) = cx.add_window_view(|_, cx| Faulty::new(is, cx));
    watch(&view, cx);
    let found = super::wrongs(cx, "a page", may);
    // Or its clocks would go on in the next one's time.
    cx.update(|window, _| window.remove_window());
    found
}

#[gpui::test]
fn what_comes_to_rest_is_fine(cx: &mut TestAppContext) {
    assert_eq!(faults(cx, Fault::None, &[]), Vec::<String>::new());
}

#[gpui::test]
fn what_keeps_drawing_is_named(cx: &mut TestAppContext) {
    for (is, name, often) in [
        (Fault::Frames, "src/at_rest/tests.rs:", "300 times in 5"),
        (Fault::Untold, "isn't told", "300 times in 5"),
        (Fault::Wakes, "src/at_rest/tests.rs:", "60 times in 60"),
        (Fault::Springs, "a spring of ", "300 times in 5"),
        (Fault::Rings, "src/at_rest/tests.rs:", "60 times in 60"),
        (Fault::Clock, "", "60 times in 60"),
    ] {
        let wrong = faults(cx, is, &[]).join("\n");
        assert!(wrong.starts_with("a page: at rest"), "{wrong}");
        assert!(wrong.contains(name) && wrong.contains(often), "{wrong}");
        if is == Fault::Clock {
            // By its function or its file, if this computer's stack has them.
            let names = ["at_rest::tests::ticks", "src/at_rest/tests.rs:", STRANGER];
            assert!(names.iter().any(|name| wrong.contains(name)), "{wrong}");
        }
    }
}

/// A clock nobody knows, as the stacks of a Mac and of Linux have it, and one of GPUI's own.
#[test]
fn a_clock_is_found_in_each_systems_stack() {
    let above = "  26: <gpui::app::App>::flush_effects
  29: update_entity<yapp_gpui::page::Page, (), yapp_gpui::page::ticks::{closure#0}>
             at /cargo/registry/src/gpui-0.3.0/src/app.rs:3675:14
";
    let under = "  38: <gpui_scheduler::test_scheduler::TestScheduler>::step
  42: yapp_gpui::page::tests::it_ticks
             at ./src/page/tests.rs:9:1
";
    for (frame, name) in [
        (
            "  32: yapp_gpui::page::ticks::{closure#0}\n",
            "yapp_gpui::page::ticks",
        ),
        (
            "  32: {async_closure#0}\n             at ./src/page.rs:47:21\n",
            "./src/page.rs:47:21",
        ),
        (
            "  32: async_block$0\n             at .\\src\\page.rs:47\n",
            "./src/page.rs:47",
        ),
    ] {
        assert_eq!(drawn_by(&format!("{above}{frame}{under}")), name);
    }
    let nobody = drawn_by(&format!("{above}{under}"));
    assert!(nobody.starts_with(STRANGER), "{nobody}");
    assert!(nobody.contains("app.rs:3675:14"), "the top of it: {nobody}");
    assert!(drawn_by("").starts_with(STRANGER));
}

#[gpui::test]
fn what_may_draw_may_only_as_often(cx: &mut TestAppContext) {
    let may = |who, a_second| May {
        who,
        a_second,
        why: "it has to",
    };
    let here = "at_rest/tests.rs";
    let mut wrong = |is, may| faults(cx, is, &[may]);
    assert_eq!(wrong(Fault::Wakes, may(here, 1.0)), Vec::<String>::new());
    let often = wrong(Fault::Wakes, may(here, 0.5));
    assert!(often[0].contains("It may 0.5 times"), "{often:?}");
    let other = wrong(Fault::Wakes, may("ball.rs", 1.0));
    assert_eq!(other.len(), 2, "{other:?}");
    let never = wrong(Fault::None, may(here, 1.0));
    assert!(never[0].contains("take it off the list"), "{never:?}");
}
