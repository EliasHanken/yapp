//! In the smallest window, and with names as long as they may be, what's at the end of a row
//! is still there to see and press.

use time::{Duration, OffsetDateTime};
use yapp_domain::InviteId;
use yapp_protocol::http::InviteDto;
use yapp_protocol::peace::TimeoutDto;

use super::*;

/// Someone whose name and username are both long.
fn long_named() -> UserDto {
    let mut user = member(Role::Member).user;
    user.display_name = "Maximiliana Featherstonehaugh-Cholmondeley the Third".into();
    user.username = "maximiliana_featherstonehaugh".into();
    user
}

/// The page `tab` of the owner in the smallest window, filled in by `fill`.
fn narrow(cx: &mut TestAppContext, tab: RunPage, fill: impl FnOnce(&mut RunPanel)) -> Page<'_> {
    let p = page(cx, Standing::built_in(Role::Owner), tab);
    (p.cx).simulate_resize(size(px(crate::NARROWEST_WINDOW), px(400.0)));
    p.view.update(p.cx, |run, cx| {
        // What was asked for as it opened is answered by this.
        run._tasks.clear();
        fill(run);
        cx.notify();
    });
    p.cx.run_until_parked();
    p
}

impl Page<'_> {
    /// Fails unless `what` is drawn, and ends inside the part of the page that's scrolled.
    #[track_caller]
    fn fits(&mut self, what: &'static str) {
        let at = self.cx.debug_bounds(what).expect(what);
        let page = self.view.read_with(self.cx, |p, _| p.frame.scroll.bounds());
        assert!(
            at.left() >= page.left() && at.right() <= page.right(),
            "{what} at {at:?}, in {page:?}"
        );
    }
}

#[gpui::test]
fn a_long_name_leaves_room_for_unban(cx: &mut TestAppContext) {
    let mut p = narrow(cx, RunPage::Bans, |run| {
        run.bans = Some(Remote::Loaded(vec![BanDto {
            user: long_named(),
            banned_by: None,
            reason: String::new(),
            at: OffsetDateTime::UNIX_EPOCH,
        }]));
    });
    p.fits("unban");
}

#[gpui::test]
fn a_long_name_leaves_room_to_lift_a_time_out(cx: &mut TestAppContext) {
    let mut p = narrow(cx, RunPage::People, |run| {
        run.peace.timeouts = Some(Remote::Loaded(vec![TimeoutDto {
            user: long_named(),
            until: OffsetDateTime::UNIX_EPOCH,
            reason: String::new(),
        }]));
    });
    p.fits("lift-timeout");
}

#[gpui::test]
fn a_link_can_be_revoked_in_the_smallest_window(cx: &mut TestAppContext) {
    for creates_accounts in [true, false] {
        let mut p = narrow(cx, RunPage::Invites, |run| {
            // Who made it may take it back.
            let mut made_by = long_named();
            made_by.id = run.me;
            run.invites = Some(Remote::Loaded(vec![InviteDto {
                id: InviteId::new(),
                workspace_id: None,
                workspace_name: None,
                max_uses: 100,
                uses: 42,
                creates_accounts,
                landing_channel_id: None,
                created_at: OffsetDateTime::UNIX_EPOCH,
                expires_at: OffsetDateTime::now_utc() + Duration::days(6),
                created_by: Some(made_by),
            }]));
        });
        p.fits("revoke-link");
    }
}
