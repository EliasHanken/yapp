//! The banner in the shell's channel list: where it is, and what it takes.

use gpui::{Modifiers, Pixels, ScrollDelta, ScrollEvent, TestAppContext, point, size};
use yapp_client_core::LooksShown;
use yapp_domain::{ProfileColour, Role};
use yapp_rendition::samples::png;

use super::*;
use crate::avatar::look_banner::KEPT;
use crate::form::testing::run_jobs_until;
use crate::shell_fixture::{Opened, open, workspace};

/// `many` workspaces with a channel each, whose banner is what `of` says.
fn with_banners(
    cx: &mut TestAppContext,
    many: usize,
    of: impl Fn(usize) -> BannerDto,
) -> Opened<'_> {
    let all = (0..many).map(|n| workspace(&format!("Place {n}"), Role::Member, &["general"]));
    let mut o = open(cx, all.collect(), vec![]);
    o.shell(|s, _, cx| {
        for (n, ws) in s.workspaces.iter().enumerate() {
            let look = LookDto {
                banner: of(n),
                ..LookDto::default()
            };
            s.client.pretend_look(ws.id, look);
        }
        cx.notify();
    });
    o
}

/// What part `name` covers, from top to bottom and across.
fn covers(o: &mut Opened, name: &'static str) -> Option<gpui::Bounds<Pixels>> {
    o.cx.run_until_parked();
    o.cx.debug_bounds(name)
}

fn row_of_the_channel(o: &mut Opened) -> gpui::Bounds<Pixels> {
    let channel = o.shell(|s, _, _| s.workspaces[0].channels[0].id);
    let name: &'static str = format!("channel-row-{channel}").leak();
    covers(o, name).expect("its row")
}

#[gpui::test]
fn it_is_under_the_name_over_every_row_and_scrolls_away(cx: &mut TestAppContext) {
    let mut o = with_banners(cx, 1, |_| BannerDto::None);
    // So low that the rows don't fit under it.
    o.cx.simulate_resize(size(px(1000.0), px(200.0)));
    assert_eq!(covers(&mut o, "workspace-banner"), None, "none at first");
    let before = row_of_the_channel(&mut o);
    o.shell(|s, _, cx| {
        let look = LookDto {
            banner: BannerDto::Drawn,
            ..LookDto::default()
        };
        s.client.pretend_look(s.workspaces[0].id, look);
        cx.notify();
    });
    let list = covers(&mut o, "channels").expect("the list");
    let banner = covers(&mut o, "workspace-banner").expect("a banner");
    let inset = px(super::ROWS_INSET);
    assert_eq!(banner.left(), list.left() + inset, "over the rows");
    assert!(
        banner.top() - list.top() <= Theme::space(1),
        "right under the name"
    );
    assert_eq!(banner.size.width, list.size.width - inset * 2.0);
    assert_eq!(
        f32::from(banner.size.height),
        height(f32::from(banner.size.width))
    );
    let row = row_of_the_channel(&mut o);
    let lower = row.top() - before.top();
    assert!(lower >= banner.size.height - Theme::space(3), "{lower:?}");
    assert!(row.top() >= banner.bottom(), "nothing lies on it");

    o.cx.simulate_event(ScrollEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-60.0))),
        modifiers: Modifiers::default(),
        ..ScrollEvent::default()
    });
    let scrolled = covers(&mut o, "workspace-banner").expect("still drawn");
    assert!(scrolled.top() < list.top(), "it goes with the rows");
    assert_eq!(
        banner.top() - scrolled.top(),
        row.top() - row_of_the_channel(&mut o).top()
    );
}

#[gpui::test]
fn you_can_hide_them_all(cx: &mut TestAppContext) {
    let mut o = with_banners(cx, 1, |_| BannerDto::Drawn);
    assert!(covers(&mut o, "workspace-banner").is_some());
    o.shell(|s, _, cx| {
        let none = LooksShown {
            hides_banners: true,
            ..LooksShown::default()
        };
        s.client.set_looks_shown(none).expect("kept");
        cx.notify();
    });
    assert_eq!(covers(&mut o, "workspace-banner"), None);
}

/// What the open channel's row is filled with.
fn row_is_filled_with(o: &mut Opened) -> Option<Hsla> {
    let row = row_of_the_channel(o);
    o.cx.update(|window, _| {
        let row = row.scale(window.scale_factor());
        let quads = window.painted_quads();
        let over = quads.iter().rfind(|quad| quad.bounds == row);
        over.and_then(|quad| quad.background.as_solid())
    })
}

