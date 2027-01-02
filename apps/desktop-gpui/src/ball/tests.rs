use std::cell::Cell;
use std::time::{Duration, Instant};

use gpui::{
    Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext,
    VisualTestContext, Window, div, px,
};

use super::course::{Course, DONE, Pace, SHOWN};
use super::orbs::Form;
use super::{Dot, Pattern, State, ball, many, movement};
use crate::theme::Theme;

thread_local! {
    /// What the ball that was drawn last showed.
    pub(crate) static SHOWS: Cell<Option<State>> = const { Cell::new(None) };
}

const SMALL: f32 = 20.0;
const FRAME: Duration = Duration::from_micros(16_667);

fn small(pattern: Pattern) -> Form {
    Form::new(pattern, many(SMALL))
}

fn dots(state: State, form: &Form, t: f64) -> Vec<Dot> {
    (0..form.n).map(movement(state, form, t)).collect()
}

/// The furthest a dot that can be seen went between two frames, and the most one's light
/// changed.
fn changed(before: &[Dot], now: &[Dot]) -> (f32, f32) {
    before
        .iter()
        .zip(now)
        .fold((0.0, 0.0), |(far, lit), (a, b)| {
            let went = (a.at[0] - b.at[0]).hypot(a.at[1] - b.at[1]);
            let seen = a.light.min(b.light) > 0.05;
            (
                if seen { went.max(far) } else { far },
                (a.light - b.light).abs().max(lit),
            )
        })
}

#[test]
fn nothing_jumps_while_it_does_one_thing() {
    let form = small(Pattern::Even);
    for state in State::ALL {
        // From the start, and after three days.
        for from in [0.0, 259_200.0] {
            let mut before = dots(state, &form, from);
            for step in 1..240 * 15 {
                let t = from + f64::from(step) / 240.0;
                let now = dots(state, &form, t);
                let (far, lit) = changed(&before, &now);
                assert!(far < 0.08, "{state:?} at {t}: a dot went {far}");
                assert!(lit < 0.3, "{state:?} at {t}: light changed by {lit}");
                before = now;
            }
        }
    }
}

/// From any state to any other, also halfway to a third.
#[test]
fn nothing_jumps_on_the_way_to_another() {
    let form = small(Pattern::Clumps);
    let mut now = Instant::now();
    let mut course = Course::new(Some(State::Idle), now);
    let mut before: Vec<Dot> = course.dots(&form).collect();
    for from in State::ALL {
        for to in State::ALL {
            for (state, frames) in [(from, 45), (to, 8)] {
                for _ in 0..frames {
                    now += FRAME;
                    course.go_on(Some(state), now, Pace::Moves);
                    let dots: Vec<Dot> = course.dots(&form).collect();
                    let (far, _) = changed(&before, &dots);
                    assert!(far < 0.5, "{from:?} to {to:?}: a dot went {far}");
                    before = dots;
                }
            }
        }
    }
}

/// How much of the ball is seen: each dot's surface by its light.
fn ink(dots: &[Dot]) -> f32 {
    dots.iter().map(|dot| dot.size.powi(2) * dot.light).sum()
}

fn wide(dots: &[Dot], axis: usize) -> f32 {
    let seen = || dots.iter().filter(|d| d.light > 0.2).map(|d| d.at[axis]);
    seen().fold(f32::MIN, f32::max) - seen().fold(f32::MAX, f32::min)
}

/// In a list it's never only a thin line or a dot, whatever the agent does.
#[test]
fn it_is_a_full_shape_at_the_size_of_a_list() {
    let mut thin = Vec::new();
    for pattern in Pattern::ALL {
        let form = small(pattern);
        let rests = ink(&dots(State::Idle, &form, 0.0));
        for state in State::ALL {
            let least = (0..200).map(|step| {
                let dots = dots(state, &form, f64::from(step) * 0.07);
                [ink(&dots) / rests, wide(&dots, 0), wide(&dots, 1)]
            });
            let least = least.reduce(|a, b| [0, 1, 2].map(|i| a[i].min(b[i])));
            let [much, x, y] = least.expect("it was looked at");
            if much < 0.42 || x < 0.75 || y < 0.7 {
                thin.push(format!(
                    "{pattern:?}, {state:?}: {much:.2}, {x:.2} by {y:.2}"
                ));
            }
        }
    }
    assert!(thin.is_empty(), "{thin:#?}");
}

