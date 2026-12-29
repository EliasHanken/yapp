//! Videos through the shell, over an offline client: made-up ones on pretend speakers, in
//! real time.

use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gpui::{Modifiers, TestAppContext};
use yapp_client_core::call::CallQuiet;
use yapp_domain::{AttachmentId, ChannelId};
use yapp_protocol::http::{AttachmentDto, MessageDto};
use yapp_protocol::videos::{VideoCodec, VideoDto};

use super::pretend::{Counted, Film, Trouble};
use super::*;
use crate::a11y_tree;
use crate::shell_fixture::{message, person};
use crate::voice_message::LAST_SOUND;
use crate::voice_message::pretend::Pretend;
use crate::voice_message::tests::in_a_call::join;
use crate::voice_message::tests::{Opened, listening, open_with};

const MS: fn(u64) -> Duration = Duration::from_millis;
const HERE: ComposeTarget = ComposeTarget::Channel;

fn said(channel: ChannelId, n: i64, codec: VideoCodec) -> MessageDto {
    let file = AttachmentDto {
        id: AttachmentId::new(),
        name: "harbour.mp4".into(),
        size: 9,
        content_type: "video/mp4".into(),
        image: None,
        sticker: false,
        voice: None,
        video: Some(VideoDto {
            duration_ms: Film::wanted().expect("one").length.as_millis() as u32,
            width: 1280,
            height: 720,
            codec,
        }),
    };
    MessageDto {
        attachments: vec![file],
        ..message(channel, n, &person("Kim"), "")
    }
}

/// `open_with`, for what plays on threads of its own. Tests have to say they allow those.
fn open_playing(
    cx: &mut TestAppContext,
    messages: impl FnOnce(ChannelId) -> Vec<MessageDto>,
) -> Opened<'_> {
    cx.executor().allow_parking();
    cx.executor().forbid_parking();
    open_with(cx, true, messages)
}

/// `videos` from Kim, already here, and `more` messages after them.
fn open_after(cx: &mut TestAppContext, videos: usize, more: i64) -> Opened<'_> {
    let first = videos as i64 + 1;
    let mut o = open_playing(cx, |channel| {
        let videos = (1..first).map(|n| said(channel, n, VideoCodec::H264));
        let texts = (first..first + more).map(|n| message(channel, n, &person("Kim"), "And more"));
        videos.chain(texts).collect()
    });
    for n in 0..videos {
        let file = video(&mut o, n).file.clone();
        let kept = o.client.pretend_downloaded(&file, b"pretended".to_vec());
        o.rt.block_on(kept).expect("kept");
    }
    o
}

fn open(cx: &mut TestAppContext) -> Opened<'_> {
    open_after(cx, 2, 0)
}

fn row(shell: &Shell, n: usize) -> MessageView {
    let list = shell.list.as_ref().expect("a list");
    list.view.rows(n..n + 1).expect("rows").remove(0)
}

/// Video `n`, as the channel shows it.
fn video(o: &mut Opened<'_>, n: usize) -> Rc<Seen> {
    o.update(|s, _, _| {
        let row = row(s, n);
        s.video_in(&row, HERE, &row.attachments[0])
            .expect("a video")
    })
}

fn press(o: &mut Opened<'_>, n: usize) {
    let seen = video(o, n);
    o.update(|s, window, cx| s.press_watch(&seen, window, cx));
}

fn standing(o: &mut Opened<'_>, n: usize) -> Standing {
    let seen = video(o, n);
    o.update(|s, _, _| s.video_player.standing(&seen))
}

fn place(o: &mut Opened<'_>, n: usize) -> Duration {
    let seen = video(o, n);
    o.update(|s, _, _| s.video_player.position(&seen))
}

/// How far in the picture is that shows, if there's one.
fn picture(o: &mut Opened<'_>) -> Option<Duration> {
    o.update(|s, _, cx| {
        let picture = s.video_player.on.as_ref()?.picture.as_ref()?;
        Some(MS(100) * (picture.read(cx).size().0 - 1))
    })
}

