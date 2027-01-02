use gpui::{Keystroke, point, px, size};
use yapp_client_core::Appearance;

use super::steps::{At, Card, MadeUpCall, Playing, Press, Stands, Step, Table, read};

fn one(line: &str) -> Result<Step, String> {
    let mut steps = read(line)?;
    assert_eq!(steps.len(), 1, "{line}");
    Ok(steps.remove(0).1)
}

#[test]
fn a_file_of_steps_is_read_with_its_line_numbers() {
    let steps = read("# A look\n\nsize 1200x800\n  dark\nopen #general\n").unwrap();
    let wanted = vec![
        (3, Step::Size(size(px(1200.0), px(800.0)))),
        (4, Step::Appearance(Appearance::Dark)),
        (5, Step::Open("general".into())),
    ];
    assert_eq!(steps, wanted);
}

#[test]
fn the_mouse_goes_to_a_point_or_to_what_the_code_named() {
    let at = At::Point(point(px(12.0), px(34.5)));
    assert_eq!(
        one("click 12 34.5"),
        Ok(Step::Click(Press::Left, at.clone()))
    );
    assert_eq!(
        one("right-click 12 34.5"),
        Ok(Step::Click(Press::Right, at.clone()))
    );
    assert_eq!(one("move 12 34.5"), Ok(Step::Move(at)));
    let row = At::Selector("doc-Raids".into());
    assert_eq!(one("hold @doc-Raids"), Ok(Step::Hold(row)));
    assert_eq!(one("let-go"), Ok(Step::LetGo));
    let tab = At::Selector("panel-tab-1".into());
    assert_eq!(
        one("double-click @panel-tab-1"),
        Ok(Step::Click(Press::Double, tab))
    );
    assert_eq!(
        one("scroll 5 6 -70"),
        Ok(Step::Scroll(point(px(5.0), px(6.0)), px(-70.0)))
    );
}

#[test]
fn a_call_is_made_up_of_so_many_people_with_cameras_or_a_share() {
    let call = |people, cameras, share, weak| {
        Ok(Step::Call(MadeUpCall {
            people,
            cameras,
            share,
            sound: false,
            terminal: false,
            weak,
            aside: false,
            out: false,
            folded: false,
            chip: false,
            held: false,
            agent: false,
            asking: false,
            asked: false,
            silent: false,
            alone: false,
            second: false,
            picking: false,
            watched: false,
            theirs: false,
            plays: false,
            bot_plays: false,
            yours_plays: false,
            unheard: false,
            seen: false,
            stopping: false,
            thrown: false,
            watching: false,
            smaller: false,
            speaks: false,
            you_speak: false,
            last_speaks: false,
            devices: false,
        }))
    };
    let both = MadeUpCall {
        people: 4,
        cameras: false,
        share: false,
        sound: false,
        terminal: false,
        weak: false,
        aside: true,
        out: true,
        folded: false,
        chip: false,
        held: false,
        agent: false,
        asking: false,
        asked: false,
        silent: false,
        alone: false,
        second: false,
        picking: false,
        watched: false,
        theirs: false,
        plays: false,
        bot_plays: false,
        yours_plays: false,
        unheard: false,
        seen: false,
        stopping: false,
        thrown: false,
        watching: false,
        smaller: false,
        speaks: false,
        you_speak: false,
        last_speaks: false,
        devices: false,
    };
    assert_eq!(one("call 4 out aside"), Ok(Step::Call(both)));
    let shares = MadeUpCall {
        share: true,
        sound: true,
        terminal: true,
        aside: false,
        out: false,
        ..both
    };
    assert_eq!(one("call 4 sound terminal"), Ok(Step::Call(shares)));
    let sounds = MadeUpCall {
        plays: true,
        bot_plays: true,
        yours_plays: true,
        aside: false,
        out: false,
        ..both
    };
    assert_eq!(
        one("call 4 plays bot-plays yours-plays"),
        Ok(Step::Call(sounds))
    );
    let thrown = MadeUpCall {
        thrown: true,
        aside: false,
        out: false,
        ..both
    };
    assert_eq!(one("call 4 thrown"), Ok(Step::Call(thrown)));
    assert_eq!(one("call 9"), call(9, false, false, false));
    assert_eq!(one("call 4 share cameras"), call(4, true, true, false));
    assert_eq!(one("call 25 cameras"), call(25, true, false, false));
    assert_eq!(one("call 6 weak"), call(6, false, false, true));
    for wrong in ["call", "call 0", "call 100", "call nine", "call 4 loudly"] {
        let said = one(wrong).expect_err(wrong);
        assert!(said.contains("call is `call 9`"), "{wrong}: {said}");
    }
}

