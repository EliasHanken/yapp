use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    Context, Entity, ImgResourceLoader, IntoElement, ParentElement as _, Render, RenderImage,
    Resource, Styled as _, TestAppContext, VisualTestContext, Window, div, px,
};
use yapp_domain::Role;
use yapp_protocol::http::{AttachmentDto, MessageDto};

use super::testing::{frames, gif_file};
use super::{Turn, moving_picture};
use crate::attachments::LocalFile;
use crate::gallery::testing::image;
use crate::shell_fixture::{Opened, message, open, person, workspace};

const SECOND: Duration = Duration::from_secs(1);

/// How often the screen is drawn here: 250 times a second.
const REFRESH: Duration = Duration::from_millis(4);

/// A picture whose frames stay for `delays`, in milliseconds.
fn picture(delays: &[u32]) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(frames(delays)))
}

/// Pictures below each other, `down` from the top of the window.
struct Page {
    pictures: Vec<Arc<RenderImage>>,
    down: f32,
    /// How often it was drawn.
    draws: usize,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.draws += 1;
        let pictures = self.pictures.iter().enumerate().map(|(i, picture)| {
            moving_picture(("picture", i), picture.clone(), |p| p.size(px(40.0)))
        });
        let below = div().pt(px(self.down)).children(pictures);
        div().size_full().overflow_hidden().child(below)
    }
}

/// `pictures` in a window that's in front.
fn page(
    cx: &mut TestAppContext,
    pictures: Vec<Arc<RenderImage>>,
) -> (Entity<Page>, &mut VisualTestContext) {
    cx.update(|cx| cx.set_reduce_motion(false));
    let (page, cx) = cx.add_window_view(|_, _| Page {
        pictures,
        down: 0.0,
        draws: 0,
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (page, cx)
}

/// `time` goes by. When the page was drawn meanwhile, in milliseconds, to the refresh.
fn drawn_in(page: &Entity<Page>, cx: &mut VisualTestContext, time: Duration) -> Vec<u128> {
    let draws = |cx: &mut VisualTestContext| page.read_with(cx, |page, _| page.draws);
    let mut at = Vec::new();
    let mut gone = Duration::ZERO;
    while gone < time {
        let before = draws(cx);
        gone += REFRESH;
        cx.executor().advance_clock(REFRESH);
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        at.extend(vec![gone.as_millis(); draws(cx) - before]);
    }
    at
}

/// Whether frame `ix` of `picture` has been drawn.
fn seen(cx: &mut VisualTestContext, picture: &RenderImage, ix: usize) -> bool {
    cx.update(|window, _| window.has_image_frame_atlas_entry(picture.id, ix))
}

#[gpui::test]
fn it_is_drawn_again_when_its_next_frame_comes_and_not_before(cx: &mut TestAppContext) {
    let gif = picture(&[100; 10]);
    let (page, cx) = page(cx, vec![gif.clone()]);
    assert!(seen(cx, &gif, 0) && !seen(cx, &gif, 1));
    assert_eq!(drawn_in(&page, cx, Duration::from_millis(96)), []);
    assert_eq!(drawn_in(&page, cx, REFRESH), [4]);
    assert!(seen(cx, &gif, 1) && !seen(cx, &gif, 2));
    assert_eq!(drawn_in(&page, cx, SECOND).len(), 10);
    // Each frame goes to the graphics card once, and stays.
    let all = cx.update(|window, _| window.has_image_atlas_entry(&gif));
    assert!(all);
}

#[gpui::test]
fn each_frame_stays_for_its_own_time(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, vec![picture(&[100, 300, 60])]);
    let drawn = drawn_in(&page, cx, SECOND);
    assert_eq!(drawn, [100, 400, 460, 560, 860, 920]);
}

#[gpui::test]
fn a_frame_of_10_ms_or_less_stays_for_100_as_in_a_browser(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, vec![picture(&[0, 10, 11, 20])]);
    let drawn = drawn_in(&page, cx, Duration::from_millis(240));
    // The last two end at 211 and 231, and come at the refresh after that.
    assert_eq!(drawn, [100, 200, 212, 232]);
}

#[test]
fn being_late_doesnt_add_up_and_no_frame_is_left_out() {
    let ms = Duration::from_millis;
    let (gif, start) = (picture(&[20; 30]), Instant::now());
    let mut turn = Turn::default();
    assert_eq!(turn.go_on(&gif, start, start), start + ms(20));
    // Drawn 15 ms late: the next frame has 5 ms left.
    assert_eq!(turn.go_on(&gif, start, start + ms(35)), start + ms(40));
    assert_eq!(turn.frame, 1);
    // So late that the next one is due already: it comes at the next refresh.
    assert_eq!(turn.go_on(&gif, start, start + ms(75)), start + ms(60));
    assert_eq!(turn.frame, 2);
}

#[test]
fn after_a_sleep_it_goes_on_at_its_own_speed() {
    let ms = Duration::from_millis;
    let (gif, start) = (picture(&[100; 10]), Instant::now());
    let mut turn = Turn::default();
    turn.go_on(&gif, start, start);
    // An hour later: the next frame, for its whole time.
    let awake = start + 3600 * SECOND;
    assert_eq!(turn.go_on(&gif, start, awake), awake + ms(100));
    assert_eq!(turn.frame, 1);
}