/// The same for the picture video `n` stands still at.
fn still(o: &mut Opened<'_>, n: usize) -> Option<Duration> {
    let seen = video(o, n);
    o.update(|s, _, cx| {
        let picture = s.video_player.picture(&seen)?;
        Some(MS(100) * (picture.read(cx).size().0 - 1))
    })
}

/// Play `n` until it's a little further.
fn play(o: &mut Opened<'_>, n: usize) {
    let from = place(o, n);
    press(o, n);
    o.wait_until("it plays", |o| place(o, n) > from + MS(300));
    assert_eq!(standing(o, n), Standing::Playing);
}

#[gpui::test]
fn it_plays_pauses_and_goes_on(cx: &mut TestAppContext) {
    let mut o = open(cx);
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(tree.labelled("Video from Kim, 24 seconds").role, "Group");
    assert_eq!(picture(&mut o), None);
    play(&mut o, 0);
    let shows = picture(&mut o).expect("a picture");
    assert!(place(&mut o, 0).abs_diff(shows) < MS(500), "{shows:?}");
    let tree = a11y_tree::tree(o.cx);
    let pauses = |n: &&a11y_tree::A11yNode| n.label.as_deref() == Some("Pause");
    let buttons = tree.with_role("Button");
    assert_eq!(
        buttons.iter().filter(|n| pauses(n)).count(),
        2,
        "its picture is one"
    );
    assert!(tree.has("Button", "Play harbour.mp4"), "the other's");

    press(&mut o, 0);
    let (at, shows) = (place(&mut o, 0), picture(&mut o));
    assert_eq!(standing(&mut o, 0), Standing::Paused);
    assert!(shows.is_some(), "its last picture stays");
    std::thread::sleep(MS(150));
    o.cx.run_until_parked();
    assert_eq!((place(&mut o, 0), picture(&mut o)), (at, shows));
    play(&mut o, 0);
    assert!(place(&mut o, 0) > at, "on from there");

    // The other: one at a time, and this one's place is kept.
    let left = place(&mut o, 0);
    play(&mut o, 1);
    assert_eq!(standing(&mut o, 0), Standing::Stopped);
    assert!(place(&mut o, 0) >= left);
}

/// As one that's paused does, but only the last few of them.
#[gpui::test]
fn stopped_for_another_it_keeps_its_last_picture(cx: &mut TestAppContext) {
    let count = stills::KEPT + 2;
    let mut o = open_after(cx, count, 0);
    let see_and_play = |o: &mut Opened<'_>, n: usize| {
        o.update(|s, _, cx| {
            let top = gpui::ListOffset {
                item_ix: n,
                offset_in_item: gpui::px(0.0),
            };
            s.list.as_ref().expect("a list").state.scroll_to(top);
            cx.notify();
        });
        o.cx.run_until_parked();
        play(o, n);
    };
    for n in 0..count {
        see_and_play(&mut o, n);
    }
    let shown: Vec<bool> = (0..count).map(|n| still(&mut o, n).is_some()).collect();
    assert!(!shown[0], "too long ago");
    assert!(shown[1..].iter().all(|shown| *shown), "{shown:?}");
    // On from there, and its picture is there before the first new one.
    let last = still(&mut o, count - 2);
    press(&mut o, count - 2);
    assert_eq!(picture(&mut o), last);
    o.wait_until("it plays", |o| picture(o) > last);

    let gone = video(&mut o, 3).channel;
    o.update(|s, _, cx| {
        let is_left = |seen: &Seen| seen.channel != gone;
        s.video_player.stills.keep_only(is_left, cx);
        assert_eq!(s.video_player.stills.count(), 0);
    });
}

/// What a screen reader does with its line, also before it was ever played.
#[gpui::test]
fn its_place_can_be_set(cx: &mut TestAppContext) {
    let o = open(cx);
    let tree = a11y_tree::tree(o.cx);
    let line = tree.labelled("Place in the video");
    for action in ["SetValue", "Increment", "Decrement"] {
        assert!(line.accepts(action), "{action}: {:?}", line.actions);
    }
}

