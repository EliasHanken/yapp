//! Ids can't be trusted across servers: one can hand out the same channel, message, picture or
//! person as another. Here are Ida on server A, Ida on server B, who has the same id there, and
//! Bob on server A, all in one app and with the same ids everywhere. Nothing of one may show up
//! in, replace or close another's.
//!
//! What the whole app keeps, and so has an [`AccountKey`] in its key:
//! - notifications and where their clicks lead (`notifications.rs`, `notifications/hooks.rs`):
//!   here
//! - pictures and banners that were made (`avatar/shared.rs`, `avatar/banner.rs`): here
//! - work that isn't saved yet, each tested beside its page with [`others_with_the_same_ids`]
//!   or [`keys`]: your profile (`profile_editor.rs`), roles (`running/roles.rs`), a community's
//!   look (`running/look/left.rs`), who may what in a channel (`channel_access.rs`), who sees a
//!   doc (`docs/access.rs`) and comments (`docs/comments.rs`)
//! - who can be named in Docs (`docs/nameable.rs`)

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AppContext as _, Entity, RenderImage, SharedString, SystemNotificationResponse, TestAppContext,
    VisualTestContext, WindowHandle,
};
use tempfile::TempDir;
use tokio::runtime::Runtime;
use uuid::Uuid;
use yapp_client_core::{AccountKey, ClientHandle};
use yapp_domain::{ChannelId, LookPictureId, ProfileImageId, Role, UserId};

use crate::avatar::{BannerFile, BannerRoom, PictureId, ProfileImages};
use crate::form::testing::run_jobs_until;
use crate::job::Jobs;
use crate::shell::Shell;
use crate::shell_fixture::{message, person, workspace};

const A: &str = "https://a.example";
const B: &str = "https://b.example";

