//! Playing voice messages people sent.

use gpui::{Modifiers, WindowVisibility, point};
use yapp_client_core::VoiceSpeed;
use yapp_client_core::call::NoiseSuppression;
use yapp_domain::AttachmentId;
use yapp_media_livekit::clips::{Recorded, recorder};
use yapp_protocol::http::{AttachmentDto, UserDto};
use yapp_protocol::voice_messages::{FILE_NAME, VoiceDto};

use super::super::listening::{Heard, Standing};
use super::super::pretend::Pretend;
use super::*;
use crate::lifecycle::PutAway;
use crate::shell_fixture::{message, person};

/// `seconds` of a tone, as a recording.
fn sound(seconds: f32) -> Recorded {
    let (mut recorder, mut feed) = recorder(NoiseSuppression::Off, 48_000).expect("a recorder");
    for block in 0..(seconds * 100.0) as usize {
        let tone = (0..480).map(|i| ((block * 480 + i) as f32 * 0.03).sin() * 0.3);
        feed.hear(&tone.collect::<Vec<_>>(), 1);
        recorder.take().expect("encoded");
    }
    recorder.finish().expect("encoded").expect("a recording")
}

fn said(channel: ChannelId, n: i64, who: &UserDto, sound: &Recorded) -> MessageDto {
    let file = AttachmentDto {
        id: AttachmentId::new(),
        name: FILE_NAME.into(),
        size: sound.file.len() as u64,
        content_type: "audio/ogg".into(),
        image: None,
        sticker: false,
        voice: Some(VoiceDto {
            duration_ms: sound.length.as_millis() as u32,
            waveform: sound.waveform,
        }),
    };
    MessageDto {
        attachments: vec![file],
        ..message(channel, n, who, "")
    }
}

/// Two voice messages of eight seconds from Kim, already here, and nothing else.
pub(super) fn open(cx: &mut TestAppContext) -> Opened<'_> {
    open_after(cx, 0)
}

/// [`open`], and `more` messages after them.
fn open_after(cx: &mut TestAppContext, more: i64) -> Opened<'_> {
    let (kim, sound) = (person("Kim"), sound(8.0));
    let mut o = open_with(cx, true, |channel| {
        let voices = [1, 2].map(|n| said(channel, n, &kim, &sound));
        let texts = (3..3 + more).map(|n| message(channel, n, &kim, "And more"));
        voices.into_iter().chain(texts).collect()
    });
    for n in 0..2 {
        keep(&mut o, n, sound.file.clone());
    }
    o
}

/// Voice message `n` is on this device as `bytes`.
fn keep(o: &mut Opened<'_>, n: usize, bytes: Vec<u8>) {
    let file = o.update(|s, _, _| heard(s, n).file.clone());
    let kept = o.rt.block_on(o.client.pretend_downloaded(&file, bytes));
    kept.expect("kept");
}

/// Voice message `n`, as its row has it.
pub(super) fn heard(shell: &Shell, n: usize) -> Rc<Heard> {
    let list = shell.list.as_ref().expect("a list");
    let row = list.view.rows(n..n + 1).expect("rows").remove(0);
    let file = &row.attachments[0];
    let channel = shell.channel.expect("a channel");
    shell.heard_in(&row, channel, file, file.voice.expect("a voice message"))
}

/// One of half a second from Kim, already here.
pub(super) fn open_short(cx: &mut TestAppContext) -> Opened<'_> {
    let (kim, sound) = (person("Kim"), sound(0.5));
    let mut o = open_with(cx, true, |channel| vec![said(channel, 1, &kim, &sound)]);
    keep(&mut o, 0, sound.file);
    o
}

pub(super) fn is_playing(o: &mut Opened<'_>) -> bool {
    o.update(|s, _, _| s.voice_messages.listener.is_playing())
}

