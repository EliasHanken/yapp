//! What's shown of a job as it goes on, and how it gets there.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    Context, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext,
    VisualTestContext, Window, div, px, size,
};

use super::*;
use crate::a11y_tree;
use crate::ball::State;
use crate::motion::frames::{frame, until_still};

/// What moved on one frame, and where it was.
type Frame = Vec<(String, [f32; 2])>;

thread_local! {
    /// Where the things that move were at each frame.
    pub(super) static DRAWN: RefCell<Vec<Frame>> = const { RefCell::new(Vec::new()) };
}

struct Alone {
    work: Option<Rc<RefCell<Work>>>,
    pressed: Rc<RefCell<Vec<Press>>>,
}

impl Render for Alone {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::load(true);
        let pressed = self.pressed.clone();
        let work = self.work.clone().map(|work| AtWork {
            id: "work".into(),
            work,
            ball: BALL,
            ground: theme.colors.bg,
            theme,
            on_press: Rc::new(move |press, _, _| pressed.borrow_mut().push(press)),
        });
        div().size_full().pl(px(60.0)).pt(px(40.0)).children(work)
    }
}

const BALL: Ball = Ball {
    middle: [-30.0, -12.0],
    half: 18.0,
};

struct Shown<'a> {
    view: gpui::Entity<Alone>,
    cx: &'a mut VisualTestContext,
}

fn shown(cx: &mut TestAppContext, wide: f32) -> Shown<'_> {
    let (view, cx) = cx.add_window_view(|_, _| Alone {
        work: None,
        pressed: Rc::default(),
    });
    cx.update(|window, _| window.activate_window());
    cx.simulate_resize(size(px(wide), px(900.0)));
    Shown { view, cx }
}

impl Shown<'_> {
    fn say(&mut self, says: Says) {
        self.view.update(self.cx, |view, cx| {
            let now = cx.background_executor().now();
            match &view.work {
                Some(work) => work.borrow_mut().say(says, now),
                None => view.work = Some(Rc::new(RefCell::new(Work::new(says, now)))),
            }
            cx.notify();
        });
        self.cx.run_until_parked();
    }

    /// Draws the next `n` frames, whether anything asks for them or not, and gives back where all
    /// was on each.
    fn frames(&mut self, n: usize) -> Vec<HashMap<String, [f32; 2]>> {
        DRAWN.take();
        for _ in 0..n {
            self.view.update(self.cx, |_, cx| cx.notify());
            frame(self.cx);
        }
        DRAWN
            .take()
            .into_iter()
            .map(|at| at.into_iter().collect())
            .collect()
    }

    fn labels(&mut self) -> Vec<String> {
        let tree = a11y_tree::tree(self.cx);
        let all = ["ListItem", "Button", "Heading", "Status", "Note", "Image"];
        let named = all.iter().flat_map(|role| tree.with_role(role));
        named.filter_map(|item| item.label.clone()).collect()
    }

    fn has(&mut self, label: &str) -> bool {
        self.labels().iter().any(|said| said == label)
    }

    fn is_drawn(&mut self, selector: &'static str) -> bool {
        self.cx.debug_bounds(selector).is_some()
    }
}

fn step(n: usize, is: Is) -> Step {
    Step {
        key: format!("step-{n}"),
        name: format!("Do {n}"),
        is,
        by: None,
        count: None,
        round: None,
    }
}

/// The first `done` steps are done, and the next is under way.
fn steps(done: usize) -> Vec<Step> {
    let past = (1..=done).map(|n| step(n, Is::Done));
    past.chain([step(done + 1, Is::Going)]).collect()
}

fn says(stands: Stands, steps: Vec<Step>) -> Says {
    let done = steps.iter().filter(|step| step.is == Is::Done).count() as u32;
    Says {
        stands,
        head: (None, "Do it".into()),
        agent: "Atlas".into(),
        helpers: crate::ball::Pattern::Even,
        who: "Liftbook".into(),
        has_page: true,
        far: Some((done, 9)),
        steps,
        question: None,
        made: None,
        foot: String::new(),
        sentence: None,
        not_checked: None,
    }
}

fn made() -> Made {
    let dots = image::RgbaImage::new(30, 60);
    Made {
        name: "Liftbook".into(),
        says: Some("The first screen".into()),
        picture: Some(Picture {
            image: Arc::new(crate::avatar::render_image(vec![image::Frame::new(dots)])),
            id: 1,
        }),
        more: None,
    }
}

fn apart([a, b]: [f32; 2], [x, y]: [f32; 2]) -> f32 {
    (a - x).hypot(b - y)
}

