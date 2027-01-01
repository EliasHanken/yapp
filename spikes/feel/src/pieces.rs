//! The things on the page, each a view of its own so that one moving draws only itself anew.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gpui::prelude::*;
use gpui::*;

use crate::dots::{Ball, STATES, State, TEN as TEN_STATES};
use crate::{glow, ink, orb};

/// How often anything here was drawn anew.
pub static DRAWN: AtomicUsize = AtomicUsize::new(0);

fn drawn() {
    DRAWN.fetch_add(1, Ordering::Relaxed);
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// `t` from `a` to `b` as 0 to 1.
fn part(t: f32, a: f32, b: f32) -> f32 {
    ((t - a) / (b - a)).clamp(0.0, 1.0)
}

/// Firm with a hint of give; the menu's is quicker.
pub const SOFT: SpringConfig = SpringConfig::new(260.0, 25.0, 1.0);
pub const QUICK: SpringConfig = SpringConfig::new(520.0, 36.0, 1.0);

/// One way round for the light.
const LAP: Duration = Duration::from_millis(5200);

/// How wide the two words of the switch are, with the room round them.
const WORDS_WIDE: [f32; 2] = [58.0, 40.0];

/// Chat or AI, `t` of the way from the one to the other. The white pill's front edge runs
/// ahead and its back edge follows, whichever way it goes, and the words' colours with it.
fn switch(t: f32) -> Stateful<Div> {
    let [chat, ai] = WORDS_WIDE;
    let pull = 0.55 * t * (1.0 - t);
    let edge = |from: f32, to: f32, t: f32| mix(from, to, t).clamp(0.0, chat + ai);
    let (left, right) = (edge(0.0, chat, t - pull), edge(chat, chat + ai, t + pull));
    let word = |name: &'static str, wide: f32, on: f32| {
        let on = on.clamp(0.0, 1.0);
        let dim = rgb(ink::DIM);
        let color = Rgba {
            r: mix(dim.r, 0.0, on),
            g: mix(dim.g, 0.0, on),
            b: mix(dim.b, 0.0, on),
            a: 1.0,
        };
        let word = div()
            .w(px(wide))
            .h_full()
            .flex()
            .items_center()
            .justify_center();
        word.text_color(color).child(name)
    };
    let pill = div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(px(left))
        .w(px(right - left));
    div()
        .id("switch")
        .absolute()
        .right(px(12.0))
        .bottom(px(9.0))
        .h(px(30.0))
        .flex()
        .rounded_full()
        .bg(rgb(0x1c1c1e))
        .cursor_pointer()
        .child(pill.rounded_full().bg(white()))
        .child(word("Chat", chat, 1.0 - t).relative())
        .child(word("AI", ai, t).relative())
}

/// (a), (c) and (d): a message field that becomes an AI field, and back at any moment.
pub struct Composer {
    pub ai: bool,
    /// The most frames a second the light asks for.
    pub fps: f32,
    /// How high it was last drawn, for the spring's trace.
    pub high: Rc<Cell<f32>>,
}

impl Render for Composer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        drawn();
        let (high, fps, ai) = (self.high.clone(), self.fps, self.ai);
        let press = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.ai = !this.ai;
            cx.notify();
        });
        div().size_full().relative().child(
            div().absolute().left_0().right_0().bottom_0().with_spring(
                "morph",
                SpringAnimation::new(SOFT).to(ai),
                move |field, phase| {
                    let t = phase.0;
                    let tall = mix(48.0, 148.0, t);
                    high.set(tall);
                    let (r, lit) = (mix(14.0, 24.0, t).max(1.0), t.clamp(0.0, 1.0));
                    let paint = move |at: f32| {
                        canvas(
                            |_, _, _| {},
                            move |b, _, w, _| glow::field(b, r, lit, at, w),
                        )
                        .absolute()
                        .inset_0()
                    };
                    // The light asks for frames only while there is light.
                    let back = match lit > 0.003 {
                        true => div()
                            .absolute()
                            .inset_0()
                            .with_animation(
                                "light",
                                Animation::new(LAP).repeat().with_max_fps(fps),
                                move |d, at| d.child(paint(at)),
                            )
                            .into_any_element(),
                        false => paint(0.0).into_any_element(),
                    };
                    let chat = part(t, 0.45, 0.0);
                    let asks = part(t, 0.45, 1.0);
                    field
                        .h(px(tall))
                        .child(back)
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .overflow_hidden()
                                .children((chat > 0.0).then(|| {
                                    let line = div().absolute().left(px(18.0)).bottom(px(14.0));
                                    line.opacity(chat)
                                        .text_color(rgb(ink::DIM))
                                        .child("Message #general")
                                }))
                                .children((asks > 0.0).then(|| {
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .opacity(asks)
                                        .child(
                                            div()
                                                .absolute()
                                                .left(px(18.0))
                                                .top(px(14.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child("Atlas"),
                                        )
                                        .child(
                                            div()
                                                .absolute()
                                                .left(px(18.0))
                                                .top(px(52.0 + 10.0 * (1.0 - asks)))
                                                .text_color(rgb(ink::DIM))
                                                .child("Ask Atlas anything"),
                                        )
                                        .child(
                                            div()
                                                .absolute()
                                                .left(px(18.0))
                                                .bottom(px(14.0))
                                                .text_color(rgb(ink::DIM))
                                                .child("#general   Sign-in plan"),
                                        )
                                })),
                        )
                        .child(switch(t).on_click(press))
                },
            ),
        )
    }
}