fn standing(o: &mut Opened<'_>, n: usize) -> Standing {
    o.update(|s, _, _| s.voice_messages.listener.standing(heard(s, n).file.id))
}

fn place(o: &mut Opened<'_>, n: usize) -> Duration {
    o.update(|s, _, _| {
        let id = heard(s, n).file.id;
        s.voice_messages.listener.position(id).unwrap_or_default()
    })
}

fn press(o: &mut Opened<'_>, n: usize) {
    o.update(|s, window, cx| s.press_play(&heard(s, n), window, cx));
}

/// Play `n` until some of it is heard.
fn play(o: &mut Opened<'_>, n: usize) {
    press(o, n);
    let from = place(o, n);
    o.wait_until("some sound", |o| {
        place(o, n) > from + Duration::from_millis(200)
    });
    assert_eq!(standing(o, n), Standing::Playing);
}

/// Play `n` on speakers that take nothing yet, so it stays where it is.
fn play_held(o: &mut Opened<'_>, n: usize) {
    Pretend::Stuck.in_this_test();
    press(o, n);
    o.wait_until("the speakers", |o| standing(o, n) == Standing::Playing);
}

fn go_to(o: &mut Opened<'_>, n: usize, seconds: u64) {
    o.update(|s, window, cx| {
        s.go_to_place(&heard(s, n), Duration::from_secs(seconds), true, window, cx)
    });
}

fn labels(o: &mut Opened<'_>, start: &str) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let labels = tree.nodes.into_iter().filter_map(|n| n.label);
    labels.filter(|label| label.starts_with(start)).collect()
}

const NEW: &str = "Voice message from Kim, 8 seconds, not played";
const LINE: &str = "Voice message from Kim, playing";

#[gpui::test]
fn a_dot_says_it_is_new_until_it_sounds_and_only_here(cx: &mut TestAppContext) {
    let mut o = open(cx);
    assert_eq!(labels(&mut o, "Voice message from"), [NEW, NEW]);
    assert!(o.cx.debug_bounds("voice-new").is_some());
    let tree = a11y_tree::tree(o.cx);
    let buttons = tree.buttons_in(NEW);
    assert_eq!(buttons, ["Play", "Speed: 1×"]);
    let row = tree.nodes.iter().filter_map(|n| n.label.as_deref());
    let mut row = row.filter(|label| label.contains("(voice message, 8 seconds)"));
    assert!(row.next().is_some(), "the row says what it is");
    press(&mut o, 0);
    assert_eq!(labels(&mut o, NEW).len(), 1, "it's loading");
    let played = "Voice message from Kim, 8 seconds";
    o.wait_until("the dot is gone", |o| {
        labels(o, "Voice message from")[0] == played
    });
    assert!(!place(&mut o, 0).is_zero());
    go_to(&mut o, 0, 8);
    o.wait_until("its end", |o| standing(o, 0) == Standing::Stopped);
    assert_eq!(place(&mut o, 0), Duration::ZERO, "from the start next time");
    assert_eq!(o.toast(), None);
    let id = o.update(|s, _, _| heard(s, 0).file.id);
    o.wait_until("it's kept", |o| {
        let played = o.client.voice_messages_played().expect("read");
        played.contains(&id) && played.len() == 1
    });
    assert_eq!(
        standing(&mut o, 1),
        Standing::Stopped,
        "the next doesn't start"
    );
}