/// A picture can say it's due long after the end: nobody waits for it, with the microphone
/// off all the while.
#[gpui::test]
fn it_ends_when_it_says_it_does(cx: &mut TestAppContext) {
    Film::in_this_test(|film| {
        film.length = MS(700);
        film.trouble = Some(Trouble::LastIsLate);
    });
    let mut o = open(cx);
    press(&mut o, 0);
    o.wait_until("its end", |o| standing(o, 0) == Standing::Paused);
    assert_eq!(place(&mut o, 0), MS(700));
}

#[gpui::test]
fn at_its_end_it_stands_still_and_plays_from_the_start_again(cx: &mut TestAppContext) {
    Film::in_this_test(|film| film.length = MS(700));
    let mut o = open(cx);
    press(&mut o, 0);
    o.wait_until("its end", |o| standing(o, 0) == Standing::Paused);
    assert_eq!(place(&mut o, 0), MS(700));
    assert_eq!(picture(&mut o), Some(MS(600)), "the last picture");
    press(&mut o, 0);
    assert!(place(&mut o, 0) < MS(400));
    o.wait_until("its end", |o| standing(o, 0) == Standing::Paused);
}

/// As an arrow key does that's held down: the pictures passed by aren't all decoded beside
/// each other, and the last one shows.
#[gpui::test]
fn going_through_it_quickly_decodes_one_at_a_time(cx: &mut TestAppContext) {
    let counted: &Counted = Box::leak(Box::default());
    Film::in_this_test(|film| film.counted = Some(counted));
    let mut o = open(cx);
    press(&mut o, 0);
    o.wait_until("it plays", |o| picture(o).is_some());
    press(&mut o, 0);
    let seen = video(&mut o, 0);
    for n in 1..=12 {
        o.update(|s, window, cx| s.go_to_video_place(&seen, MS(1_000 * n), false, window, cx));
        std::thread::sleep(MS(30));
    }
    o.wait_until("where it stopped", |o| picture(o) == Some(MS(12_000)));
    assert_eq!(counted.most.load(Ordering::SeqCst), 1);
}

/// The keys on its line, a click on it, and Space on its message.
#[gpui::test]
fn the_keyboard_and_a_click_move_it(cx: &mut TestAppContext) {
    let mut o = open(cx);
    let seen = video(&mut o, 0);
    let go = |o: &mut Opened<'_>, to, play| {
        o.update(|s, window, cx| s.go_to_video_place(&seen, to, play, window, cx))
    };
    go(&mut o, MS(5_000), false);
    assert_eq!(standing(&mut o, 0), Standing::Stopped, "only moved");
    assert_eq!(place(&mut o, 0), MS(5_000));
    play(&mut o, 0);
    assert!(picture(&mut o).expect("one") >= MS(5_000));
    go(&mut o, MS(12_000), false);
    o.wait_until("the jump", |o| {
        picture(o).is_some_and(|at| at >= MS(12_000))
    });
    press(&mut o, 0);
    go(&mut o, MS(2_000), false);
    o.wait_until("the picture there", |o| picture(o) == Some(MS(2_000)));
    assert_eq!(standing(&mut o, 0), Standing::Paused, "still");
    go(&mut o, MS(24_000), false);
    o.wait_until("the last picture", |o| picture(o) == Some(MS(23_900)));

    let line = o.cx.debug_bounds("video-place").expect("its line");
    o.cx.simulate_click(line.center(), Modifiers::none());
    assert_ne!(
        standing(&mut o, 1),
        Standing::Stopped,
        "the last drawn is the second"
    );
    let middle = place(&mut o, 1);
    assert!(middle.abs_diff(MS(12_000)) < MS(1_000), "{middle:?}");

    let handled = o.update(|s, window, cx| s.play_video_row(&row(s, 0), HERE, window, cx));
    assert!(handled);
    assert_ne!(standing(&mut o, 0), Standing::Stopped);
}