#[test]
fn every_pattern_has_all_its_dots_on_the_ball_and_is_its_own() {
    for n in [16, 32, 64, 160, 400] {
        for pattern in Pattern::ALL {
            let homes = pattern.homes(n);
            assert_eq!(homes.len(), n);
            for [x, y, z] in homes {
                let far = (x * x + y * y + z * z).sqrt();
                assert!((far - 1.0).abs() < 0.01, "{pattern:?}, {n}: {far}");
            }
        }
    }
    let rests = Pattern::ALL.map(|pattern| dots(State::Idle, &small(pattern), 0.0));
    for (i, one) in rests.iter().enumerate() {
        for other in &rests[..i] {
            let apart: f32 = (one.iter().zip(other))
                .map(|(a, b)| (a.at[0] - b.at[0]).hypot(a.at[1] - b.at[1]))
                .sum();
            assert!(apart / one.len() as f32 > 0.1);
        }
    }
}

#[test]
fn each_thing_is_shown_long_enough_to_be_seen() {
    let start = Instant::now();
    let after = |ms| start + Duration::from_millis(ms);
    let mut course = Course::new(Some(State::Idle), start);
    course.go_on(Some(State::Searching), after(10), Pace::Moves);
    assert_eq!(course.shows(), State::Searching, "who rests begins at once");
    for (ms, state) in [(200, State::Reading), (400, State::Editing)] {
        course.go_on(Some(state), after(ms), Pace::Moves);
        assert_eq!(course.shows(), State::Searching);
    }
    // Also where nothing moves, and then only one more frame is due.
    let due = course.go_on(Some(State::Editing), after(500), Pace::Still);
    assert_eq!(due, Some(after(10) + SHOWN));
    course.go_on(Some(State::Editing), after(610), Pace::Still);
    assert_eq!(course.shows(), State::Editing);
}

#[test]
fn done_is_shown_for_a_moment_and_then_it_rests() {
    let start = Instant::now();
    let mut course = Course::new(Some(State::Working), start);
    let done = start + Duration::from_secs(5);
    course.go_on(Some(State::Done), done, Pace::Still);
    assert_eq!(course.shows(), State::Done);
    let due = course.go_on(Some(State::Done), done + SHOWN, Pace::Still);
    assert_eq!(due, Some(done + DONE));
    assert_eq!(
        course.go_on(Some(State::Done), done + DONE, Pace::Still),
        None
    );
    assert_eq!(course.shows(), State::Idle);
    course.go_on(Some(State::Working), done + 2 * DONE, Pace::Still);
    course.go_on(Some(State::Done), done + 3 * DONE, Pace::Still);
    assert_eq!(course.shows(), State::Done, "another job");

    let old = Course::new(Some(State::Done), start);
    assert_eq!(old.shows(), State::Idle, "it was done before you looked");
}

#[test]
fn a_finished_piece_of_work_keeps_its_check() {
    let start = Instant::now();
    let mut course = Course::new(Some(State::Finished), start);
    assert_eq!(course.shows(), State::Finished, "long ago too");
    let later = start + 3 * DONE;
    assert_eq!(
        course.go_on(Some(State::Finished), later, Pace::Moves),
        None
    );
    assert_eq!(course.shows(), State::Finished);
}

/// The dots go: all that's seen of it is the check, as large as the ball.
#[test]
fn a_finished_piece_of_work_is_only_its_check() {
    for n in [64, 160, 400] {
        let form = Form::new(Pattern::Even, n);
        let seen: Vec<Dot> = (dots(State::Finished, &form, 0.0).into_iter())
            .filter(|dot| dot.light > 0.0)
            .collect();
        assert!(seen.len() >= 32, "{n}: {}", seen.len());
        for dot in &seen {
            let [x, y, _] = dot.at;
            // How far it is from the nearer of the two strokes.
            let short = (x - y + 0.74).abs() / 2f32.sqrt();
            let long = (1.08 * x + 0.96 * y - 0.2616).abs() / 1.08f32.hypot(0.96);
            assert!(short.min(long) < 0.16, "{n}: a dot beside it at {x}, {y}");
        }
        let all = |a: usize| seen.iter().map(move |dot| dot.at[a]);
        let wide = |a| all(a).fold(f32::MIN, f32::max) - all(a).fold(f32::MAX, f32::min);
        assert!(wide(0) > 1.4 && wide(1) > 1.0, "{n}");
    }
}