/// How the orb is drawn.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Way {
    Off,
    Path,
    /// Pixels a side.
    Picture(usize),
}

/// (b) The orb.
pub struct Orb {
    pub way: Way,
    pub fps: f32,
    last: Rc<Cell<Option<Arc<RenderImage>>>>,
}

impl Orb {
    pub fn new(way: Way, fps: f32) -> Self {
        Orb {
            way,
            fps,
            last: Rc::default(),
        }
    }
}

impl Render for Orb {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        drawn();
        let (way, last) = (self.way, self.last.clone());
        if way == Way::Off {
            return div().into_any_element();
        }
        // 50 s, so the turn, the gathering and the wobble don't visibly start over.
        let round = Animation::new(Duration::from_secs(50))
            .repeat()
            .with_max_fps(self.fps);
        let draw = move |d: Div, at: f32| {
            let (t, last) = (at * 50.0, last.clone());
            d.child(
                canvas(
                    |_, _, _| {},
                    move |b, _, w, _| match way {
                        Way::Off => {}
                        Way::Path => {
                            let light = BoxShadow::new(px(0.0), px(0.0), white().opacity(0.16));
                            let middle = Bounds::centered_at(b.center(), size(px(64.0), px(64.0)));
                            w.paint_drop_shadows(
                                middle,
                                Corners::all(px(32.0)),
                                &[light.blur_radius(px(16.0))],
                            );
                            if let Some(path) =
                                orb::outline(t, b.origin, f32::from(b.size.width) / orb::SIDE)
                            {
                                let (from, to) = (
                                    linear_color_stop(white(), 0.0),
                                    linear_color_stop(rgb(0x8f93a8), 1.0),
                                );
                                w.paint_path(path, linear_gradient(180.0, from, to));
                            }
                        }
                        Way::Picture(side) => {
                            let picture = orb::picture(t, side);
                            w.paint_image(b, b, Corners::default(), picture.clone(), 0, false)
                                .ok();
                            if let Some(old) = last.replace(Some(picture)) {
                                w.drop_image(old).ok();
                            }
                        }
                    },
                )
                .size_full(),
            )
        };
        div()
            .size_full()
            .with_animation("orb", round, draw)
            .into_any_element()
    }
}

/// (e) A menu that grows from its button.
pub struct Menu {
    pub open: bool,
}

impl Render for Menu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        drawn();
        let open = self.open;
        let toggle = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.open = !this.open;
            cx.notify();
        });
        div().size_full().relative().child(
            div()
                .id("menu")
                .absolute()
                .left_0()
                .bottom_0()
                .overflow_hidden()
                .cursor_pointer()
                .on_click(toggle)
                .with_spring(
                    "grow",
                    SpringAnimation::new(QUICK).to(open),
                    move |menu, phase| {
                        let t = phase.0;
                        let rows = [
                            "Attach a file",
                            "Draw",
                            "Poll",
                            "Share your screen",
                            "Ask an agent",
                        ];
                        menu.w(px(mix(34.0, 220.0, t)))
                            .h(px(mix(34.0, 196.0, t)))
                            .rounded(px(mix(17.0, 14.0, t).max(0.0)))
                            .bg(rgb(0x161618))
                            .border_1()
                            .border_color(rgb(ink::LINE))
                            .child(
                                div()
                                    .absolute()
                                    .left(px(11.0))
                                    .bottom(px(5.0))
                                    .opacity(part(t, 0.5, 0.0))
                                    .child("+"),
                            )
                            .children((t > 0.02).then(|| {
                                // Each row a little after the one below it, nearest the button first.
                                div()
                                    .absolute()
                                    .left_0()
                                    .bottom(px(8.0))
                                    .w(px(220.0))
                                    .children(rows.iter().enumerate().map(|(i, row)| {
                                        let after = (rows.len() - 1 - i) as f32 * 0.09;
                                        let here = part(t, 0.25 + after, 0.62 + after);
                                        div()
                                            .h(px(36.0))
                                            .px(px(16.0))
                                            .flex()
                                            .items_center()
                                            .opacity(here)
                                            .child(
                                                div()
                                                    .relative()
                                                    .top(px(8.0 * (1.0 - here)))
                                                    .child(*row),
                                            )
                                    }))
                            }))
                    },
                ),
        )
    }
}