#[gpui::test]
fn what_stands_already_is_there_at_once_and_a_new_step_comes_from_the_ball(
    cx: &mut TestAppContext,
) {
    let mut s = shown(cx, 1000.0);
    s.say(says(Stands::Going, steps(1)));
    let at = s.frames(20);
    let all = |key: &str| at.iter().all(|now| now[key] == at[0][key]);
    assert!(all("node step-1") && all("node step-2"), "nothing came");
    s.say(says(Stands::Going, steps(2)));
    let at = s.frames(90);
    let came: Vec<[f32; 2]> = at
        .iter()
        .filter_map(|now| now.get("node step-3").copied())
        .collect();
    assert!(
        apart(came[0], BALL.middle) < 30.0,
        "from the ball: {:?}",
        came[0]
    );
    assert!(
        came.last().unwrap()[1] > BALL.middle[1] + 60.0,
        "to its place"
    );
}

/// Whatever is said and whenever, everything goes on from where it is.
#[gpui::test]
fn nothing_jumps(cx: &mut TestAppContext) {
    let mut s = shown(cx, 1000.0);
    let helped = |mut all: Vec<Step>| {
        all.last_mut().unwrap().by = Some(1);
        all
    };
    let mut fails = steps(4);
    fails[4].is = Is::Failed;
    let mut round = fails.clone();
    round.push(Step {
        round: Some("step-5".into()),
        ..step(6, Is::Going)
    });
    let mut waits = says(Stands::Waits, steps(3));
    waits.question = Some(Question {
        asks: "Waiting for your yes".into(),
        place: None,
    });
    let mut done = says(Stands::Done, (1..8).map(|n| step(n, Is::Done)).collect());
    done.made = Some(made());
    let story = [
        says(Stands::Going, steps(0)),
        says(Stands::Going, steps(1)),
        says(Stands::Going, helped(steps(2))),
        waits,
        says(Stands::Going, fails),
        says(Stands::Going, round),
        done,
    ];
    for says in story {
        s.say(says);
        // The next one comes while this one is still on its way.
        let at = s.frames(14);
        for two in at.windows(2) {
            for (what, now) in &two[1] {
                if let Some(before) = two[0].get(what) {
                    let far = apart(*before, *now);
                    // The card has the whole width to go, as in the first demo.
                    let most = if what == "card" { 80.0 } else { 45.0 };
                    assert!(far < most, "{what} jumped {far} points");
                }
            }
        }
    }
}

#[gpui::test]
fn older_steps_gather_and_open_again(cx: &mut TestAppContext) {
    let mut s = shown(cx, 1000.0);
    s.say(says(Stands::Going, steps(5)));
    s.frames(60);
    assert!(s.has("3 steps done"), "{:?}", s.labels());
    assert!(s.has("Do 6, going on") && s.has("Do 5, done") && s.has("Do 4, done"));
    assert!(!s.has("Do 3, done"), "it lies with the others");
    let at =
        s.cx.debug_bounds("work-steps")
            .expect("the line of those that are done");
    s.cx.simulate_click(at.center(), gpui::Modifiers::default());
    let pressed = s.view.update(s.cx, |view, _| view.pressed.take());
    assert_eq!(pressed, [Press::Steps]);
    s.view.update(s.cx, |view, cx| {
        let now = cx.background_executor().now();
        view.work.as_ref().unwrap().borrow_mut().turn_steps(now);
        cx.notify();
    });
    s.frames(60);
    assert!(s.has("Do 1, done") && s.has("Only the last ones"));
}

/// An agent that plans anew: what it dropped goes, and the rest stays what it was.
#[gpui::test]
fn a_plan_that_changes_keeps_what_it_keeps(cx: &mut TestAppContext) {
    let mut s = shown(cx, 1000.0);
    s.say(says(Stands::Going, steps(2)));
    s.frames(10);
    let changed = vec![step(1, Is::Done), step(7, Is::Done), step(3, Is::Going)];
    s.say(says(Stands::Going, changed));
    let at = s.frames(90);
    assert!(
        at[0].contains_key("node step-2"),
        "it leaves, and isn't just gone"
    );
    assert!(!s.has("Do 2, done"));
    assert!(s.has("Do 1, done") && s.has("Do 7, done") && s.has("Do 3, going on"));
}

#[gpui::test]
fn a_step_that_failed_stays_in_sight_and_isnt_done(cx: &mut TestAppContext) {
    let mut s = shown(cx, 1000.0);
    let mut all = steps(5);
    all[1].is = Is::Failed;
    all[2].round = Some("step-2".into());
    s.say(says(Stands::Going, all));
    s.frames(60);
    assert!(s.has("Do 2, didn't work"));
    assert!(s.has("2 steps done"), "{:?}", s.labels());
}