#[gpui::test]
fn a_picture_with_one_frame_is_drawn_once(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, vec![picture(&[100])]);
    assert_eq!(drawn_in(&page, cx, SECOND), []);
}

#[gpui::test]
fn two_play_beside_each_other_each_at_its_own_speed(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, vec![picture(&[200, 200]), picture(&[300, 300])]);
    let drawn = drawn_in(&page, cx, SECOND);
    assert_eq!(drawn, [200, 300, 400, 600, 800, 900, 1000]);
}

#[gpui::test]
fn the_same_one_twice_is_drawn_no_more_often(cx: &mut TestAppContext) {
    let gif = picture(&[200, 200]);
    let (page, cx) = page(cx, vec![gif.clone(), gif]);
    assert_eq!(drawn_in(&page, cx, SECOND), [200, 400, 600, 800, 1000]);
}

/// Pictures with these frames come one after the other, as files do.
fn come_one_by_one(page: &Entity<Page>, cx: &mut VisualTestContext, delays: &[&[u32]]) {
    for delays in delays {
        drawn_in(page, cx, Duration::from_millis(36));
        page.update(cx, |page, cx| {
            page.pictures.push(picture(delays));
            cx.notify();
        });
        cx.run_until_parked();
    }
    drawn_in(page, cx, SECOND);
}

#[gpui::test]
fn those_that_came_one_after_the_other_are_drawn_together(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, vec![picture(&[100; 10])]);
    come_one_by_one(&page, cx, &[&[100; 7], &[100; 10], &[100; 3]]);
    assert_eq!(drawn_in(&page, cx, SECOND).len(), 10);
    // One twice as quick, and one whose frames don't all stay as long.
    come_one_by_one(&page, cx, &[&[50; 10], &[100, 300, 200]]);
    assert_eq!(drawn_in(&page, cx, SECOND).len(), 20);
}

#[gpui::test]
fn one_waits_a_moment_for_the_others_and_not_for_a_whole_slow_frame(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, vec![picture(&[100; 10])]);
    drawn_in(&page, cx, Duration::from_millis(36));
    let slow = picture(&[2000, 2000]);
    page.update(cx, |page, cx| {
        page.pictures.push(slow.clone());
        cx.notify();
    });
    cx.run_until_parked();
    drawn_in(&page, cx, 2 * SECOND);
    assert!(!seen(cx, &slow, 1), "it begins in step with the first one");
    drawn_in(&page, cx, Duration::from_millis(100));
    assert!(seen(cx, &slow, 1));
}

#[gpui::test]
fn it_rests_while_the_system_asks_for_less_motion(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, vec![picture(&[100; 3])]);
    assert_eq!(drawn_in(&page, cx, SECOND).len(), 10);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    assert_eq!(drawn_in(&page, cx, SECOND), []);
    cx.update(|_, cx| cx.set_reduce_motion(false));
    assert_eq!(drawn_in(&page, cx, SECOND).len(), 10);
}

#[gpui::test]
fn it_rests_behind_another_window_and_goes_on_afterwards(cx: &mut TestAppContext) {
    let gif = picture(&[100; 30]);
    let (page, cx) = page(cx, vec![gif.clone()]);
    assert_eq!(drawn_in(&page, cx, SECOND).len(), 10);
    cx.deactivate_window();
    assert_eq!(drawn_in(&page, cx, 10 * SECOND), []);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    // From the frame it was at, with that one's whole time, and no hurry to catch up.
    assert_eq!(drawn_in(&page, cx, Duration::from_millis(200)), [100, 200]);
    assert!(seen(cx, &gif, 12) && !seen(cx, &gif, 13));
}

