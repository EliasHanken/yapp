//! The stage inside the shell: how high it is, and that no tile is cut off.

use gpui::{Bounds, Pixels, TestAppContext, px, size};
use yapp_client_core::call::YourCamera;
use yapp_domain::{ChannelMedium, Role, TerminalId, UserId};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::terminal::TerminalShareDto;

use crate::shell_fixture::{Opened, open, workspace};

/// You and `others` more in the open voice room, in a window of `window`; the first of them
/// shares a terminal if `terminal`.
fn in_call(cx: &mut TestAppContext, others: usize, terminal: bool, window: [f32; 2]) -> Opened<'_> {
    let mut studio = workspace("Studio", Role::Owner, &["lounge"]);
    studio.channels[0].medium = ChannelMedium::Voice;
    let room = studio.channels[0].id;
    let mut app = open(cx, vec![studio], Vec::new());
    app.cx.simulate_resize(size(px(window[0]), px(window[1])));
    app.shell(move |s, _, cx| {
        let seat = |(i, user): (usize, UserId)| VoiceStateDto {
            user_id: user,
            channel_id: room,
            self_mute: false,
            self_deaf: false,
            sharing: None,
            camera: false,
            muted_by_staff: false,
            terminal: (terminal && i == 1).then(|| TerminalShareDto {
                id: TerminalId::new(),
                since: time::OffsetDateTime::UNIX_EPOCH,
            }),
        };
        let people = std::iter::once(s.client.user_id());
        let people = people.chain((0..others).map(|_| UserId::new()));
        let seats = people.enumerate().map(seat).collect();
        s.client.pretend_in_call(room, seats, YourCamera::Off);
        s.select_channel(room, cx);
        cx.notify();
    });
    app
}

/// Where the tiles' rows are, and the part of the stage that shows them.
fn rows_and_room(app: &mut Opened<'_>) -> [Bounds<Pixels>; 2] {
    app.cx.run_until_parked();
    ["stage-rows", "stage-tiles"].map(|what| app.cx.debug_bounds(what).expect(what))
}

#[gpui::test]
fn the_stage_grows_to_its_rows_so_no_tile_is_cut_off(cx: &mut TestAppContext) {
    for (others, terminal) in [(1, true), (2, true), (4, false)] {
        let mut app = in_call(cx, others, terminal, [860.0, 833.0]);
        let [rows, room] = rows_and_room(&mut app);
        let what = format!("{others} others, terminal: {terminal}: {rows:?} in {room:?}");
        assert!(rows.size.height > px(200.0), "more than one row: {what}");
        assert!(rows.top() >= room.top(), "{what}");
        assert!(rows.bottom() <= room.bottom(), "{what}");
    }
}

#[gpui::test]
fn a_full_room_leaves_the_messages_some_space_and_begins_at_its_first_row(cx: &mut TestAppContext) {
    let mut app = in_call(cx, 24, false, [860.0, 700.0]);
    let [rows, room] = rows_and_room(&mut app);
    assert!(rows.size.height > room.size.height, "it scrolls");
    assert_eq!(rows.top(), room.top());
    assert!(room.bottom() < px(700.0 * 0.75), "{room:?}");
}

#[gpui::test]
fn a_height_someone_chose_stays(cx: &mut TestAppContext) {
    let mut app = in_call(cx, 4, false, [860.0, 833.0]);
    app.shell(|s, _, cx| {
        s.stage_height = Some(200.0);
        cx.notify();
    });
    let [rows, room] = rows_and_room(&mut app);
    assert!(room.size.height < px(200.0), "{room:?}");
    assert_eq!(rows.top(), room.top(), "the first row is there to be seen");
}