#[gpui::test]
fn helpers_have_their_lane_and_their_numbers(cx: &mut TestAppContext) {
    let mut s = shown(cx, 1000.0);
    let mut all = steps(2);
    all[1].by = Some(1);
    s.say(says(Stands::Going, all.clone()));
    let at = s.frames(60);
    let now = at.last().unwrap();
    assert_eq!(now["node step-3"][0], BALL.middle[0]);
    assert!(now["node step-2"][0] > 0.0);
    assert!(
        s.has("Do 2, done"),
        "one alone needs no number at each step"
    );
    all[0].by = Some(3);
    s.say(says(Stands::Going, all));
    s.frames(60);
    assert!(s.has("Do 2, done, Helper 1") && s.has("Do 1, done, Helper 3"));
}

/// As in the demo their ball stays when they're done, and waits. Then it's at rest too.
#[gpui::test]
fn helpers_that_are_done_wait_for_the_agent(cx: &mut TestAppContext) {
    let mut s = shown(cx, 1000.0);
    let mut all = steps(2);
    all[2].by = Some(1);
    let does = |s: &mut Shown<'_>, stands, all: &[Step]| {
        s.say(says(stands, all.to_vec()));
        let now = s.frames(60).pop().unwrap();
        assert!(now.contains_key("helpers"), "it stays");
        let work = s.view.read_with(s.cx, |view, _| view.work.clone());
        work.unwrap().borrow().helpers_do()
    };
    assert_eq!(does(&mut s, Stands::Going, &all), State::Working);
    all[2].is = Is::Done;
    all.push(step(4, Is::Going));
    assert_eq!(does(&mut s, Stands::Going, &all), State::Waiting);
    assert!(!s.labels().iter().any(|label| label.contains("elper")));
    all[3].is = Is::Done;
    assert_eq!(does(&mut s, Stands::Waits, &all), State::Waiting);
    until_still(s.cx);
    assert_eq!(does(&mut s, Stands::Done, &all), State::Finished);
}

/// Of two that do the same, one is as wide as the window lets it, and the other as wide as it is.
#[gpui::test]
fn the_card_is_what_the_picture_was(cx: &mut TestAppContext) {
    for wide in [1600.0, 520.0] {
        let mut s = shown(cx, wide);
        let mut going = says(Stands::Going, steps(3));
        going.made = Some(made());
        s.say(going.clone());
        s.frames(60);
        let picture = s.cx.debug_bounds("work-picture").expect("the picture");
        let end = f32::from(picture.right());
        assert!(end <= wide, "{end} in {wide}");
        assert!(end < 60.0 + 860.0, "it stays beside the steps: {end}");
        let mut done = says(Stands::Done, (1..5).map(|n| step(n, Is::Done)).collect());
        done.made = going.made;
        done.foot = "Done in 24 minutes, 4 steps".into();
        s.say(done);
        s.frames(120);
        let card = s.cx.debug_bounds("work-open").expect("it can be opened");
        assert!(f32::from(card.right()) < wide);
        assert!(
            s.has("Liftbook. Done in 24 minutes, 4 steps. Steps"),
            "{:?}",
            s.labels()
        );
        assert!(!s.has("Do 4, done"), "the steps lie under the card");
    }
}

/// It draws only while something moves. A ring that turns is as slow as the ball, and with less
/// motion everything is where it goes at once.
#[gpui::test]
fn it_rests(cx: &mut TestAppContext) {
    for less in [false, true] {
        let mut s = shown(cx, 1000.0);
        s.cx.update(|_, cx| cx.set_reduce_motion(less));
        let still = |done: usize| says(Stands::Quiet, steps(done));
        s.say(still(2));
        s.frames(3);
        s.say(still(4));
        let at = s.frames(90);
        let came: Vec<[f32; 2]> = at
            .iter()
            .filter_map(|now| now.get("node step-5").copied())
            .collect();
        let moved = came.windows(2).filter(|two| two[0] != two[1]).count();
        assert_eq!(moved > 5, !less, "{moved} frames");
        let due = s.view.update(s.cx, |view, cx| {
            let now = cx.background_executor().now();
            view.work.as_ref().unwrap().borrow().due(now)
        });
        assert_eq!(due, None, "nothing moves any more");
        s.say(says(Stands::Going, steps(4)));
        s.frames(90);
        let wait = s.view.update(s.cx, |view, cx| {
            let now = cx.background_executor().now();
            view.work
                .as_ref()
                .unwrap()
                .borrow()
                .due(now)
                .map(|due| due - now)
        });
        match less {
            true => assert_eq!(wait, None),
            false => assert!(wait.unwrap() > Duration::from_millis(30), "{wait:?}"),
        }
    }
}

