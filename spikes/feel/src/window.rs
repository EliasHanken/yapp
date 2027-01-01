//! The same page in a real window: click the big ball for its next state, the switch in the
//! field, the +, the card and the words. G is every state of the ball at once, R is less motion,
//! O the melting orb, Escape closes.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::Result;
use gpui::*;

use crate::pieces::{Balls, DRAWN, Page, SIZE, Way};
use crate::used;

/// Starts something, by how often it has been called before.
type Step = (
    &'static str,
    Option<u64>,
    fn(&mut Page, bool, &mut Context<Page>),
);

/// Name, every how many ms it is turned round, and what it does.
const STEPS: &[Step] = &[
    ("at rest", None, |_, _, _| {}),
    ("a light round the field", None, |p, _, cx| {
        p.composer.update(cx, |c, cx| {
            c.ai = true;
            cx.notify()
        })
    }),
    ("a light, at most 60 a second", None, |p, _, cx| {
        p.composer.update(cx, |c, cx| {
            c.fps = 60.0;
            cx.notify()
        })
    }),
    ("a light, at most 30 a second", None, |p, _, cx| {
        p.composer.update(cx, |c, cx| {
            c.fps = 30.0;
            cx.notify()
        })
    }),
    ("at rest again", None, |p, _, cx| {
        p.composer.update(cx, |c, cx| {
            (c.ai, c.fps) = (false, 120.0);
            cx.notify()
        })
    }),
    ("b orb as a path", None, |p, _, cx| {
        p.orb.update(cx, |o, cx| {
            o.way = Way::Path;
            cx.notify()
        })
    }),
    ("b orb as a picture, 240 px", None, |p, _, cx| {
        p.orb.update(cx, |o, cx| {
            o.way = Way::Picture(240);
            cx.notify()
        })
    }),
    ("c+d field, turned round midway", Some(170), |p, on, cx| {
        p.orb.update(cx, |o, cx| {
            o.way = Way::Off;
            cx.notify()
        });
        p.composer.update(cx, |c, cx| {
            c.ai = on;
            cx.notify()
        })
    }),
    ("c card becomes a page", Some(600), |p, on, cx| {
        p.composer.update(cx, |c, cx| {
            if c.ai {
                c.ai = false;
                cx.notify()
            }
        });
        p.card.update(cx, |c, cx| {
            c.open = on;
            cx.notify()
        })
    }),
    ("e menu", Some(600), |p, on, cx| {
        p.card.update(cx, |c, cx| {
            if c.open {
                c.open = false;
                cx.notify()
            }
        });
        p.menu.update(cx, |c, cx| {
            c.open = on;
            cx.notify()
        })
    }),
    ("the big ball, working", None, |p, _, cx| {
        p.menu.update(cx, |c, cx| {
            c.open = false;
            cx.notify()
        });
        balls(&p.big, true, cx)
    }),
    ("ten small balls", None, |p, _, cx| {
        balls(&p.big, false, cx);
        balls(&p.ten, true, cx)
    }),
    ("at rest at the end", None, |p, _, cx| {
        balls(&p.ten, false, cx)
    }),
];

fn balls(balls: &Entity<Balls>, on: bool, cx: &mut Context<Page>) {
    balls.update(cx, |b, cx| {
        b.on = on;
        cx.notify();
    });
}

pub fn open(measure: bool) -> Result<()> {
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(SIZE[0]), px(SIZE[1])), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        let opening = cx.open_window(options, |_, cx| cx.new(Page::new));
        cx.activate(true);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.observe_keystrokes(|stroke, window, cx| match stroke.keystroke.key.as_str() {
            "escape" => cx.quit(),
            "o" => {
                if let Some(Some(page)) = window.root::<Page>() {
                    let orb = page.read(cx).orb.clone();
                    orb.update(cx, |o, cx| {
                        o.way = if o.way == Way::Off {
                            Way::Path
                        } else {
                            Way::Off
                        };
                        cx.notify();
                    });
                }
            }
            "g" => {
                if let Some(Some(page)) = window.root::<Page>() {
                    page.update(cx, Page::turn_grid);
                }
            }
            "r" => {
                let less = !cx.reduce_motion();
                cx.set_reduce_motion(less);
                window.refresh();
            }
            _ => {}
        })
        .detach();
        cx.spawn(async move |cx| {
            let window = match opening.await {
                Ok(window) => window,
                Err(e) => {
                    eprintln!("no window: {e:#}");
                    return cx.update(|cx| cx.quit());
                }
            };
            if !measure {
                let on = |p: &mut Page, _: &mut Window, cx: &mut Context<Page>| {
                    balls(&p.big, true, cx);
                    balls(&p.ten, true, cx);
                };
                window.update(cx, on).ok();
                return;
            }
            println!(
                "{:<34} {:>12} {:>16}",
                "6 s each", "drawn a s", "% of one core"
            );
            for (name, turns, step) in STEPS {
                let mut on = true;
                window.update(cx, |p, _, cx| step(p, on, cx)).ok();
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                let (start, before, drawn) =
                    (Instant::now(), used(), DRAWN.load(Ordering::Relaxed));
                while start.elapsed() < Duration::from_secs(6) {
                    let wait = turns.map_or(6000, |t| t);
                    cx.background_executor()
                        .timer(Duration::from_millis(wait))
                        .await;
                    if turns.is_some() {
                        on = !on;
                        window.update(cx, |p, _, cx| step(p, on, cx)).ok();
                    }
                }
                let long = start.elapsed().as_secs_f64();
                let drew = (DRAWN.load(Ordering::Relaxed) - drawn) as f64 / long;
                println!(
                    "{name:<34} {drew:>12.1} {:>16.2}",
                    (used() - before).as_secs_f64() / long * 100.0
                );
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    Ok(())
}