/// Nobody knew what it did, and then it's done: that may be long ago.
#[test]
fn done_isnt_news_when_it_wasnt_known_what_it_did() {
    let start = Instant::now();
    let after = |secs| start + Duration::from_secs(secs);
    let mut course = Course::new(None, start);
    for (secs, state, shows) in [
        (1, Some(State::Done), State::Idle),
        // The connection is lost, and comes back.
        (2, None, State::Idle),
        (3, Some(State::Done), State::Idle),
        // Another job, which nobody saw the end of.
        (4, Some(State::Working), State::Working),
        (5, None, State::Idle),
        (6, Some(State::Done), State::Idle),
        // And one that somebody did.
        (7, Some(State::Working), State::Working),
        (8, Some(State::Done), State::Done),
    ] {
        course.go_on(state, after(secs), Pace::Moves);
        assert_eq!(course.shows(), shows, "after {secs} s");
    }
}

/// Behind another window it stops where it is, and goes on from there.
#[test]
fn it_stops_where_it_is_while_nobody_sees_it() {
    let form = small(Pattern::Even);
    let mut now = Instant::now();
    let mut course = Course::new(Some(State::Working), now);
    let mut go_on = |course: &mut Course, state, frames, pace| {
        for _ in 0..frames {
            now += FRAME;
            course.go_on(Some(state), now, pace);
        }
        course.dots(&form).collect::<Vec<Dot>>()
    };
    let before = go_on(&mut course, State::Working, 50, Pace::Moves);
    let stopped = go_on(&mut course, State::Working, 200, Pace::Stops);
    assert_eq!(changed(&before, &stopped), (0.0, 0.0));
    let goes_on = go_on(&mut course, State::Working, 1, Pace::Moves);
    assert!(changed(&stopped, &goes_on).0 < 0.1);
    // What it does is true all the same.
    go_on(&mut course, State::YourYes, 1, Pace::Stops);
    assert_eq!(course.shows(), State::YourYes);
    assert_eq!(course.much(State::YourYes), 1.0);
}

/// Halfway between two shapes it would be neither.
#[test]
fn a_change_comes_to_its_end_where_nobody_sees_it() {
    let mut now = Instant::now();
    let mut course = Course::new(Some(State::Idle), now);
    let mut go_on = |course: &mut Course, frames, pace| {
        let mut due = None;
        for _ in 0..frames {
            now += FRAME;
            due = course.go_on(Some(State::Working), now, pace);
        }
        due
    };
    go_on(&mut course, 3, Pace::Moves);
    assert!(course.much(State::Working) < 1.0);
    assert!(go_on(&mut course, 1, Pace::Stops).is_some(), "it goes on");
    assert_eq!(go_on(&mut course, 60, Pace::Stops), None);
    let much = [State::Working, State::Idle].map(|state| course.much(state));
    assert_eq!(much, [1.0, 0.0]);
}

/// How far it is to the next dot that's seen, over all of the ball's round.
fn gaps(pattern: Pattern) -> f32 {
    let dots = dots(State::Idle, &small(pattern), 0.0);
    let seen: Vec<super::V> = (dots.iter().filter(|dot| dot.light > 0.3))
        .map(|dot| dot.at)
        .collect();
    let all = (-20..=20).flat_map(|x| (-20..=20).map(move |y| [x, y].map(|v| v as f32 / 21.0)));
    let round: Vec<f32> = all
        .filter(|[x, y]| x.hypot(*y) < 0.95)
        .map(|[x, y]| {
            let far = seen.iter().map(|at| (at[0] - x).hypot(at[1] - y));
            far.fold(f32::MAX, f32::min)
        })
        .collect();
    round.iter().sum::<f32>() / round.len() as f32
}