#[gpui::test]
fn the_open_channel_has_its_colour_unless_you_dont_want_that(cx: &mut TestAppContext) {
    let mut o = with_banners(cx, 1, |_| BannerDto::None);
    let usual = o.shell(|s, _, _| s.theme.colors.selected);
    assert_eq!(row_is_filled_with(&mut o), Some(usual), "nobody chose one");
    let tint = o.shell(|s, _, cx| {
        let look = LookDto {
            colour: Some(ProfileColour::Teal),
            ..LookDto::default()
        };
        s.client.pretend_look(s.workspaces[0].id, look);
        cx.notify();
        let ws = &s.workspaces[0];
        let look = s.client.look_for_you(ws.id);
        let icon = WorkspaceIcon::of(ws.id, &ws.name, &look, None);
        tint(&icon, &s.theme).background
    });
    assert_ne!(tint, usual);
    assert_eq!(row_is_filled_with(&mut o), Some(tint));
    o.shell(|s, _, cx| {
        let none = LooksShown {
            hides_colours: true,
            ..LooksShown::default()
        };
        s.client.set_looks_shown(none).expect("kept");
        cx.notify();
    });
    assert_eq!(row_is_filled_with(&mut o), Some(usual));
}

#[gpui::test]
fn a_picture_that_cant_be_fetched_leaves_no_hole(cx: &mut TestAppContext) {
    let mut o = with_banners(cx, 1, |_| BannerDto::Picture {
        picture: LookPictureId::new(),
    });
    let room = covers(&mut o, "workspace-banner");
    assert!(room.is_some(), "there's room for it while it may come");
    // No server here: it fails, and that room goes.
    let gone = run_jobs_until(&o.rt, o.cx, |cx| {
        cx.debug_bounds("workspace-banner").is_none()
    });
    assert!(gone);
}

/// Thirty workspaces with a banner each: the last few are in memory, and nothing is left on
/// the GPU of the others.
#[gpui::test]
fn only_the_last_few_pictures_are_in_memory(cx: &mut TestAppContext) {
    let ids: Vec<LookPictureId> = (0..30).map(|_| LookPictureId::new()).collect();
    let mut o = with_banners(cx, ids.len(), |n| BannerDto::Picture { picture: ids[n] });
    let file = png(&image::RgbaImage::from_pixel(
        1440,
        480,
        image::Rgba([90, 40, 160, 255]),
    ));
    let channels = o.shell(|s, _, _| {
        for id in &ids {
            s.client.pretend_look_picture(*id, &file).expect("written");
        }
        s.workspaces
            .iter()
            .map(|w| w.channels[0].id)
            .collect::<Vec<_>>()
    });
    // The first was asked for before its file was there.
    o.shell(|s, _, _| s.look_banners.retry());
    let width = o.shell(|s, _, _| s.theme.layout.sidebar_width - 2.0 * super::ROWS_INSET);
    // The test's display has two pixels to a point, four bytes each.
    let one = (width * 2.0) as usize * (height(width) * 2.0) as usize * 4;
    let mut all: Vec<Arc<RenderImage>> = Vec::new();
    for channel in &channels {
        o.shell(|s, _, cx| s.select_channel(*channel, cx));
        let mut last = None;
        let come = o.until(|s| {
            last = s.look_banners.pictures().pop();
            last.as_ref() != all.last()
        });
        assert!(come, "it comes");
        let last = last.expect("it's here");
        assert_eq!(last.as_bytes(0).map(<[u8]>::len), Some(one));
        all.push(last);
    }
    // Back and forth, faster than any can be made.
    for n in [0, 1, 0, 2, 0, 1, 0] {
        o.shell(|s, _, cx| s.select_channel(channels[n], cx));
    }
    let of_the_first = |s: &mut Shell| s.look_banners.pictures().pop() != all.last().cloned();
    assert!(o.until(of_the_first));
    o.run_jobs();
    let kept = o.shell(|s, _, _| s.look_banners.pictures());
    assert_eq!(kept.len(), KEPT);
    assert_eq!(kept[..KEPT - 1], all[all.len() - (KEPT - 1)..]);
    all.extend(kept.last().cloned());
    o.shell(|_, _, cx| cx.notify());
    let on_the_gpu = o.cx.update(|window, _| {
        let is_there = |one: &&Arc<RenderImage>| window.has_image_atlas_entry(one);
        all.iter().filter(is_there).cloned().collect::<Vec<_>>()
    });
    assert_eq!(on_the_gpu, kept, "all but those are given back");
    println!(
        "{KEPT} banners of thirty workspaces take {} bytes",
        KEPT * one
    );

    // One of them is there at once.
    o.shell(|s, _, cx| s.select_channel(channels[channels.len() - 1], cx));
    let shown = o.shell(|s, _, _| s.look_banners.pictures().pop());
    assert_eq!(shown.as_ref(), all.get(channels.len() - 1));

    o.shell(|s, _, cx| s.look_banners.let_go(cx));
    assert_eq!(o.shell(|s, _, _| s.look_banners.pictures().len()), 0);
}