/// (c) again: a card that grows into a page, its title with it.
pub struct Card {
    pub open: bool,
}

pub const CARD: [f32; 4] = [0.0, 0.0, 300.0, 120.0];
pub const PAGE: [f32; 4] = [0.0, 0.0, 560.0, 420.0];

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        drawn();
        let open = self.open;
        let toggle = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.open = !this.open;
            cx.notify();
        });
        div().size_full().relative().child(
            div().id("card").absolute().overflow_hidden().cursor_pointer().on_click(toggle).with_spring(
                "page",
                SpringAnimation::new(SOFT).to(open),
                move |card, phase| {
                    let t = phase.0;
                    let [x, y, w, h] = std::array::from_fn(|i| mix(CARD[i], PAGE[i], t));
                    let body = part(t, 0.5, 1.0);
                    card.left(px(x)).top(px(y)).w(px(w)).h(px(h))
                        .rounded(px(mix(14.0, 18.0, t)))
                        .bg(rgb(ink::FIELD))
                        .border_1()
                        .border_color(rgb(ink::LINE))
                        .child(div().absolute().left(px(mix(18.0, 28.0, t))).top(px(mix(16.0, 26.0, t)))
                            .text_size(px(mix(15.0, 26.0, t)))
                            .font_weight(FontWeight::SEMIBOLD).child("A faster sign-in page"))
                        .child(div().absolute().left(px(18.0)).top(px(48.0)).opacity(part(t, 0.4, 0.0)).text_color(rgb(ink::DIM)).child("3 files changed"))
                        .children((body > 0.0).then(|| {
                            div().absolute().left(px(28.0)).top(px(78.0 + 12.0 * (1.0 - body))).w(px(500.0)).opacity(body)
                                .children((0..9).map(|i| div().h(px(30.0)).text_color(rgb(ink::DIM)).child(format!("{}. The form is there after 0.8 seconds, and the rest follows.", i + 1))))
                        }))
                },
            ),
        )
    }
}

/// (f) Two words changing into each other out of focus: each drawn twelve times around itself,
/// faintly. GPUI can't blur, and this is all that looks like it.
pub struct Words {
    pub second: bool,
}

impl Render for Words {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        drawn();
        let second = self.second;
        div().size_full().relative().with_spring(
            "words",
            SpringAnimation::new(SOFT).to(second),
            |d, phase| {
                let t = phase.0.clamp(0.0, 1.0);
                let word = |word: &'static str, here: f32| {
                    let out = 7.0 * (1.0 - here);
                    let times = if out < 0.05 { 1 } else { 12 };
                    (0..if here > 0.01 { times } else { 0 }).map(move |i| {
                        let (a, far) = (i as f32 * 2.4, out * ((i as f32 + 0.5) / 12.0).sqrt());
                        // So that all together are as strong as one at `here`.
                        let each = 1.0 - (1.0 - here.min(0.995)).powf(1.0 / times as f32);
                        div()
                            .absolute()
                            .left(px(far * a.cos()))
                            .top(px(far * a.sin()))
                            .opacity(if times == 1 { here } else { each })
                            .text_size(px(22.0))
                            .child(word)
                    })
                };
                d.children(word("Thinking", 1.0 - t))
                    .children(word("Writing it down", t))
            },
        )
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Shown {
    /// A big one with its name, and two smaller.
    One,
    /// Ten small ones under each other.
    List,
    /// Every state with its name, each at two sizes.
    Grid,
}