#[gpui::test]
fn one_that_was_taken_away_leaves_no_timer(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, vec![picture(&[100; 3])]);
    assert_eq!(drawn_in(&page, cx, SECOND).len(), 10);
    page.update(cx, |page, cx| {
        page.pictures.clear();
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(drawn_in(&page, cx, SECOND), []);
}

#[gpui::test]
fn one_that_was_scrolled_out_of_sight_waits(cx: &mut TestAppContext) {
    let gif = picture(&[100; 30]);
    let (page, cx) = page(cx, vec![gif.clone()]);
    assert_eq!(drawn_in(&page, cx, SECOND).len(), 10);
    let scroll = |down: f32, cx: &mut VisualTestContext| {
        page.update(cx, |page, cx| {
            page.down = down;
            cx.notify();
        });
        cx.run_until_parked();
    };
    scroll(10_000.0, cx);
    assert_eq!(drawn_in(&page, cx, 10 * SECOND), []);
    scroll(0.0, cx);
    assert_eq!(drawn_in(&page, cx, Duration::from_millis(200)), [100, 200]);
    assert!(seen(cx, &gif, 12) && !seen(cx, &gif, 13));
}

/// Each place in the app where one plays: in a message, as a sticker, and in full size.
#[gpui::test]
fn wherever_one_plays_the_app_rests_between_its_frames(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let home = workspace("Home", Role::Member, &["general"]);
    let channel = home.channels[0].id;
    let [mut cat, mut dog, mut owl] = ["cat.gif", "dog.gif", "owl.gif"].map(image);
    for file in [&mut cat, &mut dog, &mut owl] {
        file.content_type = "image/gif".into();
    }
    dog.sticker = true;
    let said = |n, file: &AttachmentDto| MessageDto {
        attachments: vec![file.clone()],
        ..message(channel, n, &mira, "")
    };
    let mut o = open(cx, vec![home], vec![said(1, &cat), said(2, &dog)]);
    o.cx.update(|_, cx| cx.set_reduce_motion(false));
    o.bring_to_front();
    // A refresh of the screen, and how much waited for it. One thing always does here: the
    // mark of the first frame, which nothing paints (`shell::when_painted`).
    let refresh = |cx: &mut VisualTestContext| {
        let waited = cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        waited
    };
    let rests = |cx: &mut VisualTestContext| {
        for _ in 0..3 {
            cx.executor().advance_clock(SECOND);
            refresh(cx);
        }
    };
    // The window has just opened, and the message field takes its shape.
    rests(o.cx);
    let dir = tempfile::tempdir().expect("a folder");
    for (file, full_size) in [(cat, false), (dog, false), (owl, true)] {
        let path = dir.path().join(&file.name);
        std::fs::write(&path, gif_file(&[100, 100, 100])).expect("written");
        let without = refresh(o.cx);
        assert_eq!(without, 1, "only the mark");
        o.shell(|s, window, cx| {
            s.local_files
                .insert(file.id, LocalFile::Ready(path.clone()));
            if full_size {
                s.open_image_viewer(file.clone(), window, cx);
            }
            cx.notify();
        });
        // What else moves as it's opened comes to rest.
        rests(o.cx);
        let name = &file.name;
        let file = Resource::Path(path.into());
        let picture =
            o.cx.update(|window, cx| window.get_asset::<ImgResourceLoader>(&file, cx));
        let picture = picture.expect("read").expect("a picture");
        for _ in 0..100 {
            o.cx.executor().advance_clock(REFRESH);
            assert_eq!(refresh(o.cx), without, "{name} asks for the next refresh");
        }
        let all = (o.cx).update(|window, _| window.has_image_atlas_entry(&picture));
        assert!(all, "{name} plays");
    }
}

/// Under what covers the window nobody sees one play: the chat isn't drawn for it. One in what
/// covers it plays.
#[gpui::test]
fn one_rests_under_a_dialog_and_goes_on_after_it(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Member, &["general"]);
    let channel = home.channels[0].id;
    let [mut cat, mut owl] = ["cat.gif", "owl.gif"].map(image);
    for file in [&mut cat, &mut owl] {
        file.content_type = "image/gif".into();
    }
    let said = MessageDto {
        attachments: vec![cat.clone()],
        ..message(channel, 1, &person("Mira"), "")
    };
    let mut o = open(cx, vec![home], vec![said]);
    o.cx.update(|_, cx| cx.set_reduce_motion(false));
    o.bring_to_front();
    let dir = tempfile::tempdir().expect("a folder");
    let kept = |file: &AttachmentDto| {
        let path = dir.path().join(&file.name);
        std::fs::write(&path, gif_file(&[100, 100, 100])).expect("written");
        path
    };
    let (small, large) = (kept(&cat), kept(&owl));
    o.shell(|s, _, cx| {
        s.local_files.insert(cat.id, LocalFile::Ready(small));
        s.local_files
            .insert(owl.id, LocalFile::Ready(large.clone()));
        cx.notify();
    });
    let goes_by = |o: &mut Opened<'_>| {
        for _ in 0..500 {
            o.cx.executor().advance_clock(REFRESH);
            o.cx.update(|window, cx| window.simulate_next_frame(cx));
            o.cx.run_until_parked();
        }
        o.shell(|s, _, cx| s.sections.messages.read(cx).drawn)
    };
    // How often the chat is drawn in two seconds, once what else moves is at rest.
    let chat_drawn = |o: &mut Opened<'_>| {
        let before = goes_by(o);
        goes_by(o) - before
    };
    assert!(chat_drawn(&mut o) > 10, "it plays");
    o.shell(|s, window, cx| s.toggle_settings(window, cx));
    assert!(chat_drawn(&mut o) < 3, "nobody sees it");
    o.shell(|s, window, cx| s.close_modal(window, cx));
    assert!(chat_drawn(&mut o) > 10, "it goes on");
    o.shell(|s, window, cx| s.open_image_viewer(owl, window, cx));
    goes_by(&mut o);
    let file = Resource::Path(large.into());
    let picture =
        o.cx.update(|window, cx| window.get_asset::<ImgResourceLoader>(&file, cx));
    let picture = picture.expect("read").expect("a picture");
    let all = (o.cx).update(|window, _| window.has_image_atlas_entry(&picture));
    assert!(all, "the one over it plays");
}
