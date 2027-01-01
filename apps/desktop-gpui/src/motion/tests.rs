use std::time::Duration;

use gpui::{black, transparent_black, white};

use super::*;

const ALL: [Movement; 8] = [PRESS, LET_GO, COLOUR, SMALL, FRONT, BACK, NUMBER, LEAVING];

fn after(t: Instant, ms: f32) -> Instant {
    t + Duration::from_secs_f32(ms / 1000.0)
}

/// How far a movement from 0 to 1 is after `ms`.
fn gone(by: Movement, ms: f32) -> f32 {
    let t = Instant::now();
    let mut moving = Moving::share(0.0, t);
    moving.go(1.0, by, t);
    moving.at(after(t, ms))
}

#[test]
fn each_is_there_when_it_says() {
    for by in ALL.into_iter().chain([trip(0.0), trip(2000.0)]) {
        assert!(gone(by, by.ms * 0.3) < 0.8, "{by:?} is still on its way");
        assert!((gone(by, by.ms) - 1.0).abs() < 0.03, "{by:?}");
        assert!(by.over() < Duration::from_secs_f32(by.ms * 1.4 / 1000.0));
        assert_eq!(gone(by, by.ms * 1.5), 1.0, "{by:?} comes to rest");
    }
}

#[test]
fn a_lively_one_goes_hardly_past_its_goal_and_a_calm_one_never() {
    for by in ALL {
        let most = (0..600).map(|ms| gone(by, ms as f32)).fold(0.0, f32::max);
        match by.damping < CALM {
            true => assert!((1.01..1.04).contains(&most), "{by:?}: {most}"),
            false => assert!(most <= 1.0, "{by:?}: {most}"),
        }
    }
}

#[test]
fn what_leaves_is_quicker_than_what_comes_and_far_takes_longer() {
    const { assert!(LEAVING.ms < SMALL.ms && PRESS.ms < LET_GO.ms && FRONT.ms < BACK.ms) };
    assert!(trip(40.0).ms < trip(400.0).ms);
    assert_eq!(trip(-400.0), trip(400.0));
    assert_eq!(trip(5000.0).ms, 600.0);
}

#[test]
fn turned_round_it_goes_on_from_there_as_fast_as_it_was() {
    let t = Instant::now();
    let mut moving = Moving::points(0.0, t);
    moving.go(100.0, SMALL, t);
    let turned = after(t, 60.0);
    let (before, was) = (moving.at(turned), moving.state(turned).velocity);
    moving.go(0.0, SMALL, turned);
    assert_eq!(moving.at(turned), before);
    assert_eq!(moving.state(turned).velocity, was);
    assert!(
        was > 0.0 && moving.at(after(turned, 4.0)) > before,
        "it can't stop dead"
    );
    assert_eq!((moving.goal(), moving.at(after(turned, 500.0))), (0.0, 0.0));
}

#[test]
fn at_rest_it_doesnt_move() {
    let t = Instant::now();
    let mut moving = Moving::points(7.0, t);
    assert!(!moving.moves(t));
    moving.go(20.0, FRONT, t);
    assert!(moving.moves(t) && moving.moves(after(t, 100.0)));
    assert!(!moving.moves(after(t, 400.0)));
    moving.go(0.0, FRONT, after(t, 400.0));
    moving.stand(3.0, after(t, 410.0));
    assert!(!moving.moves(after(t, 410.0)));
    assert_eq!(moving.at(after(t, 410.0)), 3.0);
}

#[test]
fn what_its_measured_from_can_move_under_it() {
    let t = Instant::now();
    let mut moving = Moving::points(0.0, t);
    moving.go(100.0, FRONT, t);
    let now = after(t, 50.0);
    let before = moving.at(now);
    moving.shift(-30.0);
    assert!((moving.at(now) - (before - 30.0)).abs() < 0.01);
    assert_eq!(moving.goal(), 70.0);
}

#[test]
fn colours_meet_halfway_and_nothing_adds_no_grey() {
    assert_eq!(mix(black(), white(), 0.0), black());
    assert_eq!(mix(black(), white(), 1.2), white());
    let grey = Rgba::from(mix(black(), white(), 0.5));
    assert!((grey.r - 0.5).abs() < 0.01 && (grey.a - 1.0).abs() < 0.01);
    let faint = Rgba::from(mix(transparent_black(), white(), 0.25));
    assert!(faint.r > 0.99 && (faint.a - 0.25).abs() < 0.01);
}

#[test]
fn a_group_comes_one_after_the_other_and_ends_together() {
    let all = |at| [0, 1, 2].map(|nth| in_turn(at, nth, 3));
    assert_eq!(all(0.0), [0.0; 3]);
    assert_eq!(all(0.5), [1.0, 0.5, 0.0]);
    assert_eq!(all(1.0), [1.0; 3]);
    assert_eq!(in_turn(0.5, 0, 1), 1.0, "one by itself");
}
