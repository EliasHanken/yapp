//! A message with the workspace's own emoji in it, in its channel: it looks and does as any
//! other.

use gpui::{Bounds, Hsla, Modifiers, MouseButton, Pixels, Point, TestAppContext, point, px, size};
use yapp_domain::{CustomEmojiId, CustomEmojiName, Role};
use yapp_protocol::http::CustomEmojiDto;

use super::EmojiSet;
use crate::mention_pills::{Named, PillColors};
use crate::shell_fixture::{Opened, message, open, person, workspace};

const WAVE: &str = "emoji: blob_wave";

/// General with `body` in it, where `:blob_wave:` and `:ok2:` are emoji and `:lost:`'s picture
/// didn't come.
fn general<'a>(cx: &'a mut TestAppContext, body: &str) -> Opened<'a> {
    let home = workspace("Home", Role::Member, &["general"]);
    let said = message(home.channels[0].id, 1, &person("Mira"), body);
    let mut o = open(cx, vec![home.clone()], vec![said]);
    let picture = o.dir.path().join("emoji.png");
    let drawn = image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 40, 40, 255]));
    drawn.save(&picture).expect("a picture");
    let mut set = EmojiSet::default();
    for (name, image) in [
        ("blob_wave", Some(picture.clone())),
        ("ok2", Some(picture)),
        ("lost", None),
    ] {
        let emoji = CustomEmojiDto {
            id: CustomEmojiId::new(),
            workspace_id: home.id,
            name: CustomEmojiName::parse(name).expect("a name"),
            created_by: None,
        };
        set.by_name.insert(name.into(), (emoji, image));
    }
    o.shell(|s, _, cx| {
        s.custom_emoji.sets.insert(home.id, set);
        cx.notify();
    });
    o.cx.run_until_parked();
    o
}

fn text(o: &mut Opened<'_>) -> Bounds<Pixels> {
    o.cx.debug_bounds("text-0").expect("drawn")
}

/// How many boxes of `color` the message has.
fn boxes(o: &mut Opened<'_>, color: Hsla) -> usize {
    let text = text(o);
    o.cx.update(|window, cx| {
        window.refresh();
        let _ = window.draw(cx);
        let quads = window.painted_quads().into_iter();
        let boxes = quads.filter(|quad| quad.background.as_solid() == Some(color));
        let within = text.scale(window.scale_factor());
        let mut boxes: Vec<_> = boxes.map(|quad| quad.bounds).collect();
        boxes.retain(|of| within.contains(&of.center()));
        boxes.dedup();
        boxes.len()
    })
}

/// What's copied with the text from `from` to `to` selected.
fn copied(o: &mut Opened<'_>, from: Point<Pixels>, to: Point<Pixels>) -> Option<String> {
    let none = Modifiers::none();
    o.cx.simulate_mouse_down(from, MouseButton::Left, none);
    o.cx.run_until_parked();
    o.cx.simulate_mouse_move(to, MouseButton::Left, none);
    o.cx.simulate_mouse_up(to, MouseButton::Left, none);
    copy(o)
}

fn copy(o: &mut Opened<'_>) -> Option<String> {
    o.shell(|s, _, cx| s.copy_selection(cx));
    o.cx.read_from_clipboard().and_then(|c| c.text())
}

#[gpui::test]
fn beside_an_emoji_code_and_mentions_have_their_boxes(cx: &mut TestAppContext) {
    let mut o = general(cx, "@mira :blob_wave: run `cargo test` **now**");
    let t = o.shell(|s, _, _| s.theme);
    assert!(o.cx.debug_bounds(WAVE).is_some());
    assert_eq!(boxes(&mut o, t.colors.code), 1);
    let pill = PillColors::of(Named::Someone, &t).fill;
    assert_eq!(boxes(&mut o, pill), 1);
}

#[gpui::test]
fn a_link_beside_an_emoji_opens(cx: &mut TestAppContext) {
    let mut o = general(cx, "[the docs](https://a.example/docs) :blob_wave:");
    // Else it asks first.
    o.shell(|s, _, _| s.trusted_hosts.insert("a.example".into()));
    let at = text(&mut o).origin + point(px(12.), px(10.));
    o.cx.simulate_click(at, Modifiers::none());
    o.cx.run_until_parked();
    assert_eq!(o.cx.opened_url().as_deref(), Some("https://a.example/docs"));
}