#[gpui::test]
fn one_thing_plays_at_a_time(cx: &mut TestAppContext) {
    let mut o = open(cx);
    play(&mut o, 0);
    play(&mut o, 1);
    assert_eq!(standing(&mut o, 0), Standing::Stopped);
    assert!(!place(&mut o, 0).is_zero(), "it goes on from there");
    // Your own recording, and back.
    o.recorded();
    assert_eq!(
        standing(&mut o, 1),
        Standing::Stopped,
        "recording stopped it"
    );
    play(&mut o, 0);
    let draft = |o: &mut Opened<'_>| o.update(|s, _, _| s.voice_messages.listener.draft_at());
    assert_eq!(draft(&mut o), None);
    o.update(|s, window, cx| s.play_voice_message(window, cx));
    assert!(draft(&mut o).is_some());
    assert_eq!(standing(&mut o, 0), Standing::Stopped);
    press(&mut o, 0);
    assert_eq!(draft(&mut o), None);
    // Deleting or sending the recording leaves what plays alone.
    o.wait_until("the sound", is_playing);
    o.clear();
    assert_eq!(standing(&mut o, 0), Standing::Playing);
}

#[gpui::test]
fn nothing_plays_into_a_recording(cx: &mut TestAppContext) {
    let mut o = open(cx);
    // Still loading when the recording begins.
    press(&mut o, 0);
    o.record();
    assert_eq!(standing(&mut o, 0), Standing::Stopped);
    press(&mut o, 0);
    assert_eq!(standing(&mut o, 0), Standing::Stopped);
    assert!(
        o.toast()
            .is_some_and(|toast| toast.contains("Stop recording"))
    );
}

#[gpui::test]
fn the_keyboard_plays_moves_and_stops(cx: &mut TestAppContext) {
    let mut o = open(cx);
    // Onto the newest row.
    o.cx.simulate_keystrokes("shift-tab space");
    assert_eq!(standing(&mut o, 0), Standing::Stopped);
    o.wait_until("the sound", |o| standing(o, 1) == Standing::Playing);
    o.cx.simulate_keystrokes("space");
    assert_eq!(standing(&mut o, 1), Standing::Stopped);

    // The slider moves it, playing or not.
    o.update(|s, window, cx| {
        s.go_to_place(&heard(s, 0), Duration::from_secs(1), false, window, cx)
    });
    for _ in 0..80 {
        if o.focused().as_deref() == Some("Place in the voice message") {
            break;
        }
        o.cx.simulate_keystrokes("tab");
    }
    let value = |o: &mut Opened<'_>| {
        let tree = a11y_tree::tree(o.cx);
        let node = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.focus.as_ref());
        node.and_then(|n| n.value.clone()).unwrap_or_default()
    };
    assert_eq!(value(&mut o), "0:01 of 0:08");
    o.cx.simulate_keystrokes("right");
    assert_eq!(value(&mut o), "0:06 of 0:08");
    assert_eq!(standing(&mut o, 0), Standing::Stopped, "it only moved");
    play_held(&mut o, 0);
    assert_eq!(place(&mut o, 0), Duration::from_secs(6));
    o.cx.simulate_keystrokes("home");
    assert_eq!(place(&mut o, 0), Duration::ZERO);
    assert_eq!(standing(&mut o, 0), Standing::Playing);
    o.cx.simulate_keystrokes("right");
    assert_eq!(place(&mut o, 0), Duration::from_secs(5));
}

#[gpui::test]
fn a_click_on_the_drawing_plays_from_there(cx: &mut TestAppContext) {
    let mut o = open(cx);
    Pretend::Stuck.in_this_test();
    // The last one drawn: the newest.
    let drawn = o.cx.debug_bounds("voice-place").expect("the drawing");
    let at = |part: f32| point(drawn.left() + drawn.size.width * part, drawn.center().y);
    o.cx.simulate_click(at(0.75), Modifiers::none());
    assert_eq!(place(&mut o, 1).as_secs(), 6);
    o.wait_until("the speakers", |o| standing(o, 1) == Standing::Playing);
    o.cx.simulate_click(at(0.25), Modifiers::none());
    assert_eq!(place(&mut o, 1).as_secs(), 2);
    assert_eq!(standing(&mut o, 1), Standing::Playing);
    // Where the composer had the keys, it has them still.
    let before = o.typed();
    o.cx.simulate_input("x");
    assert_eq!(o.typed(), format!("{before}x"));
}

