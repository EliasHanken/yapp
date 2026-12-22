//! Cameras inside the shell: what a new picture of one costs the rest of the app.
//!
//! `YAPP_MEASURE_CAMERAS=1` also times the drawing with nine cameras
//! (docs/benchmarks/camera.md, "Drawing nine cameras").

use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use yapp_client_core::call::{Picture, ShareFrame, YourCamera};
use yapp_domain::{ChannelId, ChannelMedium, UserId};
use yapp_fixtures::{FixtureSpec, WorkspaceSpec};
use yapp_protocol::http::VoiceStateDto;

use crate::form::testing::offline_client_with;
use crate::shell::Shell;

struct InCall<'a> {
    shell: Entity<Shell>,
    /// Everyone with a camera on: you first.
    cameras: Vec<UserId>,
    cx: &'a mut VisualTestContext,
    _rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

impl InCall<'_> {
    /// A new picture of `user`'s camera arrives and is drawn.
    fn picture(&mut self, user: UserId, picture: ShareFrame) {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            shell.update(cx, |s, cx| {
                s.client.pretend_camera_frame(user, picture);
                s.camera_frame_came(user, cx);
            })
        });
    }
}

/// A picture of `width` × `height` pixels.
fn frame((width, height): (u32, u32)) -> ShareFrame {
    ShareFrame {
        width,
        height,
        picture: Picture::Bgra(Arc::new(vec![128; (width * height * 4) as usize])),
    }
}

/// Your call in an open voice room full of messages, with `cameras` cameras on, yours
/// among them.
fn in_call(cx: &mut TestAppContext, cameras: usize) -> InCall<'_> {
    let mut spec = FixtureSpec::v1();
    spec.users = 12;
    spec.workspaces = vec![WorkspaceSpec {
        name: "Studio",
        channels: vec![("general", 300), ("art", 20), ("music", 20), ("events", 20)],
    }];
    let mut data = yapp_fixtures::generate(&spec);
    let room = &mut data.workspaces[0].channels[0];
    room.medium = ChannelMedium::Voice;
    let room: ChannelId = room.id;
    let others: Vec<UserId> = data.users.iter().take(cameras - 1).map(|u| u.id).collect();
    let (rt, client, dir) = offline_client_with(move |cache| async move {
        cache
            .import_snapshot(data.workspaces, data.users, data.messages)
            .await
            .expect("imported");
        cache.close().await;
    });
    let cameras: Vec<UserId> = std::iter::once(client.user_id()).chain(others).collect();
    let seat = |user: &UserId| VoiceStateDto {
        user_id: *user,
        channel_id: room,
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: true,
    };
    client.pretend_in_call(room, cameras.iter().map(seat).collect(), YourCamera::On);
    let handle = rt.handle().clone();
    let (shell, cx) = cx.add_window_view(|window, cx| {
        Shell::new(handle, client, false, None, Rc::default(), window, cx)
    });
    cx.simulate_resize(size(px(1440.0), px(900.0)));
    cx.run_until_parked();
    InCall {
        shell,
        cameras,
        cx,
        _rt: rt,
        _dir: dir,
    }
}

impl InCall<'_> {
    /// How often the rail, sidebar and messages were drawn so far.
    fn drawn(&mut self) -> [usize; 3] {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            let sections = &shell.read(cx).sections;
            [&sections.rail, &sections.sidebar, &sections.messages].map(|s| s.read(cx).drawn)
        })
    }
}

#[gpui::test]
fn a_new_picture_draws_neither_the_channels_nor_the_messages(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 3);
    let users = call.cameras.clone();
    for user in &users {
        call.picture(*user, frame((320, 180)));
    }
    let before = call.drawn();
    assert!(before.iter().all(|n| *n > 0), "drawn at all: {before:?}");
    for user in users.iter().cycle().take(12) {
        call.picture(*user, frame((320, 180)));
    }
    assert_eq!(call.drawn(), before, "only the videos");

    // Anything of the shell's own draws them again.
    let shell = call.shell.clone();
    call.cx
        .update(|_, cx| shell.update(cx, |_, cx| cx.notify()));
    let after = call.drawn();
    assert!(before.iter().zip(after).all(|(b, a)| a > *b), "{after:?}");
}

#[gpui::test]
fn drawing_nine_cameras_is_measured(cx: &mut TestAppContext) {
    if std::env::var_os("YAPP_MEASURE_CAMERAS").is_none() {
        return;
    }
    let mut call = in_call(cx, 9);
    let users = call.cameras.clone();
    let mut spent = Vec::new();
    // The first rounds warm up: text laid out, first pictures in.
    for round in 0..120 {
        for user in &users {
            let picture = frame((480, 270));
            let start = Instant::now();
            call.picture(*user, picture);
            if round >= 20 {
                spent.push(start.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }
    let s = crate::bench::summarize(&spent).expect("samples");
    println!(
        "a picture, taken and drawn, UI thread: n {} median {:.2} ms p95 {:.2} p99 {:.2} max {:.2}",
        s.n, s.p50, s.p95, s.p99, s.max
    );
}