#[test]
fn a_key_has_as_many_modifiers_as_it_needs() {
    let Ok(Step::Keys(keys)) = one("key ctrl-shift-pagedown escape") else {
        panic!("keys")
    };
    let Keystroke { modifiers, key, .. } = &keys[0];
    assert!(modifiers.control && modifiers.shift && !modifiers.alt);
    assert_eq!((key.as_str(), keys[1].key.as_str()), ("pagedown", "escape"));
}

#[test]
fn who_plays_is_told_by_game() {
    let table = |game: &str, people: &[&str]| Table {
        game: game.into(),
        people: people.iter().map(|p| (*p).to_owned()).collect(),
    };
    let both = vec![table("Lantern", &["bob", "carol"]), table("2048", &["you"])];
    assert_eq!(
        one("playing Lantern: bob carol; 2048: you"),
        Ok(Step::Playing(both))
    );
    assert_eq!(one("playing"), Ok(Step::Playing(vec![])), "nobody any more");
    let yours = Step::Yours("Moon Lander".into(), Playing::Stopped);
    assert_eq!(one("yours Moon Lander stopped"), Ok(yours));
}

#[test]
fn how_cards_stand_is_told_one_by_one() {
    let card = |stands, people: &[&str]| Card {
        stands,
        people: people.iter().map(|p| (*p).to_owned()).collect(),
    };
    let four = vec![
        card(Stands::Waits, &["bob"]),
        card(Stands::Plays, &["bob", "you"]),
        card(Stands::Over, &[]),
        card(Stands::Late, &[]),
    ];
    let read = one("cards waits bob; plays bob you; over; late");
    assert_eq!(read, Ok(Step::Cards(four)));
    assert!(one("cards sleeps").is_err() && one("cards").is_err());
}

#[test]
fn frames_are_of_a_step_that_does_something() {
    let Ok(Step::Frames(name, 8, step)) = one("frames glide 8 click @tab") else {
        panic!("frames")
    };
    assert_eq!(name, "glide");
    let tab = At::Selector("tab".into());
    assert_eq!(*step, Step::Click(Press::Left, tab));
}

#[test]
fn what_cant_be_read_says_which_line() {
    let wrong = [
        "clikc 1 2",
        "size 1200",
        "size 9x99999",
        "open general",
        "click",
        "click 1",
        "click 1 nan",
        "click @",
        "scroll 1 2",
        "key",
        "type",
        "wait soon",
        "wait -1",
        "dark please",
        "picture",
        "picture .png",
        "picture ../a.png",
        "picture /tmp/a.png",
        "picture a.jpg",
        "playing Lantern",
        "playing Lantern:",
        "yours Lantern",
        "yours Lantern soon",
        "no-games please",
        "call-over now",
        "games-inside please",
        "frames glide",
        "frames glide 8",
        "frames glide 0 key down",
        "frames glide 121 key down",
        "frames ../glide 8 key down",
        "frames glide 8 wait 5",
        "frames glide 8 clikc 1 2",
    ];
    for line in wrong {
        let said = read(&format!("light\n{line}")).unwrap_err();
        assert!(said.starts_with("line 2: "), "{line}: {said}");
    }
}

/// A look's account is new to the app, so What's new doesn't lie over what's looked at; and
/// one that was there before is left as it is.
#[cfg(unix)]
#[test]
fn a_first_look_isnt_told_whats_new() {
    use crate::whats_new::{Seen, THIS_VERSION};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = tempfile::tempdir().unwrap();
    let (new, used) = (dir.path().join("new"), dir.path().join("used"));
    std::fs::create_dir(&used).unwrap();
    // Signing in fills the folder, here without a server.
    let script = r#"
        set -euo pipefail
        name=test port=1 db=yapp_test dir="$1"
        source scripts/lib/throwaway.sh
        signs_in() { mkdir "$dir/new"; echo session >"$dir/new/session"; }
        cli=signs_in
        sign_in alice "$dir/new"
        sign_in alice "$dir/used"
    "#;
    let mut bash = std::process::Command::new("bash");
    let bash = bash.args(["-c", script, "bash"]).arg(dir.path());
    let done = bash.current_dir(root).output().unwrap();
    assert!(done.status.success(), "{done:?}");
    assert!(new.join("session").exists());
    assert!(!Seen::in_dir(&new).take_due(THIS_VERSION, true));
    assert!(Seen::in_dir(&used).take_due(THIS_VERSION, true));
}

/// Drawn by the graphics card, which GitHub's machines that run our tests don't have.
#[cfg(target_os = "macos")]
mod drawn {
    use std::time::Duration;

    use gpui::{
        Context, FocusHandle, InteractiveElement as _, IntoElement, MouseButton,
        ParentElement as _, Render, Role, StatefulInteractiveElement as _, Styled as _, Window,
        div, rgb,
    };

    use super::super::hands::Hands;
    use super::*;
    use crate::ui::grid::{Grid, GridKey, Step};