/// By key the question quotes what the link is seen to say, as with a right-click on it.
#[gpui::test]
fn by_key_a_links_words_are_as_theyre_read(cx: &mut TestAppContext) {
    for (body, says) in [
        ("[hi :ok2:](https://a.example/x)", Some("hi :ok2:")),
        (":blob_[wave:](https://a.example/x)", Some(":blob_wave:")),
        // Nothing of it is drawn.
        ("[:blob_](https://a.example/x)wave:", None),
    ] {
        let mut o = general(cx, body);
        let link = o.shell(|s, _, _| {
            let row = s.list.as_mut().and_then(|list| list.row(0));
            s.links_of(&row.expect("the message"))
        });
        let words = link.into_iter().next().map(|(words, _)| words);
        assert_eq!(words.as_deref(), says, "{body}");
    }
}

#[gpui::test]
fn a_selection_over_an_emoji_copies_its_name(cx: &mut TestAppContext) {
    let mut o = general(cx, "so **good** :blob_wave: yes :lost:");
    let all = text(&mut o);
    let (from, to) = (all.origin + point(px(1.), px(8.)), all.top_right());
    let to = to + point(px(-1.), px(8.));
    let whole = copied(&mut o, from, to);
    assert_eq!(whole.as_deref(), Some("so good :blob_wave: yes :lost:"));

    // Half of it isn't a thing: all or nothing.
    let wave = o.cx.debug_bounds(WAVE).expect("drawn");
    let near_its_end = point(wave.right() - px(4.), wave.center().y);
    let some = copied(&mut o, from, near_its_end);
    assert_eq!(some.as_deref(), Some("so good :blob_wave:"));

    let none = Modifiers::none();
    for clicks in [1, 2] {
        o.cx.simulate_event(gpui::MouseDownEvent {
            position: wave.center(),
            button: MouseButton::Left,
            modifiers: none,
            click_count: clicks,
            first_mouse: false,
        });
        o.cx.simulate_mouse_up(wave.center(), MouseButton::Left, none);
    }
    assert_eq!(copy(&mut o).as_deref(), Some(":blob_wave:"));
}

/// At every width it's inside the message, and two beside each other don't overlap.
#[gpui::test]
fn emoji_wrap_with_the_words(cx: &mut TestAppContext) {
    let body = "Thermos is washed :blob_wave::ok2: and **the list** is done, how many apples";
    let mut o = general(cx, body);
    let mut tops = std::collections::HashSet::new();
    for width in (700..1300).step_by(20) {
        o.cx.simulate_resize(size(px(width as f32), px(700.)));
        o.cx.run_until_parked();
        let text = text(&mut o);
        let wave = o.cx.debug_bounds(WAVE).expect("drawn");
        let ok = o.cx.debug_bounds("emoji: ok2").expect("drawn");
        for emoji in [wave, ok] {
            assert!(emoji.left() >= text.left() - px(1.), "{width}: {emoji:?}");
            assert!(emoji.right() <= text.right() + px(1.), "{width}: {emoji:?}");
            assert!(emoji.top() >= text.top() - px(1.), "{width}: {emoji:?}");
            assert!(emoji.bottom() <= text.bottom() + px(1.), "{width}");
        }
        assert!(!wave.intersects(&ok) || wave.right() - ok.left() < px(1.));
        tops.insert(f32::from(wave.top() - text.top()) as i32);
    }
    assert!(!tops.is_empty());
}

#[gpui::test]
fn alone_theyre_large_and_in_code_they_stay_text(cx: &mut TestAppContext) {
    let among = {
        let o = general(cx, "hi :blob_wave:");
        o.cx.debug_bounds(WAVE).expect("drawn").size.width
    };
    let mut o = general(cx, ":blob_wave: :ok2:");
    let alone = o.cx.debug_bounds(WAVE).expect("drawn");
    assert!(alone.size.width > among * 1.5, "{among} {alone:?}");
    let text = text(&mut o);
    assert!(text.top() <= alone.top() && alone.bottom() <= text.bottom());
    assert!(text.left() <= alone.left(), "{text:?} {alone:?}");
    let other = o.cx.debug_bounds("emoji: ok2").expect("drawn");
    assert!(alone.right() < other.left(), "{alone:?} {other:?}");

    let o = general(cx, "`:blob_wave:` :lost:\n```\n:ok2:\n```");
    assert!(o.cx.debug_bounds(WAVE).is_none());
    assert!(o.cx.debug_bounds("emoji: ok2").is_none());
}

/// Words beside a code block have theirs.
#[gpui::test]
fn a_message_with_a_code_block_has_emoji_too(cx: &mut TestAppContext) {
    let o = general(cx, "look :blob_wave:\n```\n:ok2:\n```");
    assert!(o.cx.debug_bounds(WAVE).is_some());
    assert!(o.cx.debug_bounds("emoji: ok2").is_none());
}
