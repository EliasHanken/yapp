//! Two shares of one person at once (issue #737), in the shell: someone else's are watched one
//! by one.

use std::collections::HashSet;

use gpui::TestAppContext;
use yapp_client_core::call::{ShareId, YourCamera};
use yapp_domain::UserId;
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::{ShareDto, ShareKind};

use super::shell_tests::can_share;
use crate::shell_fixture::Opened;
use crate::stage::{TileAction, TileId};

/// Ada shares her screen and a window. Opening one asks for that one alone.
#[gpui::test]
fn watching_one_doesnt_watch_the_other(cx: &mut TestAppContext) {
    let (mut o, _call) = can_share(cx, YourCamera::Off);
    let ada = UserId::new();
    let since = time::OffsetDateTime::UNIX_EPOCH;
    let shares = |kind| {
        Some(ShareDto {
            kind: Some(kind),
            since,
        })
    };
    o.shell(|s, _, cx| {
        let lounge = s.channel.expect("the lounge");
        let mut seats = s.client.voice_in(lounge);
        let you = seats[0];
        seats.push(VoiceStateDto {
            user_id: ada,
            sharing: shares(ShareKind::Screen),
            second_share: shares(ShareKind::Window),
            ..you
        });
        s.client.pretend_in_voice(lounge, seats);
        cx.notify();
    });
    o.cx.run_until_parked();
    let [first, second] = ShareId::both(ada);
    let watched = |o: &mut Opened<'_>| o.shell(|s, _, _| s.client.watched_shares());
    let act = |o: &mut Opened<'_>, share, action| {
        o.shell(|s, window, cx| s.tile_does(TileId::Share(share), action, window, cx));
        o.cx.run_until_parked();
    };
    act(&mut o, second, TileAction::Watch);
    assert_eq!(watched(&mut o), HashSet::from([second]));
    o.shell(|s, _, _| {
        let tile = |share| s.brings(TileId::Share(share)).expect("a tile");
        assert_eq!(tile(second).volume, None, "it has no sound");
    });
    act(&mut o, first, TileAction::Watch);
    assert_eq!(watched(&mut o), HashSet::from([first, second]));
    act(&mut o, first, TileAction::StopWatching);
    assert_eq!(
        watched(&mut o),
        HashSet::from([second]),
        "the other plays on"
    );
}