#[gpui::test]
fn a_video_and_a_voice_message_take_turns(cx: &mut TestAppContext) {
    let sound = listening::sound(8.0);
    let mut o = open_playing(cx, |channel| {
        vec![
            said(channel, 1, VideoCodec::H264),
            listening::said(channel, 2, &person("Kim"), &sound),
        ]
    });
    let files = o.update(|s, _, _| [0, 1].map(|n| row(s, n).attachments[0].clone()));
    for file in &files {
        let kept = o.client.pretend_downloaded(file, sound.file.clone());
        o.rt.block_on(kept).expect("kept");
    }
    play(&mut o, 0);
    let voice = |o: &mut Opened<'_>| {
        o.update(|s, window, cx| s.play_row(&row(s, 1), HERE, window, cx));
    };
    voice(&mut o);
    assert_eq!(standing(&mut o, 0), Standing::Paused);
    o.wait_until("the voice message", listening::is_playing);
    press(&mut o, 0);
    assert!(!listening::is_playing(&mut o));
    o.wait_until("the video", |o| standing(o, 0) == Standing::Playing);

    // Recording pauses it, and keeps it from playing.
    o.update(|s, window, cx| s.toggle_voice_message(window, cx));
    assert_eq!(standing(&mut o, 0), Standing::Paused);
    press(&mut o, 0);
    assert_eq!(standing(&mut o, 0), Standing::Paused);
    assert!(o.toast().expect("a word").contains("Stop recording first"));
    o.update(|s, _, cx| s.stop_voice_message(cx));
    o.wait_until("the recording's end", |o| {
        o.update(|s, _, _| !s.is_recording())
    });
}

/// The call doesn't hear what your speakers play, and only as long as they do.
#[gpui::test]
fn a_call_doesnt_hear_its_sound(cx: &mut TestAppContext) {
    let mut o = open(cx);
    join(&mut o);
    press(&mut o, 0);
    o.wait_until("it plays", |o| standing(o, 0) == Standing::Playing);
    assert_eq!(o.client.call_quiet(), Some(CallQuiet::Microphone));
    assert!(o.says("The call can't hear you while its sound plays"));
    let faded = |o: &mut Opened<'_>| {
        assert_eq!(
            o.client.call_quiet(),
            Some(CallQuiet::Microphone),
            "a moment more"
        );
        o.cx.executor().advance_clock(LAST_SOUND);
        o.cx.run_until_parked();
        assert_eq!(o.client.call_quiet(), None);
    };
    o.update(|s, _, cx| s.mute_videos(cx));
    faded(&mut o);
    assert!(!o.says("The call can't hear you"));
    assert_eq!(standing(&mut o, 0), Standing::Playing, "without its sound");
    o.update(|s, _, cx| s.mute_videos(cx));
    assert_eq!(o.client.call_quiet(), Some(CallQuiet::Microphone));
    press(&mut o, 0);
    faded(&mut o);
}

/// It has sound, but none for a long while: you're heard again until there's more.
#[gpui::test]
fn a_call_hears_you_while_its_silent(cx: &mut TestAppContext) {
    // Long enough for a slow machine to see that it's silent.
    let (from, to) = (MS(300), MS(12_000));
    Film::in_this_test(|film| film.quiet = (from, to));
    let mut o = open(cx);
    join(&mut o);
    press(&mut o, 0);
    let sounds = |o: &mut Opened<'_>| o.update(|s, _, _| s.video_player.sounds());
    o.wait_until("it plays", |o| standing(o, 0) == Standing::Playing);
    assert!(sounds(&mut o));
    o.wait_until("its silence", |o| !sounds(o));
    assert!(place(&mut o, 0) >= MS(1_000), "not at once");
    // The page notices at its next look, and then the last sound fades.
    o.wait_until("the call", |o| o.client.call_quiet().is_none());
    // Back to its sound: the call is quiet before there's any.
    let seen = video(&mut o, 0);
    o.update(|s, window, cx| s.go_to_video_place(&seen, MS(0), false, window, cx));
    assert_eq!(o.client.call_quiet(), Some(CallQuiet::Microphone));
    // It's silent for long enough there to count, and then comes the rest.
    let before = to - MS(1_500);
    o.update(|s, window, cx| s.go_to_video_place(&seen, before, false, window, cx));
    o.wait_until("its sound again", |o| place(o, 0) > to && sounds(o));
    assert_eq!(standing(&mut o, 0), Standing::Playing);
}