/// Ida on A, Ida on B and Bob on A.
fn accounts() -> [(&'static str, UserId); 3] {
    let [ida, bob] = [1, 2].map(|n| UserId::from_uuid(Uuid::from_u128(n)));
    [(A, ida), (B, ida), (A, bob)]
}

/// The keys of Ida on A, Ida on B and Bob on A.
pub(crate) fn keys() -> [AccountKey; 3] {
    accounts().map(|(server, user)| AccountKey::new(&server.parse().expect("an address"), user))
}

fn client_of(server: &str, user: UserId) -> (ClientHandle, TempDir) {
    let dir = tempfile::tempdir().expect("a folder");
    let server = server.parse().expect("an address");
    let client = ClientHandle::open_offline_at(&dir.path().join("cache.db"), user, server);
    (client.expect("a client"), dir)
}

/// Whoever has the id of `client`'s account on another server, and somebody else on its own.
pub(crate) fn others_with_the_same_ids(client: &ClientHandle) -> [(ClientHandle, TempDir); 2] {
    [
        client_of(B, client.user_id()),
        client_of(&client.server_address(), UserId::new()),
    ]
}

/// The three in one app, each in a window of its own.
struct Three {
    cx: TestAppContext,
    windows: [WindowHandle<Shell>; 3],
    /// What you read first, and a channel you don't. They're the same for all three.
    general: ChannelId,
    plans: ChannelId,
    _rt: Runtime,
    _dirs: [TempDir; 3],
}

const WHOSE: [&str; 3] = ["Ida on A", "Ida on B", "Bob on A"];

fn three(cx: &mut TestAppContext) -> Three {
    cx.update(crate::keys::bind_keys);
    cx.update(|cx| cx.set_app_identity("test", "Test"));
    let rt = tokio::runtime::Builder::new_current_thread();
    let rt = { rt }.enable_all().build().expect("a runtime");
    let home = workspace("Home", Role::Member, &["general", "plans"]);
    let (general, plans) = (home.channels[0].id, home.channels[1].id);
    let said = message(plans, 1, &person("Mira"), "");
    let clients = accounts().map(|(server, user)| client_of(server, user));
    let mut whose = WHOSE.into_iter();
    let (windows, dirs): (Vec<_>, Vec<_>) = (clients.into_iter())
        .map(|(client, dir)| {
            let mut said = said.clone();
            said.body = format!("@offline to {}", whose.next().expect("three"));
            let cache = client.cache_for_tests();
            rt.block_on(cache.upsert_directory(vec![home.clone()], Vec::new()))
                .expect("kept");
            let jobs = Jobs::on(rt.handle());
            let window = cx.add_window(|window, cx| {
                let mut shell = Shell::new(jobs, client, false, None, Rc::default(), window, cx);
                let mut notices = crate::notifications::Notices::default();
                notices.online(Default::default());
                shell.notifications = Some(notices);
                shell.window_active = false;
                shell.select_channel(general, cx);
                shell.start_notifications(cx);
                shell
            });
            cx.run_until_parked();
            rt.block_on(cache.apply_messages(vec![said])).expect("kept");
            (window, dir)
        })
        .unzip();
    let mut three = Three {
        cx: cx.clone(),
        windows: windows.try_into().expect("three"),
        general,
        plans,
        _rt: rt,
        _dirs: dirs.try_into().expect("three"),
    };
    // Nobody is connected: what was caught up on is what was there.
    three.each(|shell, _| {
        let notices = shell.notifications.as_mut().expect("they're on");
        notices.online(Default::default());
    });
    three
}

impl Three {
    fn shell<R>(
        &mut self,
        nth: usize,
        act: impl FnOnce(&mut Shell, &mut gpui::Context<Shell>) -> R,
    ) -> R {
        let did = (self.windows[nth]).update(&mut self.cx, |shell, _, cx| act(shell, cx));
        self.cx.run_until_parked();
        did.expect("an open window")
    }

    fn each(&mut self, act: impl Fn(&mut Shell, &mut gpui::Context<Shell>)) {
        for nth in 0..3 {
            self.shell(nth, &act);
        }
    }

    /// The notifications there are: what they say, and their tags.
    fn there(&self) -> Vec<(String, SharedString)> {
        let there = self.cx.delivered_system_notifications().into_iter();
        there.map(|n| (n.body.to_string(), n.tag)).collect()
    }

    fn press(&mut self, tag: &SharedString) {
        let response = SystemNotificationResponse {
            tag: tag.clone(),
            action_id: None,
        };
        self.cx.simulate_system_notification_response(response);
        self.cx.run_until_parked();
    }

    fn open_channels(&mut self) -> [Option<ChannelId>; 3] {
        std::array::from_fn(|nth| self.shell(nth, |shell, _| shell.channel))
    }

    /// Each window goes, and what it held with it.
    fn end(mut self) {
        for window in self.windows {
            let _ = window.update(&mut self.cx, |_, window, _| window.remove_window());
        }
        self.cx.run_until_parked();
    }
}

#[gpui::test]
fn a_message_in_the_same_channel_of_each_is_told_and_leads_to_its_own(cx: &mut TestAppContext) {
    let mut three = three(cx);
    let (general, plans) = (three.general, three.plans);
    three.each(|shell, cx| shell.notify_messages(plans, cx));
    let there = three.there();
    let said: Vec<&str> = there.iter().map(|(body, _)| body.as_str()).collect();
    let all = WHOSE.map(|whose| format!("@offline to {whose}"));
    assert_eq!(said, all, "none took another's place");

    assert_eq!(three.open_channels(), [Some(general); 3]);
    three.press(&there[1].1);
    let only_b = [Some(general), Some(plans), Some(general)];
    assert_eq!(three.open_channels(), only_b);
    three.press(&there[2].1);
    let not_ida_on_a = [Some(general), Some(plans), Some(plans)];
    assert_eq!(three.open_channels(), not_ida_on_a);
    three.end();
}

#[gpui::test]
fn taking_one_away_leaves_the_others(cx: &mut TestAppContext) {
    let mut three = three(cx);
    let plans = three.plans;
    for (nth, whose) in WHOSE.into_iter().enumerate() {
        three.shell(nth, |s, cx| s.notify_moved(plans, whose.into(), cx));
    }
    assert_eq!(three.there().len(), 3);
    three.shell(1, |s, cx| s.notification_of_move_over(plans, cx));
    let left = three.cx.delivered_system_notifications().into_iter();
    let left: Vec<String> = left.map(|n| n.title.to_string()).collect();
    assert_eq!(left, [WHOSE[0], WHOSE[2]]);
    three.end();
}

/// Signing out and in as somebody else, as far as notifications go: Ida's is still there.
#[gpui::test]
fn an_old_one_opens_nothing_in_the_account_that_is_there_now(cx: &mut TestAppContext) {
    let mut three = three(cx);
    let (general, plans) = (three.general, three.plans);
    three.shell(0, |shell, cx| shell.notify_messages(plans, cx));
    let [(_, idas)] = three.there().try_into().expect("one");
    let window = three.windows[0];
    window
        .update(&mut three.cx, |_, window, _| window.remove_window())
        .expect("it was open");
    three.cx.run_until_parked();
    three.press(&idas);
    // And one from before this was in its tag.
    three.press(&format!("message:{plans}").into());
    for nth in [1, 2] {
        assert_eq!(three.shell(nth, |shell, _| shell.channel), Some(general));
    }
    three.end();
}

/// A view with pictures, as each that shows some has.
#[derive(Default)]
struct Pictures(ProfileImages);

const ROOM: BannerRoom = BannerRoom {
    width: 20.0,
    height: 10.0,
    margin: 0.0,
};

/// The colour in the middle of `picture` (blue, green, red).
fn colour(picture: &RenderImage) -> [u8; 3] {
    let (size, bytes) = (picture.size(0), picture.as_bytes(0).expect("a frame"));
    let (width, height) = (size.width.0 as usize, size.height.0 as usize);
    let middle = (height / 2 * width + width / 2) * 4;
    bytes[middle..middle + 3].try_into().expect("a pixel")
}

#[gpui::test]
fn the_same_picture_id_is_each_ones_own_picture(cx: &mut TestAppContext) {
    let rt = tokio::runtime::Builder::new_current_thread();
    let rt = { rt }.enable_all().build().expect("a runtime");
    let jobs = Jobs::on(rt.handle());
    let cx: &mut VisualTestContext = cx.add_empty_window();
    let (person, look) = (ProfileImageId::new(), LookPictureId::new());
    let ids: [PictureId; 2] = [person.into(), look.into()];
    // Held to the end, or there'd be nothing left to mix up.
    let mut held: Vec<(Entity<Pictures>, TempDir)> = Vec::new();
    let colours = [[200, 0, 0], [0, 200, 0], [0, 0, 200]];
    for ((server, user), bgr) in accounts().into_iter().zip(colours) {
        let (client, dir) = client_of(server, user);
        let [b, g, r] = bgr;
        let file = image::RgbaImage::from_pixel(20, 20, image::Rgba([r, g, b, 255]));
        let file = yapp_rendition::samples::png(&file);
        client.pretend_look_picture(look, &file).expect("written");
        let kept = yapp_client_core::paths::attachments_dir(&dir.path().join("cache.db"));
        std::fs::write(kept.join(format!("profile-{person}")), &file).expect("written");

        let view = cx.new(|_| Pictures::default());
        let shown = |cx: &mut VisualTestContext| -> Vec<Arc<RenderImage>> {
            view.update(cx, |view, cx| {
                let mut all: Vec<_> = (ids.iter().flat_map(|id| [(*id, 20.0), (*id, 40.0)]))
                    .filter_map(|(id, size)| {
                        (view.0).picture(id, size, &client, &jobs, cx, |view| &mut view.0)
                    })
                    .collect();
                let file = BannerFile::Saved(person);
                let banner = (view.0).banner(file, ROOM, &client, &jobs, cx, |view| &mut view.0);
                all.push(banner.picture);
                all
            })
        };
        // Before its own are made it has none, and no other's stands in for them.
        for picture in shown(cx) {
            let theirs = colour(&picture);
            assert!(
                !colours.contains(&theirs),
                "{server} begins with {theirs:?}"
            );
        }
        let made = run_jobs_until(&rt, cx, |cx| {
            view.read_with(cx, |view, _| view.0.under_way() == 0)
        });
        assert!(made);
        let now: Vec<_> = shown(cx).iter().map(|picture| colour(picture)).collect();
        assert_eq!(now, [bgr; 5], "{server}");
        held.push((view, dir));
    }
}
