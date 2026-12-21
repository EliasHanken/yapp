//! Each person's delay in the shell, over an offline client pretending a call: on the
//! stage's tiles and in Call details, in words for screen readers, live as figures
//! come, nothing without the feature or a figure, and no redraw for a change nobody
//! sees.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use yapp_client_core::ClientHandle;
use yapp_client_core::cache::DirectView;
use yapp_client_core::call::{CallPath, CallStats, PersonStats, Reception};
use yapp_domain::{ChannelId, Seq, UserId};
use yapp_protocol::http::{UserDto, VoiceStateDto};
use yapp_protocol::ping::VoicePingDto;

use crate::a11y_tree::{self, A11yTree};
use crate::form::testing::offline_client_with;
use crate::shell::Shell;

struct Call<'a> {
    shell: Entity<Shell>,
    cx: &'a mut VisualTestContext,
    client: ClientHandle,
    channel: ChannelId,
    me: UserId,
    mira: UserDto,
    tom: UserDto,
    _rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

fn person(name: &str) -> UserDto {
    UserDto {
        id: UserId::new(),
        username: name.to_lowercase(),
        display_name: name.into(),
        avatar: None,
        bot: false,
    }
}

fn seat(user: UserId, channel: ChannelId) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: channel,
        self_mute: false,
        self_deaf: false,
        sharing: None,
    }
}

fn ms(v: u64) -> Duration {
    Duration::from_millis(v)
}

/// A sample of the call: your round trip, and each person's buffer while heard.
fn sample(round_trip: Option<u64>, buffers: &[(UserId, Option<u64>)]) -> CallStats {
    CallStats {
        round_trip: round_trip.map(ms),
        path: Some(CallPath::Relay),
        people: (buffers.iter())
            .map(|(user, buffer)| PersonStats {
                user: *user,
                reception: Reception {
                    jitter_buffer: buffer.map(ms),
                    ..Reception::default()
                },
            })
            .collect(),
        ..CallStats::default()
    }
}

/// You in a call with Mira and Tom in your conversation, its stage open, on a server
/// that passes round trips if `pings`. Your round trip is 12 ms; Mira has been heard
/// (16 ms in your buffer), Tom not yet.
fn in_call(cx: &mut TestAppContext, pings: bool) -> Call<'_> {
    let (mira, tom) = (person("Mira"), person("Tom"));
    let kept = [mira.clone(), tom.clone()];
    let (rt, client, dir) = offline_client_with(move |cache| async move {
        for user in kept {
            cache.store_user(user).await.expect("kept");
        }
    });
    client.pretend_server_has_voice_pings(pings);
    let (handle, for_shell) = (rt.handle().clone(), client.clone());
    let (shell, cx) = cx.add_window_view(|window, cx| {
        Shell::new(handle, for_shell, false, None, Rc::default(), window, cx)
    });
    cx.run_until_parked();
    let channel = ChannelId::new();
    let direct = DirectView {
        id: channel,
        others: vec![mira.clone(), tom.clone()],
        latest_seq: Seq::ZERO,
        unread: 0,
        muted: false,
        muted_until: None,
    };
    cx.update(|_, cx| {
        shell.update(cx, |s, _| {
            s.directs = vec![direct];
            s.channel = Some(channel);
        })
    });
    let me = client.user_id();
    let seats = vec![
        seat(me, channel),
        seat(mira.id, channel),
        seat(tom.id, channel),
    ];
    let heard = sample(Some(12), &[(mira.id, Some(16)), (tom.id, None)]);
    client.pretend_call_up(channel, seats, heard);
    cx.run_until_parked();
    Call {
        shell,
        cx,
        client,
        channel,
        me,
        mira,
        tom,
        _rt: rt,
        _dir: dir,
    }
}

impl Call<'_> {
    /// Their apps' round trips come in.
    fn pings(&mut self, mira: u32, tom: u32) {
        let pings = vec![
            VoicePingDto {
                user_id: self.mira.id,
                rtt_ms: mira,
            },
            VoicePingDto {
                user_id: self.tom.id,
                rtt_ms: tom,
            },
        ];
        self.client.pretend_voice_pings(self.channel, pings);
        self.cx.run_until_parked();
    }

    fn tree(&mut self) -> A11yTree {
        a11y_tree::tree(self.cx)
    }

    /// The stage's tiles by what a screen reader says for them, in order of name
    /// (the stage orders them by user id).
    fn tiles(&mut self) -> Vec<String> {
        let tree = self.tree();
        let list = tree.labelled("In the call");
        let mut tiles: Vec<String> = (tree.children_of(list).into_iter())
            .filter_map(|n| n.label.clone())
            .collect();
        tiles.sort();
        tiles
    }

    /// Call details' "Delay to you" rows, by what a screen reader says for them, in
    /// order of name.
    fn delay_rows(&mut self) -> Option<Vec<String>> {
        let tree = self.tree();
        let list = tree
            .nodes
            .iter()
            .find(|n| n.label.as_deref() == Some("Delay to you"))?;
        let mut rows: Vec<String> = (tree.children_of(list).into_iter())
            .filter_map(|n| n.label.clone())
            .collect();
        rows.sort();
        Some(rows)
    }

    fn open_call_details(&mut self) {
        self.cx.update(|_, cx| {
            self.shell.update(cx, |s, cx| {
                s.call_details.clicked(None);
                cx.notify();
            })
        });
        self.cx.run_until_parked();
    }

    fn fold_stage(&mut self) {
        let channel = self.channel;
        self.cx.update(|_, cx| {
            self.shell.update(cx, |s, cx| {
                s.stage_folded = Some(channel);
                cx.notify();
            })
        });
        self.cx.run_until_parked();
    }

    /// Counts the shell's redraws from now on.
    fn count_redraws(&mut self) -> Rc<Cell<usize>> {
        let count = Rc::new(Cell::new(0));
        let seen = count.clone();
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            cx.observe(&shell, move |_, _| seen.set(seen.get() + 1))
                .detach()
        });
        count
    }
}