/// In the field, in a menu and beside a name it's a round ball full of dots, for every agent.
#[test]
fn at_rest_every_agents_ball_is_full() {
    let most = Pattern::FULL.map(gaps).into_iter().fold(0.0, f32::max);
    for broken in [
        Pattern::Groups,
        Pattern::Clumps,
        Pattern::Belt,
        Pattern::Circles,
    ] {
        let its = gaps(broken);
        assert!(its > most, "{broken:?}: {its}, and {most} in those at rest");
    }
    let mut found = Vec::new();
    for _ in 0..2_000 {
        let agent = yapp_domain::UserId::new();
        let its = Pattern::of(agent);
        assert!(Pattern::FULL.contains(&its), "{its:?}");
        assert_ne!(its, Pattern::of_helpers(agent));
        if !found.contains(&its) {
            found.push(its);
        }
    }
    assert_eq!(
        found.len(),
        Pattern::FULL.len(),
        "each of them is somebody's"
    );
}

/// Everybody sees an agent in the same pattern, also in a later version: it's how it's known.
#[test]
fn an_agent_keeps_its_pattern() {
    let of = |id: &str| Pattern::of(id.parse().expect("an id"));
    assert_eq!(of("01890a5d-ac96-774b-bcce-b302099a8057"), Pattern::Even);
}

/// A ball in a window.
struct Page {
    state: State,
    draws: usize,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.draws += 1;
        let colors = Theme::load(false).colors;
        let its = ball("ball", Pattern::Even, Some(self.state), SMALL, &colors);
        div().size_full().p(px(10.0)).child(its)
    }
}

fn page(cx: &mut TestAppContext, less: bool) -> (Entity<Page>, &mut VisualTestContext) {
    cx.update(|cx| cx.set_reduce_motion(less));
    let (page, cx) = cx.add_window_view(|_, _| Page {
        state: State::Idle,
        draws: 0,
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (page, cx)
}

/// How often the page is drawn in the next `seconds`.
fn drawn_in(page: &Entity<Page>, cx: &mut VisualTestContext, seconds: u64) -> usize {
    let draws = |cx: &mut VisualTestContext| page.read_with(cx, |page, _| page.draws);
    let before = draws(cx);
    for _ in 0..seconds * 250 {
        cx.executor().advance_clock(Duration::from_millis(4));
        cx.run_until_parked();
    }
    draws(cx) - before
}

fn does(page: &Entity<Page>, cx: &mut VisualTestContext, state: State) {
    page.update(cx, |page, cx| {
        page.state = state;
        cx.notify();
    });
    cx.run_until_parked();
}

#[gpui::test]
fn nothing_is_drawn_for_one_at_rest(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, false);
    assert_eq!(drawn_in(&page, cx, 5), 0);
    does(&page, cx, State::Working);
    drawn_in(&page, cx, 1);
    let working = drawn_in(&page, cx, 1);
    assert!((20..=31).contains(&working), "{working} a second");
    for state in [State::YourYes, State::Waiting, State::Stuck, State::Done] {
        does(&page, cx, State::Working);
        drawn_in(&page, cx, 1);
        does(&page, cx, state);
        assert!(drawn_in(&page, cx, 15) > 0, "{state:?} moves");
        assert_eq!(drawn_in(&page, cx, 5), 0, "{state:?} came to rest");
    }
}

#[gpui::test]
fn with_less_motion_or_behind_other_windows_it_says_the_same_and_is_still(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, true);
    does(&page, cx, State::Working);
    assert_eq!(drawn_in(&page, cx, 3), 0);
    does(&page, cx, State::Done);
    assert_eq!(drawn_in(&page, cx, 5), 1, "done goes");

    cx.update(|_, cx| cx.set_reduce_motion(false));
    does(&page, cx, State::Working);
    assert!(drawn_in(&page, cx, 1) > 10);
    cx.deactivate_window();
    cx.run_until_parked();
    assert_eq!(drawn_in(&page, cx, 3), 0);
}