/// Without a page there's the word, and no place for what isn't known.
#[gpui::test]
fn a_word_alone_has_nothing_under_it(cx: &mut TestAppContext) {
    let mut s = shown(cx, 1000.0);
    s.say(Says {
        has_page: false,
        far: None,
        who: String::new(),
        head: (None, "Thinking".into()),
        ..says(Stands::Going, Vec::new())
    });
    s.frames(5);
    assert_eq!(s.labels(), ["Thinking", "Atlas is at work"]);
    assert!(!s.is_drawn("work-job") && !s.is_drawn("work-steps"));
}

/// What came of it is read first, and under that stands who did which step, in one piece.
#[gpui::test]
fn what_stopped_says_why_over_its_steps(cx: &mut TestAppContext) {
    let mut s = shown(cx, 1000.0);
    let mut all = steps(6);
    all.last_mut().unwrap().by = Some(1);
    s.say(says(Stands::Going, all.clone()));
    s.frames(60);
    all.last_mut().unwrap().is = Is::Stopped;
    let mut ended = says(Stands::Ended { trouble: true }, all);
    ended.sentence = Some("It came no further than this.".into());
    s.say(ended);
    let at = s.frames(60);
    let now = at.last().unwrap();
    let words = s.cx.debug_bounds("work-sentence").expect("the words");
    let under = f32::from(words.bottom()) - 40.0;
    let (helpers, step) = (now["helpers"][1], now["node step-7"][1]);
    assert!(
        under < helpers && helpers < step,
        "{under} {helpers} {step}"
    );
}

/// Something small may be made without a step or a picture: the card is its words, and a picture
/// that comes later makes room for itself.
#[gpui::test]
fn a_card_without_steps_or_a_picture_is_low(cx: &mut TestAppContext) {
    let mut s = shown(cx, 1000.0);
    let mut done = says(Stands::Done, Vec::new());
    done.far = None;
    done.foot = "Done in 1 minute".into();
    done.sentence = Some("It's on its page.".into());
    done.made = Some(Made {
        picture: None,
        ..made()
    });
    s.say(done.clone());
    s.frames(60);
    assert!(s.has("Liftbook. Done in 1 minute"), "{:?}", s.labels());
    assert!(!s.is_drawn("work-card-steps"), "there are none to open");
    let words = |s: &mut Shown<'_>| f32::from(s.cx.debug_bounds("work-sentence").unwrap().top());
    let low = words(&mut s);
    assert!(low - 40.0 < 90.0, "nothing empty is over them: {low}");
    done.made = Some(made());
    s.say(done);
    s.frames(60);
    assert!(s.is_drawn("work-picture"));
    assert!(words(&mut s) > low + 150.0);
}

/// Helpers at several steps at once, one of which is put back and one tried again, as an agent's
/// program tells it: each row goes on from where it is, also while it's still on its way out.
#[gpui::test]
fn a_step_can_go_back_and_be_tried_again(cx: &mut TestAppContext) {
    let by = |n, helper, is| Step {
        by: Some(helper),
        ..step(n, is)
    };
    let both = vec![step(1, Is::Done), by(2, 1, Is::Going), by(3, 2, Is::Going)];
    let mut one_back = both.clone();
    one_back.pop();
    let mut fails = both.clone();
    fails[1].is = Is::Failed;
    let mut s = shown(cx, 1000.0);
    s.say(says(Stands::Going, both.clone()));
    s.frames(60);
    for (now, is) in [
        (&one_back, "going on"),
        (&both, "going on"),
        (&fails, "didn't work"),
        (&both, "going on"),
    ] {
        s.say(says(Stands::Going, now.clone()));
        for two in s.frames(8).windows(2) {
            for (what, now) in &two[1] {
                let far = two[0].get(what).map_or(0.0, |was| apart(*was, *now));
                assert!(far < 45.0, "{what} jumped {far} points");
            }
        }
        assert!(s.has(&format!("Do 2, {is}, Helper 1")) || s.has(&format!("Do 2, {is}")));
    }
    s.frames(60);
    assert!(s.has("Do 2, going on, Helper 1") && s.has("Do 3, going on, Helper 2"));
    assert!(
        s.has("1 of 9 steps done. Liftbook. Open its page"),
        "{:?}",
        s.labels()
    );
}