fn labels(labels: &[&str]) -> Vec<String> {
    labels.iter().map(|l| l.to_string()).collect()
}

#[gpui::test]
fn tiles_show_your_round_trip_and_each_persons_delay_in_words(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
    // Mira: 100 / 2 + 12 / 2 + 16 = 72 ms, shown as 70. Tom hasn't been heard yet.
    assert_eq!(
        call.tiles(),
        labels(&[
            "Mira, delay about 70 milliseconds, good",
            "Offline, round trip 12 milliseconds, good",
            "Tom",
        ])
    );
}

#[gpui::test]
fn a_figure_not_measured_yet_shows_nothing(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    // No round trips from their apps yet: only yours.
    assert_eq!(
        call.tiles(),
        labels(&["Mira", "Offline, round trip 12 milliseconds, good", "Tom"])
    );
    // And without your own round trip, nothing at all.
    let (me, mira, tom) = (call.me, call.mira.id, call.tom.id);
    let seats = vec![
        seat(me, call.channel),
        seat(mira, call.channel),
        seat(tom, call.channel),
    ];
    let unmeasured = sample(None, &[(mira, Some(16)), (tom, None)]);
    call.client.pretend_call_up(call.channel, seats, unmeasured);
    call.pings(100, 40);
    assert_eq!(call.tiles(), labels(&["Mira", "Offline", "Tom"]));
}

#[gpui::test]
fn nothing_shows_on_a_server_without_round_trips(cx: &mut TestAppContext) {
    let mut call = in_call(cx, false);
    call.pings(100, 40);
    assert_eq!(call.tiles(), labels(&["Mira", "Offline", "Tom"]));
    call.open_call_details();
    assert!(
        call.tree()
            .nodes
            .iter()
            .any(|n| n.label.as_deref() == Some("Call details")),
        "the details are open"
    );
    assert_eq!(call.delay_rows(), None, "no Delay to you");
}

#[gpui::test]
fn a_new_figure_updates_the_tile_and_its_colour_line(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
    let redraws = call.count_redraws();
    // Mira's network gets slow: 900 / 2 + 6 + 16 = 472 ms, past G.114's 150 ms line.
    call.pings(900, 40);
    assert!(redraws.get() > 0, "redrawn for it");
    assert_eq!(
        call.tiles(),
        labels(&[
            "Mira, delay about 470 milliseconds, poor",
            "Offline, round trip 12 milliseconds, good",
            "Tom",
        ])
    );
    call.pings(300, 40);
    assert!(call.tiles()[0].ends_with("delay about 170 milliseconds, fair"));
}

#[gpui::test]
fn a_change_nobody_sees_redraws_nothing(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
    let redraws = call.count_redraws();
    // 96 ms gives 70 ms: still 70 on the tile.
    call.pings(96, 40);
    assert_eq!(redraws.get(), 0, "the same figures on screen");
    // Folded, the stage shows faces only.
    call.fold_stage();
    let redraws = call.count_redraws();
    call.pings(400, 40);
    assert_eq!(redraws.get(), 0, "no figures on screen");
}

#[gpui::test]
fn call_details_show_what_each_delay_is_made_of(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
    call.open_call_details();
    assert_eq!(
        call.delay_rows(),
        Some(labels(&[
            "Mira, 72 ms, Theirs 50, yours 6, buffer 16 ms",
            "Tom, Not measured yet, Once you've heard them",
        ]))
    );
    // Tom is heard: his figure comes, live.
    let (me, mira, tom) = (call.me, call.mira.id, call.tom.id);
    let seats = vec![
        seat(me, call.channel),
        seat(mira, call.channel),
        seat(tom, call.channel),
    ];
    let heard = sample(Some(12), &[(mira, Some(16)), (tom, Some(24))]);
    let redraws = call.count_redraws();
    call.client.pretend_call_up(call.channel, seats, heard);
    call.cx.run_until_parked();
    assert!(redraws.get() > 0);
    assert_eq!(
        call.delay_rows().expect("still open")[1],
        "Tom, 50 ms, Theirs 20, yours 6, buffer 24 ms"
    );
}