/// The microphone doesn't go on and off between two words.
#[gpui::test]
fn a_short_pause_is_nothing_to_a_call(cx: &mut TestAppContext) {
    Film::in_this_test(|film| film.quiet = (MS(300), MS(1_000)));
    let mut o = open(cx);
    join(&mut o);
    press(&mut o, 0);
    o.wait_until("it plays", |o| standing(o, 0) == Standing::Playing);
    o.wait_until("the end of the pause", |o| {
        assert!(o.update(|s, _, _| s.video_player.sounds()));
        place(o, 0) > MS(1_100)
    });
}

#[gpui::test]
fn one_without_sound_leaves_the_call_alone(cx: &mut TestAppContext) {
    Film::in_this_test(|film| film.has_sound = false);
    let mut o = open(cx);
    join(&mut o);
    play(&mut o, 0);
    o.cx.executor().advance_clock(LAST_SOUND);
    o.cx.run_until_parked();
    assert_eq!(o.client.call_quiet(), None);
}

/// Without speakers it plays all the same, and says why there's no sound.
#[gpui::test]
fn without_speakers_its_pictures_play(cx: &mut TestAppContext) {
    Pretend::None.in_this_test();
    let mut o = open(cx);
    play(&mut o, 0);
    assert!(picture(&mut o).is_some());
    let says = o.toast().expect("a word");
    assert!(says.starts_with("It plays without sound: "), "{says}");
}

#[gpui::test]
fn out_of_sight_it_pauses(cx: &mut TestAppContext) {
    // Enough to fill the window, and all loaded at once: older ones would move the rest.
    let mut o = open_after(cx, 2, 46);
    let see = |o: &mut Opened<'_>, top: bool| {
        o.update(|s, _, cx| {
            let list = s.list.as_ref().expect("a list");
            match top {
                true => list.state.scroll_to(gpui::ListOffset::default()),
                false => list.state.scroll_to_end(),
            }
            cx.notify();
        });
        o.cx.run_until_parked();
    };
    see(&mut o, true);
    play(&mut o, 0);
    see(&mut o, false);
    o.wait_until("it pauses", |o| standing(o, 0) == Standing::Paused);
    let at = place(&mut o, 0);
    see(&mut o, true);
    play(&mut o, 0);
    assert!(place(&mut o, 0) > at);
    // Another channel, and a computer that's locked.
    let (here, elsewhere) = (o.channel, o.elsewhere);
    o.update(|s, _, cx| s.select_channel(elsewhere, cx));
    o.wait_until("it pauses", |o| {
        o.update(|s, _, _| !s.video_player.sounds())
    });
    o.update(|s, _, cx| s.select_channel(here, cx));
    see(&mut o, true);
    play(&mut o, 0);
    o.cx.update(|_, cx| cx.set_global(crate::lifecycle::PutAway::ScreenLocked));
    o.cx.run_until_parked();
    assert_eq!(standing(&mut o, 0), Standing::Paused);
}

/// What's deleted, or by someone you blocked meanwhile, is gone at once, with its picture.
#[gpui::test]
fn deleted_or_blocked_it_stops(cx: &mut TestAppContext) {
    let mut o = open(cx);
    join(&mut o);
    let gone = |o: &mut Opened<'_>| {
        o.update(|s, _, cx| s.mind_what_is_heard(cx));
        o.update(|s, _, _| {
            assert!(s.video_player.on.is_none() && !s.video_player.sounds());
            assert_eq!(s.video_player.stills.count(), 0);
        });
        o.cx.executor().advance_clock(LAST_SOUND);
        o.cx.run_until_parked();
        assert_eq!(o.client.call_quiet(), None);
    };
    play(&mut o, 0);
    let deleted = MessageDto {
        id: video(&mut o, 0).id.expect("sent"),
        deleted: true,
        rev: 1,
        ..message(o.channel, 1, &person("Kim"), "")
    };
    let cache = o.client.cache_for_tests();
    (o.rt.block_on(cache.apply_messages(vec![deleted]))).expect("kept");
    gone(&mut o);

    play(&mut o, 1);
    let kim = o.update(|s, _, _| row(s, 1).author.id);
    o.client.pretend_blocked(kim);
    gone(&mut o);
}

