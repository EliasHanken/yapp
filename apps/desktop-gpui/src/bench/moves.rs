//! `--bench-moves`: how a real window draws while it moves, and that it doesn't at rest. What's
//! counted are the drawings of the whole window, each as its paint ends ([`PaintProbe`]).
//!
//! [`PaintProbe`]: super::PaintProbe

use std::cell::RefCell;
use std::time::{Duration, Instant};

use gpui::{AsyncWindowContext, Context, WeakEntity, Window};

use super::{Mode, fail, finish, ms};
use crate::ai_field::made_up::agent;
use crate::shell::Shell;

/// What comes as the app starts is over by then.
const SETTLES: Duration = Duration::from_secs(8);
/// How long each part is looked at.
const LOOKED_AT: Duration = Duration::from_secs(10);
/// The field is turned round again before it's there, so that every frame has something to draw.
const TURNS: Duration = Duration::from_millis(250);

thread_local! {
    /// The ends of the paints, while they're counted.
    static PAINTS: RefCell<Option<Vec<Instant>>> = const { RefCell::new(None) };
}

/// The window was painted.
pub(super) fn painted(at: Instant) {
    PAINTS.with_borrow_mut(|paints| paints.as_mut().map(|paints| paints.push(at)));
}

/// What was drawn in one part.
#[derive(Debug, PartialEq)]
struct Seen {
    pictures: usize,
    a_second: f64,
    /// Refreshes of the screen between two pictures that had none.
    missed: usize,
    longest_ms: f64,
}

impl Seen {
    /// `refresh` is how long the screen shows a picture.
    fn of(paints: &[Instant], took: Duration, refresh: Duration) -> Seen {
        let gaps = paints.windows(2).map(|two| two[1] - two[0]);
        let missed = |gap: Duration| {
            let refreshes = (gap.as_secs_f64() / refresh.as_secs_f64()).round() as usize;
            refreshes.saturating_sub(1)
        };
        Seen {
            pictures: paints.len(),
            a_second: paints.len() as f64 / took.as_secs_f64(),
            missed: gaps.clone().map(missed).sum(),
            longest_ms: gaps.max().map_or(0.0, ms),
        }
    }
}

impl Shell {
    /// At rest, then with an agent at work (its ball and the light round the AI field), then while
    /// the field grows and shrinks without a stop.
    pub(super) fn bench_moves(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let refresh = window.refresh_interval(cx);
        let hz = refresh.map_or(0.0, |r| 1.0 / r.as_secs_f64());
        let refresh = refresh.unwrap_or(Duration::from_nanos(16_666_667));
        cx.spawn_in(window, async move |this, cx| {
            act(&this, cx, |shell, window, cx| {
                let me = shell.client.user_id();
                shell.pretend_agents(vec![agent("Atlas", me, true)], cx);
                shell.focus_composer(window, cx);
            });
            let mut fields = vec![("refresh_hz".to_owned(), hz)];
            for part in ["rest", "ai_rests", "ai_works", "field_moves"] {
                if part != "rest" {
                    act(&this, cx, |s, window, cx| {
                        s.turn_to_ai(true, window, cx);
                        s.ai_field.works_on = part == "ai_works";
                        cx.notify();
                    });
                }
                cx.background_executor().timer(SETTLES).await;
                let (seen, in_front) = look(&this, cx, part == "field_moves", refresh).await;
                eprintln!("yapp-gpui bench: {part}, in front: {in_front}: {seen:?}");
                let mut field = |what: &str, is: f64| fields.push((format!("{part}_{what}"), is));
                field("in_front", f64::from(u8::from(in_front)));
                field("pictures", seen.pictures as f64);
                field("a_second", seen.a_second);
                field("longest_ms", seen.longest_ms);
                // Elsewhere most refreshes have nothing new.
                if part == "field_moves" {
                    field("missed", seen.missed as f64);
                }
            }
            let done = cx.update(|_, cx| finish(Mode::Moves, &fields, serde_json::Map::new(), cx));
            if done.is_err() {
                fail("the window was closed");
            }
        })
        .detach();
    }
}

fn act(
    shell: &WeakEntity<Shell>,
    cx: &mut AsyncWindowContext,
    f: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>),
) {
    if shell.update_in(cx, f).is_err() {
        fail("the window was closed");
    }
}

/// What's drawn in [`LOOKED_AT`], and whether the window was in front at both its ends.
async fn look(
    shell: &WeakEntity<Shell>,
    cx: &mut AsyncWindowContext,
    turns: bool,
    refresh: Duration,
) -> (Seen, bool) {
    let in_front = |cx: &mut AsyncWindowContext| {
        cx.update(|window, _| window.is_window_active())
            .unwrap_or(false)
    };
    let before = in_front(cx);
    PAINTS.set(Some(Vec::new()));
    let begins = Instant::now();
    let mut ai = true;
    while begins.elapsed() < LOOKED_AT {
        if turns {
            ai = !ai;
            act(shell, cx, |s, window, cx| s.turn_to_ai(ai, window, cx));
        }
        let left = LOOKED_AT.saturating_sub(begins.elapsed());
        let next = if turns { TURNS.min(left) } else { left };
        cx.background_executor().timer(next).await;
    }
    let paints = PAINTS.take().unwrap_or_default();
    let seen = Seen::of(&paints, begins.elapsed(), refresh);
    (seen, before && in_front(cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refresh_without_a_picture_is_missed() {
        let from = Instant::now();
        let paints = [0, 10, 21, 50, 59].map(|ms| from + Duration::from_millis(ms));
        let (second, refresh) = (Duration::from_secs(1), Duration::from_millis(10));
        let seen = Seen::of(&paints, second, refresh);
        assert_eq!((seen.pictures, seen.missed), (5, 2));
        assert!((seen.longest_ms - 29.0).abs() < 0.001, "{seen:?}");
        let none = Seen::of(&[], second, refresh);
        assert_eq!((none.pictures, none.missed), (0, 0));
    }
}