    /// A square that's red until what's done to it gives it another colour.
    struct Square(u32);

    const RED: u32 = 0xff0000;
    const GREEN: u32 = 0x00ff00;
    const BLUE: u32 = 0x0000ff;
    const WHITE: u32 = 0xffffff;

    impl Square {
        fn turn(&mut self, colour: u32, cx: &mut Context<Self>) {
            self.0 = colour;
            cx.notify();
        }
    }

    impl Render for Square {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let square = div()
                .id("square")
                .debug_selector(|| "square".into())
                .role(Role::Button)
                .aria_label("Turn green")
                .tab_index(0)
                .size(px(50.0))
                .bg(rgb(self.0))
                .on_click(cx.listener(|this, _, _, cx| this.turn(GREEN, cx)))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| this.turn(BLUE, cx)),
                );
            div()
                .size_full()
                .bg(rgb(WHITE))
                .on_key_down(|e: &gpui::KeyDownEvent, window, cx| {
                    if e.keystroke.key == "tab" {
                        window.focus_next(cx);
                    }
                })
                .child(square)
                .child(div().id("other").tab_index(0).size(px(10.0)))
        }
    }

    /// Three squares in a row that's cut off after the second, the first with a sheet over
    /// it that has a button, and one below the window.
    struct Covered;

    impl Render for Covered {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let square = |name: &'static str| {
                let square = div().debug_selector(move || name.into());
                square
                    .flex_none()
                    .size(px(50.0))
                    .child(div().size(px(20.0)))
            };
            let row = div().flex().w(px(100.0)).overflow_hidden();
            let row = row.children(["behind", "free", "cut off"].map(square));
            let sheet = div().absolute().top_0().left_0().size(px(45.0)).occlude();
            div()
                .size_full()
                .child(row)
                .child(div().h(px(80.0)))
                .child(square("below"))
                .child(sheet.child(square("on the sheet").size(px(30.0))))
        }
    }

    #[test]
    fn a_click_that_wouldnt_get_there_says_so() {
        use gpui::AppContext as _;
        let text = std::sync::Arc::new(gpui::NoopTextSystem);
        let size = size(px(200.0), px(100.0));
        let mut hands = Hands::on(text, size, |_, cx| cx.new(|_| Covered)).unwrap();
        assert_eq!(hands.middle_of("free"), Ok(point(px(75.0), px(25.0))));
        assert_eq!(
            hands.middle_of("on the sheet"),
            Ok(point(px(15.0), px(15.0)))
        );
        for name in ["behind", "cut off"] {
            let said = hands.middle_of(name).unwrap_err();
            assert!(said.contains("can't be reached"), "{said}");
            assert!(said.contains("look/tests.rs:"), "{said}");
        }
        let said = hands.middle_of("below").unwrap_err();
        assert_eq!(
            said,
            "@below: 25 155 is outside the window, which is 200x100"
        );
        assert!(hands.inside(point(px(199.0), px(99.0))).is_ok());
        assert!(hands.inside(point(px(-1.0), px(5.0))).is_err());
        // And the window is as it was.
        let rem = hands.update(|_, window, _| window.rem_size()).unwrap();
        assert_eq!(rem, px(16.0));
    }

    fn square() -> Hands<Square> {
        use gpui::AppContext as _;
        let text = std::sync::Arc::new(gpui::NoopTextSystem);
        let size = size(px(200.0), px(100.0));
        Hands::on(text, size, |_, cx| cx.new(|_| Square(RED))).unwrap()
    }

    /// The colour in a picture at `x`, `y` in points.
    fn colour(hands: &mut Hands<Square>, x: u32, y: u32) -> u32 {
        let picture = hands.picture().unwrap();
        let [r, g, b, _] = picture.get_pixel(x * 2, y * 2).0;
        u32::from_be_bytes([0, r, g, b])
    }

    #[test]
    fn a_picture_shows_the_view_at_twice_its_size() {
        let mut hands = square();
        assert_eq!(hands.picture().unwrap().dimensions(), (400, 200));
        assert_eq!(colour(&mut hands, 25, 25), RED);
        assert_eq!(colour(&mut hands, 150, 25), WHITE);
        hands.resize(size(px(100.0), px(120.0)));
        hands.live(Duration::ZERO);
        assert_eq!(hands.picture().unwrap().dimensions(), (200, 240));
        assert_eq!(colour(&mut hands, 25, 25), RED);
    }

    #[test]
    fn mouse_and_keys_do_what_they_do_in_a_window() {
        let mut hands = square();
        let middle = hands.middle_of("square").unwrap();
        assert_eq!(middle, point(px(25.0), px(25.0)));
        hands.click(Press::Right, middle);
        assert_eq!(colour(&mut hands, 25, 25), BLUE);
        hands.click(Press::Left, middle);
        assert_eq!(colour(&mut hands, 25, 25), GREEN);

        let mut hands = square();
        assert!(hands.says("green") && !hands.says("purple"));
        // The other one has the keys: they go round by Tab.
        hands.update(|_, window, cx| window.focus_prev(cx)).unwrap();
        hands.press("Turn green").unwrap();
        assert_eq!(colour(&mut hands, 25, 25), GREEN);
    }

    /// A list as on a panel: one Tab stop, and each row has a button the arrows go to.
    struct Shelf {
        grid: Grid,
        buttons: Vec<FocusHandle>,
        pressed: Option<usize>,
    }

    const SHELF: [&str; 3] = ["shop", "database", "letters"];

    impl Shelf {
        fn new(cx: &mut Context<Self>) -> Self {
            let mut grid = Grid::new(Default::default(), cx);
            grid.holds(SHELF.len());
            Shelf {
                grid,
                buttons: SHELF.iter().map(|_| cx.focus_handle()).collect(),
                pressed: None,
            }
        }
    }

    impl Render for Shelf {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let rows: Vec<_> = (SHELF.iter().enumerate())
                .map(|(i, name)| {
                    let button = div()
                        .id(("button", i))
                        .role(Role::Button)
                        .aria_label(format!("Restart, {name}"))
                        .track_focus(&self.buttons[i].clone().tab_stop(false))
                        .size(px(10.0))
                        .on_click(cx.listener(move |this, _, _, _| this.pressed = Some(i)));
                    let row = div().id(("row", i)).h(px(20.0));
                    let row = self.grid.placed(i, row, window).role(Role::ListItem);
                    row.aria_label(*name).child(div().child(button))
                })
                .collect();
            let shelf = cx.entity().downgrade();
            let list = self
                .grid
                .frame(div().id("shelf"), window, move |key, window, cx| {
                    let _ = shelf.update(cx, |this, cx| {
                        match (key, this.grid.lit()) {
                            (GridKey::Go(Step::Right), Some(lit)) => {
                                window.focus(&this.buttons[lit], cx);
                            }
                            (GridKey::Go(step), _) => drop(this.grid.step(*step)),
                            _ => {}
                        }
                        cx.notify();
                    });
                });
            div()
                .size_full()
                .on_key_down(|e: &gpui::KeyDownEvent, window, cx| {
                    if e.keystroke.key == "tab" {
                        window.focus_next(cx);
                    }
                })
                .child(div().id("before").tab_index(0).size(px(10.0)))
                .child(list.role(Role::List).children(rows))
        }
    }

    #[test]
    fn press_gets_to_the_button_of_a_row() {
        use gpui::AppContext as _;
        let text = std::sync::Arc::new(gpui::NoopTextSystem);
        let size = size(px(200.0), px(100.0));
        let mut hands = Hands::on(text, size, |_, cx| cx.new(Shelf::new)).unwrap();
        // The app always has the keys somewhere.
        hands.update(|_, window, cx| window.focus_next(cx)).unwrap();
        // From above the list, further down it, and back up.
        for (i, name) in [(1, "database"), (2, "letters"), (0, "shop")] {
            hands.press(&format!("Restart, {name}")).unwrap();
            let pressed = hands.update(|shelf, _, _| shelf.pressed.take()).unwrap();
            assert_eq!(pressed, Some(i), "{name}");
        }
        assert!(hands.press("Restart, moon").is_err());
    }

    /// It turns blue in `ms` milliseconds.
    fn turns_blue_in(ms: u64, hands: &mut Hands<Square>) {
        let turns = |_: &mut Square, _: &mut Window, cx: &mut Context<Square>| {
            cx.spawn(async move |this, cx| {
                let timer = cx.background_executor().timer(Duration::from_millis(ms));
                timer.await;
                let _ = this.update(cx, |this, cx| this.turn(BLUE, cx));
            })
            .detach();
        };
        hands.update(turns).unwrap();
    }

    #[test]
    fn a_frame_is_as_long_however_long_its_picture_takes() {
        let mut hands = square();
        turns_blue_in(40, &mut hands);
        for (n, wanted) in [RED, RED, RED, BLUE].into_iter().enumerate() {
            assert_eq!(colour(&mut hands, 25, 25), wanted, "frame {n}");
            std::thread::sleep(Duration::from_millis(30));
            hands.frame();
        }
    }

    #[test]
    fn time_passes_as_it_does_here() {
        let mut hands = square();
        turns_blue_in(300, &mut hands);
        hands.live(Duration::from_millis(50));
        assert_eq!(colour(&mut hands, 25, 25), RED);
        hands.live(Duration::from_millis(400));
        assert_eq!(colour(&mut hands, 25, 25), BLUE);
    }
}
