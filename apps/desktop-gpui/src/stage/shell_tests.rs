//! The stage in the shell: everyone in the call is seen whole, however small it is.

use gpui::{Bounds, Pixels, TestAppContext, px, size};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::{ShareDto, ShareKind};

use crate::shell_fixture::{Opened, open, workspace};

fn seat(room: ChannelId, user: UserId, shares: bool) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: room,
        self_mute: false,
        self_deaf: false,
        sharing: shares.then_some(ShareDto {
            kind: Some(ShareKind::Screen),
            since: OffsetDateTime::UNIX_EPOCH,
        }),
        camera: false,
        muted_by_staff: false,
    }
}

/// You in the lounge's call with `others`, the first of them sharing.
fn in_the_lounge(cx: &mut TestAppContext, others: usize) -> (Opened<'_>, Vec<UserId>) {
    let mut home = workspace("Home", Role::Member, &["lounge"]);
    home.channels[0].medium = ChannelMedium::Voice;
    let lounge = home.channels[0].id;
    let mut o = open(cx, vec![home], vec![]);
    let people = o.shell(|s, _, cx| {
        let mut people: Vec<UserId> = (0..others).map(|_| UserId::new()).collect();
        people.push(s.client.user_id());
        let seats = people
            .iter()
            .map(|user| seat(lounge, *user, *user == people[0]));
        s.client.pretend_in_voice(lounge, seats.collect());
        s.select_channel(lounge, cx);
        cx.notify();
        people
    });
    (o, people)
}

fn bounds(o: &mut Opened<'_>, what: String) -> Bounds<Pixels> {
    // Its name is wanted for as long as the program runs.
    let what: &'static str = what.leak();
    o.cx.debug_bounds(what)
        .unwrap_or_else(|| panic!("no {what}"))
}

#[gpui::test]
fn a_share_and_everyone_are_whole_at_every_size(cx: &mut TestAppContext) {
    let (mut o, people) = in_the_lounge(cx, 1);
    let mut tiles: Vec<String> = people.iter().map(|user| format!("tile-{user}")).collect();
    tiles.push("share-tile".into());
    let widths = [crate::NARROWEST_WINDOW, 720.0, 1012.0, 1200.0, 1920.0];
    for (wide, high) in widths
        .into_iter()
        .flat_map(|w| [400.0, 600.0, 833.0, 1080.0].map(|h| (w, h)))
    {
        o.cx.simulate_resize(size(px(wide), px(high)));
        o.cx.run_until_parked();
        let room = bounds(&mut o, "stage-tiles".into());
        for tile in &tiles {
            let is = bounds(&mut o, tile.clone());
            assert!(
                is.top() >= room.top() - px(0.5)
                    && is.bottom() <= room.bottom() + px(0.5)
                    && is.left() >= room.left() - px(0.5)
                    && is.right() <= room.right() + px(0.5),
                "at {wide} × {high}: {tile} is {is:?}, in {room:?}"
            );
        }
    }
}

#[gpui::test]
fn a_crowd_that_doesnt_fit_starts_at_the_top(cx: &mut TestAppContext) {
    let (mut o, people) = in_the_lounge(cx, 60);
    o.cx.simulate_resize(size(px(crate::NARROWEST_WINDOW), px(400.0)));
    o.cx.run_until_parked();
    let room = bounds(&mut o, "stage-tiles".into());
    let first = bounds(&mut o, "share-tile".into());
    assert!(
        first.top() >= room.top(),
        "{first:?} in {room:?}, {} people",
        people.len()
    );
}
