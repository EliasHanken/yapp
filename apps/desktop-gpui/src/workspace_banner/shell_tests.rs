//! The banner in the shell's channel list: where it is, and what it takes.

use gpui::{Modifiers, Pixels, ScrollDelta, ScrollWheelEvent, TestAppContext, point, size};
use yapp_client_core::LooksShown;
use yapp_domain::Role;

use super::*;
use crate::avatar::rendition::tests::png;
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
    o.cx.simulate_resize(size(px(1000.0), px(400.0)));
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
    assert_eq!(banner.origin, list.origin, "right under the name");
    assert_eq!(banner.size.width, list.size.width);
    assert_eq!(
        f32::from(banner.size.height),
        height(f32::from(list.size.width))
    );
    let row = row_of_the_channel(&mut o);
    let lower = row.top() - before.top();
    assert!(lower >= banner.size.height - Theme::space(3), "{lower:?}");
    assert!(row.top() >= banner.bottom(), "nothing lies on it");

    o.cx.simulate_event(ScrollWheelEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-60.0))),
        modifiers: Modifiers::default(),
        ..ScrollWheelEvent::default()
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

#[gpui::test]
fn a_picture_that_cant_be_fetched_leaves_no_hole(cx: &mut TestAppContext) {
    let mut o = with_banners(cx, 1, |_| BannerDto::Picture {
        picture: LookPictureId::new(),
    });
    // No server here: it fails, and the room kept for it goes.
    o.run_jobs();
    assert_eq!(covers(&mut o, "workspace-banner"), None);
}

/// Thirty workspaces with a banner each: only the open one's is in memory.
#[gpui::test]
fn only_the_open_workspaces_picture_is_in_memory(cx: &mut TestAppContext) {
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
    let width = o.shell(|s, _, _| s.theme.layout.sidebar_width - 1.0);
    // The test's display has two pixels to a point, four bytes each.
    let one = (width * 2.0) as usize * (height(width) * 2.0) as usize * 4;
    for channel in channels {
        o.shell(|s, _, cx| s.select_channel(channel, cx));
        assert!(o.until(|s| s.look_banners.bytes() > 0), "it comes");
        assert_eq!(o.shell(|s, _, _| s.look_banners.bytes()), one);
    }
    println!("the open workspace's banner takes {one} bytes, with thirty workspaces");
}