#[gpui::test]
fn the_speed_holds_for_all_and_is_kept(cx: &mut TestAppContext) {
    let mut o = open(cx);
    play(&mut o, 0);
    o.update(|s, _, cx| s.change_voice_speed(cx));
    o.update(|s, _, cx| s.change_voice_speed(cx));
    assert_eq!(labels(&mut o, "Speed"), ["Speed: 2×", "Speed: 2×"]);
    // On a busy machine it may stand still at times, so not in every second.
    let mut from = (place(&mut o, 0), Instant::now());
    o.wait_until("a second at twice the speed", |o| {
        let (at, took) = (place(o, 0), from.1.elapsed());
        if took < Duration::from_secs(1) {
            return false;
        }
        let was = std::mem::replace(&mut from, (at, Instant::now())).0;
        if at > Duration::from_secs(5) {
            go_to(o, 0, 0);
            from.0 = Duration::ZERO;
        }
        at.saturating_sub(was) > took.mul_f32(1.5)
    });
    o.wait_until("it's kept", |o| {
        o.client.voice_speed() == VoiceSpeed::Double
    });
    // Your own recording plays as you said it.
    o.record();
    o.wait_until("more of it", |o| o.length() > Duration::from_millis(1_200));
    o.update(|s, _, cx| s.stop_voice_message(cx));
    o.wait_until("the recording", |o| o.now() == Now::Ready);
    o.update(|s, window, cx| s.play_voice_message(window, cx));
    let started = Instant::now();
    o.wait_until("its end", |o| !is_playing(o));
    assert!(started.elapsed() >= Duration::from_millis(1_100));
    o.update(|s, _, cx| s.change_voice_speed(cx));
    assert_eq!(
        labels(&mut o, "Speed").first().map(String::as_str),
        Some("Speed: 1×")
    );
}

#[gpui::test]
fn one_that_isnt_here_loads_first_and_says_when_it_cant(cx: &mut TestAppContext) {
    let (kim, sound) = (person("Kim"), sound(1.0));
    let mut o = open_with(cx, true, |channel| vec![said(channel, 1, &kim, &sound)]);
    press(&mut o, 0);
    // The download gets no further until this test waits for it.
    assert!(matches!(standing(&mut o, 0), Standing::Fetching { .. }));
    std::thread::sleep(Duration::from_millis(320));
    o.cx.executor().advance_clock(TICK);
    assert!(o.says("Loading"));
    // Pressed again: never mind.
    press(&mut o, 0);
    assert_eq!(standing(&mut o, 0), Standing::Stopped);
    assert!(!o.says("Loading"));
    // There's no server to fetch it from.
    press(&mut o, 0);
    o.wait_until("the failure", |o| standing(o, 0) == Standing::Stopped);
    let toast = o.toast().unwrap_or_default();
    assert!(
        toast.starts_with("Couldn't load the voice message. "),
        "{toast}"
    );
    let label = "Voice message from Kim, 1 second, not played";
    assert_eq!(labels(&mut o, "Voice message from"), [label]);
}

#[gpui::test]
fn a_damaged_one_says_so_and_can_be_saved(cx: &mut TestAppContext) {
    let mut o = open(cx);
    let whole = sound(8.0).file;
    keep(&mut o, 0, whole[..whole.len() / 2].to_vec());
    press(&mut o, 0);
    o.wait_until("the end", |o| standing(o, 0) == Standing::Damaged);
    let label = "Voice message from Kim, 8 seconds, can't be played";
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(tree.buttons_in(label), ["Save…"]);
    // The other one plays.
    play(&mut o, 1);
}

#[gpui::test]
fn without_speakers_it_says_so_and_stays_new(cx: &mut TestAppContext) {
    let mut o = open(cx);
    Pretend::None.in_this_test();
    press(&mut o, 0);
    o.wait_until("the failure", |o| standing(o, 0) == Standing::Stopped);
    assert_eq!(
        o.toast().as_deref(),
        Some("Couldn't play it: there are no speakers")
    );
    assert_eq!(labels(&mut o, NEW).len(), 2);
}