#[gpui::test]
fn a_damaged_one_says_so_and_can_be_saved(cx: &mut TestAppContext) {
    Film::in_this_test(|film| film.trouble = Some(Trouble::Damaged));
    let mut o = open(cx);
    press(&mut o, 0);
    o.wait_until("what's wrong", |o| o.says("This video is damaged"));
    press(&mut o, 0);
    assert_eq!(
        standing(&mut o, 0),
        Standing::Stopped,
        "no use trying again"
    );
    let tree = a11y_tree::tree(o.cx);
    let buttons = tree.with_role("Button");
    let plays = |n: &&a11y_tree::A11yNode| n.label.as_deref() == Some("Play harbour.mp4");
    assert_eq!(
        buttons.iter().filter(|n| plays(n)).count(),
        1,
        "the other's"
    );
    // One that breaks off shows what there was.
    Film::in_this_test(|film| film.trouble = Some(Trouble::BreaksOffAt(MS(600))));
    press(&mut o, 1);
    o.wait_until("its end", |o| standing(o, 1) == Standing::Stopped);
    assert!(picture(&mut o).is_none());
}

/// Its picture is no higher than what it shows, and its line can still be hit.
#[gpui::test]
fn it_fits_a_narrow_window(cx: &mut TestAppContext) {
    let o = open(cx);
    for (window, is_narrow) in [(1200.0, false), (crate::shell_fixture::TIGHT, true)] {
        o.cx.simulate_resize(gpui::size(gpui::px(window), gpui::px(700.0)));
        o.cx.run_until_parked();
        let mut size = |of: &'static str| o.cx.debug_bounds(of).expect("drawn").size;
        let (picture, line) = (size("video-picture"), size("video-place"));
        assert_eq!(picture.width < gpui::px(300.0), is_narrow, "{picture:?}");
        let shape = picture.width / picture.height;
        assert!((shape - 1280.0 / 720.0).abs() < 0.03, "{picture:?}");
        assert!(line.width >= gpui::px(64.0), "{line:?}");
    }
}

#[gpui::test]
fn one_this_computer_cant_decode_says_so(cx: &mut TestAppContext) {
    Film::in_this_test(|film| film.trouble = Some(Trouble::NotHere));
    let mut o = open(cx);
    press(&mut o, 0);
    o.wait_until("what's wrong", |o| o.says("This computer can't play it"));
}

/// Nothing is said against the video or the computer, and it can be tried again.
#[gpui::test]
fn one_that_fails_for_now_can_be_tried_again(cx: &mut TestAppContext) {
    Film::in_this_test(|film| film.trouble = Some(Trouble::Fails));
    let mut o = open(cx);
    press(&mut o, 0);
    o.wait_until("what's wrong", |o| {
        o.says("Couldn't play the video: asked for")
    });
    assert_eq!(standing(&mut o, 0), Standing::Paused);
    assert!(!o.says("This computer can't play it") && !o.says("damaged"));
    let seen = video(&mut o, 0);
    o.update(|s, _, _| assert!(!s.video_player.refused.contains_key(&seen.file.id)));
}

/// A codec from a newer server: a file to save, as before.
#[gpui::test]
fn one_of_an_unknown_kind_is_a_file(cx: &mut TestAppContext) {
    let mut o = open_playing(cx, |channel| vec![said(channel, 1, VideoCodec::Unknown)]);
    let tree = a11y_tree::tree(o.cx);
    assert!(
        tree.nodes
            .iter()
            .all(|n| n.label.as_deref() != Some("Play"))
    );
    let handled = o.update(|s, window, cx| s.play_video_row(&row(s, 0), HERE, window, cx));
    assert!(!handled);
}

#[gpui::test]
fn signed_out_nothing_plays(cx: &mut TestAppContext) {
    let mut o = open(cx);
    play(&mut o, 0);
    o.update(|s, _, cx| s.end_session(None, cx));
    o.update(|s, _, _| assert!(s.video_player.on.is_none() && !s.video_player.sounds()));
    assert_eq!(o.client.call_quiet(), None);
}
