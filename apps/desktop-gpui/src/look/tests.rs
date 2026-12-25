use gpui::{Keystroke, point, px, size};
use yapp_client_core::Appearance;

use super::steps::{At, Press, Step, read};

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
fn a_key_has_as_many_modifiers_as_it_needs() {
    let Ok(Step::Keys(keys)) = one("key ctrl-shift-pagedown escape") else {
        panic!("keys")
    };
    let Keystroke { modifiers, key, .. } = &keys[0];
    assert!(modifiers.control && modifiers.shift && !modifiers.alt);
    assert_eq!((key.as_str(), keys[1].key.as_str()), ("pagedown", "escape"));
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
    ];
    for line in wrong {
        let said = read(&format!("light\n{line}")).unwrap_err();
        assert!(said.starts_with("line 2: "), "{line}: {said}");
    }
}

/// Drawn by the graphics card, which GitHub's machines that run our tests don't have.
#[cfg(target_os = "macos")]
mod drawn {
    use std::time::Duration;

    use gpui::{
        Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render,
        Role, StatefulInteractiveElement as _, Styled as _, Window, div, rgb,
    };

    use super::super::hands::Hands;
    use super::*;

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

    #[test]
    fn time_passes_as_it_does_here() {
        let mut hands = square();
        let turns = |_: &mut Square, _: &mut Window, cx: &mut Context<Square>| {
            cx.spawn(async |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let _ = this.update(cx, |this, cx| this.turn(BLUE, cx));
            })
            .detach();
        };
        hands.update(turns).unwrap();
        hands.live(Duration::from_millis(50));
        assert_eq!(colour(&mut hands, 25, 25), RED);
        hands.live(Duration::from_millis(400));
        assert_eq!(colour(&mut hands, 25, 25), BLUE);
    }
}