/// Pulled out on the way: it says so, and goes on from there the next time.
#[gpui::test]
fn speakers_that_go_midway_are_said_and_it_keeps_its_place(cx: &mut TestAppContext) {
    let mut o = open(cx);
    Pretend::Unplug.in_this_test();
    press(&mut o, 0);
    o.wait_until("the failure", |o| standing(o, 0) == Standing::Stopped);
    assert_eq!(
        o.toast().as_deref(),
        Some("Couldn't play it: the speakers stopped")
    );
    assert!(!place(&mut o, 0).is_zero());
    Pretend::Speech.in_this_test();
    play(&mut o, 0);
}

/// It goes on while you read elsewhere, and a line on top stops it or leads to it.
#[gpui::test]
fn it_plays_on_out_of_view_with_a_line_that_stops_it(cx: &mut TestAppContext) {
    let mut o = open_after(cx, 60);
    // Up to it, and down again.
    o.update(|s, _, cx| {
        let list = s.list.as_ref().expect("a list");
        crate::list_scroll::reveal(&list.state, 0);
        cx.notify();
    });
    play(&mut o, 0);
    let line = |o: &mut Opened<'_>| labels(o, LINE).len();
    assert_eq!(line(&mut o), 0, "its message is there to see");
    o.update(|s, _, cx| {
        let list = s.list.as_ref().expect("a list");
        crate::list_scroll::reveal(&list.state, 61);
        cx.notify();
    });
    o.wait_until("the line", |o| line(o) == 1);
    // Its thread shows it too.
    o.update(|s, window, cx| {
        let list = s.list.as_ref().expect("a list");
        let root = list.view.rows(0..1).expect("rows").remove(0);
        s.open_thread(&root, window, cx);
    });
    o.wait_until("its thread", |o| line(o) == 0);
    o.update(|s, window, cx| s.close_thread(window, cx));
    o.wait_until("the line", |o| line(o) == 1);
    let elsewhere = o.elsewhere;
    o.update(|s, _, cx| s.select_channel(elsewhere, cx));
    o.wait_until("some more", |_| true);
    assert!(is_playing(&mut o));
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(
        tree.buttons_in(LINE),
        [
            "Stop playing",
            "Voice message from Kim: show it",
            "Speed: 1×"
        ]
    );
    // Hidden, or behind another app: still.
    o.cx.simulate_visibility_change(WindowVisibility::Hidden);
    o.wait_until("a tick", |_| true);
    assert!(is_playing(&mut o));
    o.cx.simulate_visibility_change(WindowVisibility::Visible);

    o.update(|s, window, cx| s.go_to_what_is_heard(window, cx));
    let channel = o.channel;
    assert_eq!(o.update(|s, _, _| s.channel), Some(channel));
    o.wait_until("its message", |o| line(o) == 0);
    assert!(is_playing(&mut o));
    o.update(|s, _, cx| s.select_channel(elsewhere, cx));
    o.wait_until("the line", |o| line(o) == 1);
    o.update(|s, _, cx| s.stop_listening(cx));
    assert_eq!((is_playing(&mut o), line(&mut o)), (false, 0));
}

#[gpui::test]
fn it_stops_when_the_app_is_put_away_and_at_sign_out(cx: &mut TestAppContext) {
    let mut o = open(cx);
    for away in [
        PutAway::WindowClosed,
        PutAway::ScreenLocked,
        PutAway::Asleep,
        PutAway::SwitchedUser,
    ] {
        play(&mut o, 0);
        o.cx.update(|_, cx| cx.set_global(away));
        assert_eq!(standing(&mut o, 0), Standing::Stopped, "{away:?}");
        // One that was loading doesn't start behind the lock.
        press(&mut o, 1);
        o.cx.update(|_, cx| cx.set_global(away));
        assert_eq!(standing(&mut o, 1), Standing::Stopped, "{away:?}");
    }
    play(&mut o, 0);
    o.update(|s, _, cx| s.end_session(None, cx));
    assert!(!is_playing(&mut o));
}