/// Thinking balls in one view together: one clock, so ten of them don't ask for frames at ten
/// different times. The one that needs the next frame soonest sets the pace.
pub struct Balls {
    pub balls: Vec<Ball>,
    /// Off when something else is measured.
    pub on: bool,
    pub shown: Shown,
    began: Option<std::time::Instant>,
    last: f64,
}

impl Balls {
    fn new(shown: Shown, balls: Vec<Ball>) -> Self {
        Balls {
            balls,
            on: false,
            shown,
            began: None,
            last: 0.0,
        }
    }

    pub fn big() -> Self {
        let ball = |side| Ball::new(side, State::Working);
        Self::new(Shown::One, [140.0, 48.0, 20.0].map(ball).into())
    }

    pub fn ten() -> Self {
        let ball = |state| Ball::new(20.0, state);
        Self::new(Shown::List, TEN_STATES.map(ball).into())
    }

    pub fn grid() -> Self {
        let both = |state| [Ball::new(72.0, state), Ball::new(20.0, state)];
        Self::new(Shown::Grid, STATES.into_iter().flat_map(both).collect())
    }

    /// Seconds since it was first drawn, at the last frame.
    pub fn time(&self) -> f64 {
        self.last
    }

    pub fn show(&mut self, state: State, cx: &mut Context<Self>) {
        self.balls.iter_mut().for_each(|b| b.state = state);
        cx.notify();
    }
}

impl Render for Balls {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        drawn();
        if !self.on {
            return div().into_any_element();
        }
        let now = cx.background_executor().now();
        let less = cx.reduce_motion();
        let t = now
            .duration_since(*self.began.get_or_insert(now))
            .as_secs_f64();
        // After standing still it goes on from here, not from where it would have been.
        let time = std::mem::replace(&mut self.last, t);
        let time = (t - time).min(0.1) as f32;
        self.balls.iter_mut().for_each(|b| b.pass(time, less));
        let soonest = self.balls.iter().filter_map(|b| b.waits(t));
        let soonest = soonest.reduce(f32::min).filter(|_| !less);
        let t = if less { 1.0 } else { t };
        let all = match self.shown {
            Shown::List => {
                div()
                    .size_full()
                    .relative()
                    .children(self.balls.iter().enumerate().map(|(i, b)| {
                        div()
                            .absolute()
                            .left_0()
                            .top(px(34.0 * i as f32))
                            .child(b.element(t))
                    }))
            }
            Shown::Grid => div()
                .occlude()
                .size_full()
                .bg(black())
                .p(px(20.0))
                .flex()
                .flex_wrap()
                .children(self.balls.chunks(2).map(|both| {
                    let name = div().text_size(px(12.0)).text_color(rgb(ink::DIM));
                    div()
                        .w(px(154.0))
                        .h(px(144.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_end()
                                .gap_2()
                                // So that the larger is in the middle.
                                .pl(px(28.0))
                                .children(both.iter().map(|b| b.element(t))),
                        )
                        .child(name.child(both[0].state.name()))
                })),
            Shown::One => {
                let next = cx.listener(|this, _: &ClickEvent, _, cx| {
                    let next = this.balls[0].state.next();
                    this.show(next, cx);
                });
                let mut balls = self.balls.iter();
                let ball = div()
                    .id("ball")
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .cursor_pointer()
                    .on_click(next)
                    .children(balls.next().map(|b| b.element(t)))
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(22.0))
                            .text_size(px(16.0))
                            .children(
                                // The old name goes as the new one comes, by the ball's own springs.
                                STATES.iter().filter_map(|state| {
                                    let here = part(self.balls[0].weight(*state), 0.4, 1.0);
                                    let name = div()
                                        .absolute()
                                        .left_0()
                                        .right_0()
                                        .top(px(5.0 * (1.0 - here)));
                                    let name = name.flex().justify_center().opacity(here);
                                    (here > 0.0).then(|| name.child(state.name()))
                                }),
                            ),
                    )
                    .child(
                        div()
                            .h(px(48.0))
                            .flex()
                            .items_center()
                            .gap_4()
                            .children(balls.map(|b| b.element(t))),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(ink::DIM))
                            .child("Click for the next, G for all"),
                    );
                div().size_full().child(ball)
            }
        };
        match soonest {
            Some(wait) => {
                let ask = Animation::new(Duration::from_secs(60))
                    .repeat()
                    .with_max_fps(1.0 / wait);
                all.with_animation("balls", ask, |d, _| d)
                    .into_any_element()
            }
            None => all.into_any_element(),
        }
    }
}

/// What stands still around it: an app's worth of text.
pub struct Around;

impl Render for Around {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        drawn();
        let row = |i: usize| {
            div()
                .h(px(34.0))
                .px(px(18.0))
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .size(px(22.0))
                        .rounded_full()
                        .when(i >= 10, |d| d.border_1().border_color(rgb(ink::LINE))),
                )
                .child(div().text_color(rgb(ink::DIM)).child(match i < 10 {
                    true => format!("Agent {}: {}", i + 1, TEN_STATES[i].name()),
                    false => format!("channel {i}, what we're building"),
                }))
        };
        div()
            .size_full()
            .flex()
            .bg(black())
            .text_color(white())
            .child(
                div()
                    .w(px(260.0))
                    .h_full()
                    .border_r_1()
                    .border_color(rgb(ink::LINE))
                    .children((0..22).map(row)),
            )
    }
}

/// The page with all of them.
pub struct Page {
    pub around: Entity<Around>,
    pub composer: Entity<Composer>,
    pub orb: Entity<Orb>,
    pub menu: Entity<Menu>,
    pub card: Entity<Card>,
    pub words: Entity<Words>,
    pub big: Entity<Balls>,
    pub ten: Entity<Balls>,
    pub grid: Entity<Balls>,
}

/// The page's size, and where things are on it: x, y, width, height.
pub const SIZE: [f32; 2] = [1120.0, 760.0];
pub const COMPOSER: [f32; 4] = [330.0, 560.0, 740.0, 148.0];
pub const BIG: [f32; 4] = [905.0, 30.0, 200.0, 270.0];
pub const TEN: [f32; 4] = [19.0, 7.0, 22.0, 340.0];
pub const ORB: [f32; 4] = [940.0, 390.0, 120.0, 120.0];
pub const MENU: [f32; 4] = [330.0, 330.0, 220.0, 200.0];
pub const CARDS: [f32; 4] = [330.0, 40.0, 560.0, 420.0];
pub const WORDS: [f32; 4] = [920.0, 330.0, 190.0, 40.0];

impl Page {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Page {
            around: cx.new(|_| Around),
            composer: cx.new(|_| Composer {
                ai: false,
                fps: 120.0,
                high: Rc::default(),
            }),
            orb: cx.new(|_| Orb::new(Way::Off, 120.0)),
            menu: cx.new(|_| Menu { open: false }),
            card: cx.new(|_| Card { open: false }),
            words: cx.new(|_| Words { second: false }),
            big: cx.new(|_| Balls::big()),
            ten: cx.new(|_| Balls::ten()),
            grid: cx.new(|_| Balls::grid()),
        }
    }

    /// Every state at once over the page, and back. What's behind it stands still meanwhile.
    pub fn turn_grid(&mut self, cx: &mut Context<Self>) {
        let open = !self.grid.read(cx).on;
        for (balls, on) in [(&self.grid, open), (&self.big, !open), (&self.ten, !open)] {
            balls.update(cx, |b, cx| {
                b.on = on;
                cx.notify();
            })
        }
    }
}

fn place([x, y, w, h]: [f32; 4]) -> StyleRefinement {
    StyleRefinement::default()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w))
        .h(px(h))
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        drawn();
        let words = self.words.clone();
        let other = cx.listener(move |_, _: &ClickEvent, _, cx| {
            words.update(cx, |words, cx| {
                words.second = !words.second;
                cx.notify();
            })
        });
        div()
            .size_full()
            .relative()
            .bg(black())
            .text_color(white())
            .text_size(px(14.0))
            .child(
                self.around
                    .clone()
                    .cached(StyleRefinement::default().absolute().inset_0()),
            )
            .child(self.card.clone().cached(place(CARDS)))
            .child(self.menu.clone().cached(place(MENU)))
            .child(self.composer.clone().cached(place(COMPOSER)))
            .child(self.orb.clone().cached(place(ORB)))
            .child(self.words.clone().cached(place(WORDS)))
            .child(self.big.clone().cached(place(BIG)))
            .child(self.ten.clone().cached(place(TEN)))
            .child(
                div()
                    .id("words-next")
                    .absolute()
                    .left(px(WORDS[0]))
                    .top(px(WORDS[1]))
                    .w(px(WORDS[2]))
                    .h(px(WORDS[3]))
                    .cursor_pointer()
                    .on_click(other),
            )
            .child(
                self.grid
                    .clone()
                    .cached(StyleRefinement::default().absolute().inset_0()),
            )
    }
}