/// A message that goes takes its sound with it.
#[gpui::test]
fn it_stops_with_its_message(cx: &mut TestAppContext) {
    use yapp_client_core::ClientEvent;
    let (kim, sound) = (person("Kim"), sound(8.0));
    let mut sent = Vec::new();
    let mut o = open_with(cx, true, |channel| {
        sent = vec![
            said(channel, 1, &kim, &sound),
            said(channel, 2, &kim, &sound),
        ];
        sent.clone()
    });
    let channel_id = o.channel;
    let messages = Some(ClientEvent::MessagesChanged { channel_id });
    let changed = |o: &mut Opened<'_>, message: MessageDto| {
        let cache = o.client.cache_for_tests();
        let applied = o.rt.block_on(cache.apply_messages(vec![message]));
        applied.expect("applied");
        o.update(|s, _, cx| s.on_event(messages.clone(), cx));
    };
    for n in 0..2 {
        keep(&mut o, n, sound.file.clone());
    }
    // Reacted to, or its caption edited: it plays on.
    play(&mut o, 1);
    let edited = MessageDto {
        body: "listen".into(),
        rev: 1,
        ..sent[1].clone()
    };
    changed(&mut o, edited.clone());
    assert!(is_playing(&mut o));
    let without = MessageDto {
        attachments: Vec::new(),
        rev: 2,
        ..edited
    };
    changed(&mut o, without);
    assert!(!is_playing(&mut o), "its file was removed");

    play(&mut o, 0);
    let gone = MessageDto {
        body: String::new(),
        attachments: Vec::new(),
        deleted: true,
        rev: 1,
        ..sent[0].clone()
    };
    changed(&mut o, gone);
    assert!(!is_playing(&mut o), "deleted");
}

#[gpui::test]
fn it_stops_when_you_block_who_sent_it(cx: &mut TestAppContext) {
    use yapp_client_core::ClientEvent;
    let mut o = open(cx);
    play(&mut o, 0);
    let kim = o.update(|s, _, _| {
        let list = s.list.as_ref().expect("a list");
        list.view.rows(0..1).expect("rows")[0].author.id
    });
    o.client.pretend_blocked(kim);
    o.update(|s, _, cx| s.on_event(Some(ClientEvent::BlocksChanged), cx));
    assert!(!is_playing(&mut o));
    // Folded: nothing of it is offered, nor played by its key.
    assert_eq!(labels(&mut o, "Voice message from").len(), 0);
    o.cx.simulate_keystrokes("shift-tab space");
    assert_eq!(standing(&mut o, 1), Standing::Stopped);
}

#[gpui::test]
fn it_stops_when_you_lose_the_channel(cx: &mut TestAppContext) {
    use yapp_client_core::ClientEvent;
    let mut o = open(cx);
    play(&mut o, 0);
    let (cache, channel) = (o.client.cache_for_tests(), o.channel);
    let removed = o.rt.block_on(cache.remove_channel(channel));
    removed.expect("removed");
    o.update(|s, _, cx| s.on_event(Some(ClientEvent::ChannelsChanged), cx));
    assert!(!is_playing(&mut o));
}

#[gpui::test]
fn half_a_second_is_shown_as_a_second(cx: &mut TestAppContext) {
    let o = open_short(cx);
    let tree = a11y_tree::tree(o.cx);
    let place = tree.labelled("Place in the voice message");
    assert_eq!(place.value.as_deref(), Some("0:00 of 0:01"));
    assert!(o.cx.debug_bounds("time 0:01").is_some());
}
