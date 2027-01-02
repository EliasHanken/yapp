//! Asking a bot aloud in the shell, over a call that isn't connected to anything, with made-up
//! speech.

use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Modifiers, MouseButton, TestAppContext, point, px, size};
use yapp_client_core::ask::pretend::PretendVoice;
use yapp_client_core::ask::{AskStep, ByHand, HOLD};
use yapp_client_core::call::PretendCall;
use yapp_client_core::speech::made_up::MadeUpSpeech;
use yapp_client_core::speech::{NoSpeech, Readiness};
use yapp_client_core::{ClientEvent, SoundPrefs};
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::http::{UserDto, VoiceStateDto};

use super::key::Silent;
use super::{Owner, ToAsk, to_ask};
use crate::a11y_tree::tree;
use crate::camera_view::shell_tests::OneCamera;
use crate::composer::ComposeTarget;
use crate::lifecycle::PutAway;
use crate::message_row;
use crate::person_menu::shell_tests::seat;
use crate::shell_fixture::{Opened, message, open, person, workspace};
use crate::sounds::{Sound, Sounds};
use crate::ui::shortcut::testing::with_both_names;

struct Call<'a> {
    o: Opened<'a>,
    _call: PretendCall,
    room: ChannelId,
    bo: UserDto,
    atlas: UserDto,
    speech: MadeUpSpeech,
    voice: PretendVoice,
}

fn bot(name: &str) -> UserDto {
    UserDto {
        bot: true,
        ..person(name)
    }
}

/// You're in lounge with Bo, and Atlas, your agent, reads its chat.
fn in_a_call(cx: &mut TestAppContext) -> Call<'_> {
    let mut dto = workspace("Home", Role::Member, &["general", "lounge"]);
    dto.channels[1].medium = ChannelMedium::Voice;
    let room = dto.channels[1].id;
    let (bo, atlas) = (person("Bo"), bot("Atlas"));
    let hello = message(dto.channels[0].id, 1, &bo, "hello");
    let mut o = open(cx, vec![dto], vec![hello]);
    let speech = MadeUpSpeech::saying("add the boat");
    let (made_up, runtime) = (speech.clone(), o.rt.handle().clone());
    let (call, voice) = o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.left_at.details_open = false;
        cx.notify();
        let call = s.client.pretend_engine(Arc::new(OneCamera::default()));
        (call, s.client.pretend_speech(made_up, &runtime))
    });
    let known = o.shell(|s, _, _| s.client.clone());
    let people = vec![bo.clone(), atlas.clone()];
    (o.rt.block_on(known.pretend_people(people))).expect("known");
    let mut c = Call {
        o,
        _call: call,
        room,
        bo,
        atlas,
        speech,
        voice,
    };
    c.sits(None);
    c.news(ClientEvent::VoiceChanged);
    c.whom(vec![c.atlas()]);
    c.o.bring_to_front();
    c
}

impl Call<'_> {
    fn atlas(&self) -> ToAsk {
        ToAsk {
            bot: self.atlas.clone(),
            of: Some(Owner::You),
            there: true,
        }
    }

    fn whom(&mut self, whom: Vec<ToAsk>) {
        self.o.shell(|s, _, cx| {
            s.pretend_to_ask(whom);
            cx.notify();
        });
    }

    /// You and Bo, who asks `asking`.
    fn sits(&mut self, asking: Option<UserId>) {
        let (room, bo) = (self.room, self.bo.id);
        self.o.shell(|s, _, cx| {
            let theirs = VoiceStateDto {
                asking,
                ..seat(bo, room)
            };
            let seats = vec![theirs, seat(s.client.user_id(), room)];
            s.client.pretend_in_voice(room, seats);
            cx.notify();
        });
    }

    fn news(&mut self, news: ClientEvent) {
        self.o.shell(|s, _, cx| s.on_event(Some(news), cx));
    }

    fn sets_key(&mut self, key: &'static str) {
        self.o.shell(|s, _, cx| s.set_ask_key(Some(key.into()), cx));
        let set = self.o.until(|s| s.client.ask_key().as_deref() == Some(key));
        assert!(set, "the key is kept");
    }

    fn step(&mut self) -> Option<AskStep> {
        self.o
            .shell(|s, _, _| s.client.asking().map(|now| now.step))
    }

    fn is_held(&mut self) -> bool {
        self.step().is_some_and(AskStep::is_listening)
    }

    /// You say it, and it's understood.
    fn says_it(&mut self) {
        self.voice.says(3);
        let all = (self.o).until(|s| {
            let now = s.client.asking();
            now.is_some_and(|now| now.words.as_str() == "add the boat")
        });
        assert!(all, "understood");
        self.news(ClientEvent::AskChanged);
    }

    fn comes_to_nothing(&mut self) {
        let over = self.o.until(|s| s.client.asking().is_none());
        assert!(over, "{:?}", self.step());
        assert!(!self.voice.is_listened_to() && !self.speech.is_listening());
        self.news(ClientEvent::AskChanged);
    }

    /// The call hears nothing of you, though nothing listens, and the box says so.
    fn is_silent(&mut self, silent: Silent, what: &str) {
        let now = self.o.shell(|s, _, _| s.ask_silences_you());
        assert_eq!(now, silent, "{what}");
        assert!(self.voice.is_withheld(), "{what}");
        assert!(!self.voice.is_listened_to(), "{what}");
        self.news(ClientEvent::AskChanged);
        let said = self.status();
        assert!(said.contains("The call doesn't hear you"), "{what}: {said}");
        let one_press = self.o.cx.debug_bounds("ask-talk").is_some();
        assert_eq!(one_press, silent != Silent::Down, "{what}");
    }

    /// It hears you again.
    fn is_heard(&mut self, what: &str) {
        assert!(!self.voice.is_withheld(), "{what}");
        self.news(ClientEvent::AskChanged);
        assert!(self.o.cx.debug_bounds("ask-talk").is_none(), "{what}");
    }

    fn clicks(&mut self, what: &'static str) {
        let at = self.o.cx.debug_bounds(what).expect(what).center();
        self.o.cx.simulate_click(at, Modifiers::default());
    }

    /// It's as `step` says.
    fn is(&mut self, step: AskStep) {
        let is = (self.o).until(|s| s.client.asking().is_some_and(|now| now.step == step));
        assert!(is, "{step:?}: {:?}", self.step());
        self.news(ClientEvent::AskChanged);
    }

    fn waits(&mut self) {
        let waits = self.o.until(|s| {
            let now = s.client.asking();
            now.is_some_and(|now| matches!(now.step, AskStep::Waiting))
        });
        assert!(waits, "{:?}", self.step());
        self.news(ClientEvent::AskChanged);
    }

    fn presses_the_chip(&mut self) {
        let at = self.o.cx.debug_bounds("ask-hold").expect("the chip");
        let (left, none) = (MouseButton::Left, Modifiers::default());
        self.o.cx.simulate_mouse_down(at.center(), left, none);
    }

    fn lets_go_of_the_chip(&mut self) {
        let (left, none) = (MouseButton::Left, Modifiers::default());
        self.o.cx.simulate_mouse_up(Default::default(), left, none);
    }

    /// Enter on the chip.
    fn enters(&mut self) {
        for _ in 0..80 {
            if self.focused().is_some_and(|on| on.starts_with("Ask Atlas")) {
                return self.o.press("enter");
            }
            self.o.cx.simulate_keystrokes("tab");
        }
        panic!("Tab never reached the chip");
    }

    /// The keys go to the messages, where many a one does something.
    fn is_in_the_messages(&mut self) -> bool {
        self.o.cx.update(|window, _| {
            let here = window.context_stack();
            here.iter().any(|on| on.contains(message_row::LIST_CONTEXT))
        })
    }

    fn goes_to_the_messages(&mut self) {
        let went = self
            .o
            .shell(|s, window, cx| s.go_to_rows(ComposeTarget::Channel, window, cx));
        self.o.cx.run_until_parked();
        assert!(went && self.is_in_the_messages());
    }

    fn focused(&mut self) -> Option<String> {
        let tree = tree(self.o.cx);
        let mut nodes = tree.nodes.iter();
        let on = nodes.find(|n| Some(&n.key) == tree.focus.as_ref());
        on.and_then(|n| n.label.clone())
    }

    /// All that a screen reader is told of by itself.
    fn status(&mut self) -> String {
        let tree = tree(self.o.cx);
        let said = tree.with_role("Status").into_iter();
        let said: Vec<_> = said.filter_map(|one| one.label.clone()).collect();
        said.join("\n")
    }

    fn toast(&mut self) -> Option<String> {
        self.o
            .shell(|s, _, _| s.toasts.showing().map(|(said, _)| said.to_string()))
    }
}

/// Something done in a call.
type Does = fn(&mut Call<'_>);

/// Each way to hold it, and to let go.
const WAYS: [(&str, Does, Does); 3] = [
    (
        "the key",
        |c| c.o.cx.simulate_keystrokes("f9"),
        |c| c.o.comes_up("f9"),
    ),
    (
        "the mouse",
        |c| c.presses_the_chip(),
        |c| c.lets_go_of_the_chip(),
    ),
    ("Enter", |c| c.enters(), |c| c.enters()),
];

#[gpui::test]
fn held_your_words_show_and_let_go_of_they_wait_and_can_be_taken_back(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.sets_key("f9");
    for (how, hold, let_go) in WAYS {
        hold(&mut c);
        assert!(c.is_held() && c.voice.is_withheld(), "{how}");
        c.says_it();
        assert!(c.o.cx.debug_bounds("ask-card").is_some(), "{how}");
        assert!(c.status().contains("You're asking Atlas"), "{how}");
        let_go(&mut c);
        c.waits();
        let said = c.status();
        assert!(
            said.contains("add the boat.") && said.contains("Escape takes it back"),
            "{how}: {said}"
        );
        c.is_heard(how);
        c.o.cx.simulate_keystrokes("escape");
        c.comes_to_nothing();
        assert_eq!(c.toast(), None, "{how}: you know");
    }
}

/// In a narrow window the card reaches as far to the right as a toast does.
#[gpui::test]
fn its_card_covers_no_toast(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let mut c = in_a_call(cx);
        c.sets_key("f9");
        c.o.cx.simulate_resize(size(px(560.0), px(600.0)));
        c.o.shell(|s, _, cx| s.show_toast("Message deleted", Some(Rc::new(|_, _, _| {})), cx));
        c.o.cx.simulate_keystrokes("f9");
        c.says_it();
        c.o.cx.run_until_parked();
        let card = c.o.cx.debug_bounds("ask-card").expect("the card");
        let toast = c.o.cx.debug_bounds("toast").expect("the toast");
        assert!(!toast.intersects(&card), "{toast:?} {card:?}");
        assert!(toast.top() > px(0.0), "and it's in sight: {toast:?}");
    });
}

#[gpui::test]
fn escape_throws_it_away_and_the_call_hears_you_once_you_let_go(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.sets_key("f9");
    for (how, hold, let_go) in WAYS {
        hold(&mut c);
        c.says_it();
        c.o.cx.simulate_keystrokes("escape");
        c.comes_to_nothing();
        let silent = match how {
            "Enter" => Silent::Locked,
            _ => Silent::Down,
        };
        c.is_silent(silent, how);
        let_go(&mut c);
        c.is_heard(how);
    }
    // Enter holds it, and one press on the box lets go.
    c.enters();
    c.o.cx.simulate_keystrokes("escape");
    c.comes_to_nothing();
    c.clicks("ask-talk");
    c.is_heard("one press");
}

#[gpui::test]
fn the_key_still_down_begins_no_other(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.sets_key("f9");
    c.o.shell(|_, _, cx| cx.notify());
    let before = c.voice.times_listened_to();
    c.o.hold("f9", 2);
    c.says_it();
    c.o.cx.simulate_keystrokes("escape");
    c.comes_to_nothing();
    c.o.goes_on("f9", 3);
    assert_eq!((c.step(), c.voice.times_listened_to()), (None, before + 1));
    c.o.comes_up("f9");
    c.o.cx.simulate_keystrokes("f9");
    assert!(c.is_held(), "pressed again it does");
}

/// What you say is for whom you see: nothing goes that you may not know of, and nobody hears you
/// before you're seen to be back.
#[gpui::test]
fn a_release_that_could_go_unseen_throws_it_away(cx: &mut TestAppContext) {
    let away: [(&str, Does); 2] = [
        ("another window", |c| c.o.cx.deactivate_window()),
        ("the lock screen", |c| {
            c.o.cx.update(|_, cx| cx.set_global(PutAway::ScreenLocked));
        }),
    ];
    let back: [(&str, Does); 3] = [
        ("a key", |c| c.o.press("a")),
        ("a click anywhere", |c| {
            (c.o.cx).simulate_click(point(px(600.0), px(2.0)), Modifiers::default());
        }),
        ("one press on the box", |c| c.clicks("ask-talk")),
    ];
    let mut c = in_a_call(cx);
    c.sets_key("f9");
    for (how, hold, _) in WAYS {
        for (what, happens) in away {
            for (comes, is_back) in back {
                let what = format!("{how}, {what}, {comes}");
                hold(&mut c);
                assert!(c.is_held(), "{what}");
                happens(&mut c);
                c.o.cx.run_until_parked();
                c.comes_to_nothing();
                assert_eq!(c.toast(), None, "{what}");
                c.is_silent(Silent::Unseen, &what);
                c.o.bring_to_front();
                // A shortcut may be pressed with the key still down.
                c.o.cx.simulate_keystrokes("cmd-shift-9");
                c.is_silent(Silent::Unseen, &what);
                is_back(&mut c);
                c.is_heard(&what);
            }
        }
    }
}

/// You went on to another app and may talk to the call from there: a sound and a notification say
/// that it doesn't hear you, once, and the notification goes when it does.
#[gpui::test]
fn left_silent_outside_yapp_you_are_told(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.sets_key("f9");
    c.o.cx.update(|_, cx| cx.set_app_identity("test", "Test"));
    let (sounds, overheard) = Sounds::overheard();
    c.o.shell(|s, _, _| {
        s.notifications = Some(Default::default());
        s.sounds = sounds;
    });
    let there = |c: &mut Call<'_>| -> Vec<String> {
        let there = c.o.cx.delivered_system_notifications().into_iter();
        there.map(|one| one.title.to_string()).collect()
    };
    for (how, hold, _) in WAYS {
        hold(&mut c);
        c.news(ClientEvent::AskChanged);
        assert_eq!(
            (overheard.played(), there(&mut c)),
            (vec![], vec![]),
            "{how}"
        );
        c.o.cx.deactivate_window();
        c.comes_to_nothing();
        c.is_silent(Silent::Unseen, how);
        assert_eq!(overheard.played(), [Sound::Mute], "{how}");
        assert_eq!(there(&mut c), ["The call doesn't hear you"], "{how}");
        c.o.cx.update(|_, cx| cx.set_global(PutAway::ScreenLocked));
        c.o.bring_to_front();
        c.is_silent(Silent::Unseen, how);
        assert_eq!(overheard.played(), [], "{how}: once");
        c.o.press("a");
        c.is_heard(how);
        assert_eq!(there(&mut c), Vec::<String>::new(), "{how}");
    }
    // Let go of in time there's nothing to say, nor with sounds off anything to hear.
    c.o.cx.deactivate_window();
    assert_eq!((overheard.played(), there(&mut c)), (vec![], vec![]));
    c.o.bring_to_front();
    let off =
        c.o.shell(|s, _, _| (s.client.clone(), s.client.sound_prefs()));
    (c.o.rt)
        .block_on(off.0.set_sound_prefs(SoundPrefs { on: false, ..off.1 }))
        .expect("kept");
    c.o.cx.simulate_keystrokes("f9");
    c.o.cx.deactivate_window();
    c.comes_to_nothing();
    assert_eq!(overheard.played(), []);
    assert_eq!(there(&mut c), ["The call doesn't hear you"]);
}

/// Back with the key still down, the system repeats it: that's not you doing something. Letting go
/// is, and so is pressing it again, which asks anew.
#[gpui::test]
fn a_key_that_is_only_repeated_doesnt_say_youre_back(cx: &mut TestAppContext) {
    let lost: [(&str, Does); 2] = [
        ("another window", |c| {
            c.o.cx.deactivate_window();
            c.o.bring_to_front();
        }),
        ("⌘", |c| {
            let down = Modifiers::command();
            c.o.cx.simulate_modifiers_change(down);
            c.o.cx.simulate_modifiers_change(Modifiers::default());
        }),
    ];
    let mut c = in_a_call(cx);
    c.sets_key("f9");
    for (what, loses) in lost {
        for again in [false, true] {
            c.o.cx.simulate_keystrokes("f9");
            loses(&mut c);
            c.comes_to_nothing();
            c.o.goes_on("f9", 5);
            c.is_silent(Silent::Unseen, what);
            assert_eq!(c.step(), None, "{what}: nor does it begin another");
            if again {
                c.o.cx.simulate_keystrokes("f9");
                assert!(c.is_held(), "{what}");
                c.says_it();
            }
            c.o.comes_up("f9");
            if again {
                c.waits();
                c.o.cx.simulate_keystrokes("escape");
                c.comes_to_nothing();
            }
            c.is_heard(what);
        }
    }
}

/// The key whose release nobody saw, pressed again: it asks, and the call hears none of it. Also a
/// key that does something where you are, and whatever you did in between.
#[gpui::test]
fn pressed_again_after_its_release_went_unseen_it_asks(cx: &mut TestAppContext) {
    let between: [(&str, Does); 3] = [
        ("nothing", |_| {}),
        ("a click", |c| {
            (c.o.cx).simulate_click(point(px(600.0), px(2.0)), Modifiers::default());
        }),
        ("another key", |c| c.o.press("f7")),
    ];
    let mut c = in_a_call(cx);
    // Space plays what's in a message if it can be, and M always opens the message's menu.
    for key in ["m", "space"] {
        c.sets_key(key);
        for is_anew in [true, false] {
            for (what, back) in between {
                let what = format!("{key}, {what}, pressed anew: {is_anew}");
                c.goes_to_the_messages();
                c.o.cx.simulate_keystrokes(key);
                assert!(c.is_held(), "{what}");
                c.o.cx.deactivate_window();
                c.comes_to_nothing();
                c.o.bring_to_front();
                back(&mut c);
                let is_back = !what.contains("nothing");
                if is_back {
                    c.is_heard(&what);
                    c.goes_to_the_messages();
                }
                assert!(c.is_in_the_messages(), "{what}");
                match is_anew {
                    true => c.o.cx.simulate_keystrokes(key),
                    false => c.o.goes_on(key, 1),
                }
                if is_back || is_anew {
                    assert!(c.is_held() && c.voice.is_withheld(), "{what}");
                    c.says_it();
                } else {
                    c.is_silent(Silent::Unseen, &what);
                }
                assert!(c.is_in_the_messages(), "{what}: nothing else came of it");
                c.o.comes_up(key);
                c.o.cx.simulate_keystrokes("escape");
                c.comes_to_nothing();
                c.is_heard(&what);
            }
        }
    }
}

/// The next call begins with the key still down: it hears you once that comes up.
#[gpui::test]
fn another_call_hears_nothing_of_you_either_until_you_let_go(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.sets_key("f9");
    for (how, hold, let_go) in WAYS {
        hold(&mut c);
        c.o.shell(|s, _, _| s.client.pretend_in_voice(ChannelId::new(), vec![]));
        c.news(ClientEvent::VoiceChanged);
        c.comes_to_nothing();
        // Nobody to ask there.
        assert!(c.o.cx.debug_bounds("ask-hold").is_none(), "{how}");
        c.sits(None);
        c.news(ClientEvent::VoiceChanged);
        let silent = match how {
            "Enter" => Silent::Locked,
            _ => Silent::Down,
        };
        c.is_silent(silent, how);
        let atlas = c.atlas();
        c.whom(vec![atlas]);
        c.is_silent(silent, how);
        let_go(&mut c);
        c.is_heard(how);
    }
}

/// It couldn't begin, or broke off: whoever holds the key believes that the call doesn't hear.
#[gpui::test]
fn refused_or_failed_the_call_hears_you_once_you_let_go(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.sets_key("f9");
    for refuses in [true, false] {
        for (how, hold, let_go) in WAYS {
            c.speech.breaks_off(Some(NoSpeech::Failed));
            let readiness = match refuses {
                true => Readiness::Not(NoSpeech::NotAllowed),
                false => Readiness::Ready {
                    language: "English".into(),
                },
            };
            c.speech.is(readiness.clone());
            c.o.shell(|s, _, cx| s.look_at_speech(cx));
            let looked = Some(readiness);
            assert!(c.o.until(|s| s.client.speech_readiness() == looked));
            hold(&mut c);
            c.voice.says(1);
            c.comes_to_nothing();
            let silent = match how {
                "Enter" => Silent::Locked,
                _ => Silent::Down,
            };
            c.is_silent(silent, how);
            let_go(&mut c);
            c.is_heard(how);
        }
    }
}

/// The time it can be read in runs only while YAPP is in front, whatever is open in it.
#[gpui::test]
fn it_waits_until_you_can_see_all_of_it(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.sets_key("f9");
    c.o.cx.simulate_keystrokes("f9");
    c.says_it();
    c.o.comes_up("f9");
    c.waits();
    c.o.cx.deactivate_window();
    std::thread::sleep(HOLD + Duration::from_millis(500));
    c.is(AskStep::Waiting);
    c.o.bring_to_front();
    c.o.shell(|s, window, cx| s.toggle_settings(window, cx));
    c.o.cx.run_until_parked();
    let card = c.o.cx.debug_bounds("ask-card").expect("over Settings");
    // What's under the pointer there is the card, and not what closes Settings.
    c.o.cx
        .simulate_click(card.origin + point(px(4.0), px(4.0)), Modifiers::default());
    assert!(c.o.shell(|s, _, _| s.has_modal()), "it's still open");
    let since = Instant::now();
    c.comes_to_nothing();
    assert!(since.elapsed() < HOLD * 3, "and then it goes");
}

/// The settings have your call too: what's held there is let go of there, and its menu is one.
#[gpui::test]
fn it_can_be_asked_from_the_settings(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.o.shell(|s, window, cx| s.toggle_settings(window, cx));
    c.o.cx.run_until_parked();
    c.presses_the_chip();
    assert!(c.is_held() && c.voice.is_withheld());
    c.says_it();
    c.lets_go_of_the_chip();
    c.waits();
    c.is_heard("the mouse");
    c.o.cx.simulate_keystrokes("escape");
    c.comes_to_nothing();
    assert!(c.o.shell(|s, _, _| s.has_modal()), "it's still open");
    c.clicks("ask-more");
    assert_eq!(tree(c.o.cx).with_role("Menu").len(), 1);
    c.o.shell(|s, window, cx| s.toggle_settings(window, cx));
    c.o.cx.run_until_parked();
    assert_eq!(tree(c.o.cx).with_role("Menu").len(), 0);
}

/// More than there's room for never goes by itself: it scrolls, and is sent by hand, also with keys
/// alone and a dialog open.
#[gpui::test]
fn too_long_to_be_shown_it_waits_for_you(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.sets_key("f9");
    let long = "word ".repeat(1_200);
    c.speech.says(&long);
    c.o.cx.simulate_keystrokes("f9");
    c.voice.says(1_200);
    let last = |s: &mut crate::shell::Shell| {
        let now = s.client.asking();
        now.is_some_and(|now| now.words.as_str().len() == long.len() - 1)
    };
    assert!(c.o.until(last));
    c.o.comes_up("f9");
    c.is(AskStep::ByHand(ByHand::TooLong));
    assert_eq!(
        c.o.shell(|s, _, _| s.ask.words.offset().y),
        px(0.0),
        "from the first word"
    );
    assert!(c.status().contains("There's more of it than fits here"));
    c.o.cx.simulate_keystrokes("pagedown");
    assert!(c.o.shell(|s, _, _| s.ask.words.offset().y) < px(0.0));
    c.o.shell(|s, window, cx| s.toggle_settings(window, cx));
    c.o.cx.run_until_parked();
    let (card, window) = {
        let card = c.o.cx.debug_bounds("ask-card").expect("over Settings");
        (card, c.o.cx.update(|window, _| window.viewport_size()))
    };
    assert!(
        card.top() >= px(0.0) && card.bottom() <= window.height,
        "{card:?}"
    );
    // Tab gets from the settings to the card, and to both of its buttons.
    let mut reached = Vec::new();
    for _ in 0..120 {
        c.o.cx.simulate_keystrokes("tab");
        reached.extend(c.focused());
    }
    for button in ["Throw away", "Send"] {
        assert!(reached.iter().any(|one| one == button), "{button}");
    }
    let send = match cfg!(target_os = "macos") {
        true => "cmd-enter",
        false => "ctrl-enter",
    };
    c.o.cx.simulate_keystrokes(send);
    c.comes_to_nothing();
}

#[gpui::test]
fn macos_is_only_asked_after_a_yes_in_the_app(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.speech.is(Readiness::ToAsk);
    c.o.shell(|s, _, cx| s.look_at_speech(cx));
    let to_ask =
        |s: &mut crate::shell::Shell| s.client.speech_readiness() == Some(Readiness::ToAsk);
    assert!(c.o.until(to_ask));
    for key in ["escape", "enter"] {
        c.presses_the_chip();
        c.lets_go_of_the_chip();
        assert_eq!((c.step(), c.speech.asked()), (None, 0), "only a question");
        assert!(c.o.shell(|s, _, _| s.confirming.is_some()));
        c.o.press(key);
        c.o.run_jobs();
    }
    assert_eq!(c.speech.asked(), 1, "after Continue, and not after Escape");
    c.o.cx.run_until_parked();
    c.presses_the_chip();
    assert!(c.is_held(), "allowed");
}

#[gpui::test]
fn a_model_is_only_fetched_after_a_yes_that_says_from_whom(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    let language = || "Norwegian".to_owned();
    c.speech.is(Readiness::ToFetch {
        language: language(),
    });
    c.o.shell(|s, _, cx| s.look_at_speech(cx));
    let to_fetch = Some(Readiness::ToFetch {
        language: language(),
    });
    assert!(c.o.until(|s| s.client.speech_readiness() == to_fetch));
    c.news(ClientEvent::AskChanged);
    assert!(c.status().contains("from Apple first, for Norwegian"));
    for key in ["escape", "enter"] {
        c.presses_the_chip();
        c.lets_go_of_the_chip();
        assert_eq!((c.step(), c.speech.fetched()), (None, 0), "only a question");
        assert!(c.o.shell(|s, _, _| s.confirming.is_some()));
        c.o.press(key);
        c.o.run_jobs();
    }
    assert_eq!(c.speech.fetched(), 1, "after the yes, and not after Escape");
    c.presses_the_chip();
    assert!(c.is_held());
}

#[gpui::test]
fn where_it_cant_be_the_chip_says_why_in_a_sentence(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    for why in [
        NoSpeech::NotHere,
        NoSpeech::NotAllowed,
        NoSpeech::DictationOff,
    ] {
        c.speech.is(Readiness::Not(why.clone()));
        c.o.shell(|s, _, cx| s.look_at_speech(cx));
        let not = Some(Readiness::Not(why.clone()));
        assert!(c.o.until(|s| s.client.speech_readiness() == not));
        c.news(ClientEvent::AskChanged);
        assert!(c.status().contains(&why.to_string()));
        c.presses_the_chip();
        c.lets_go_of_the_chip();
        assert_eq!((c.step(), c.toast()), (None, Some(why.to_string())));
    }
    c.whom(vec![]);
    assert!(c.o.cx.debug_bounds("ask-hold").is_none(), "nobody to ask");
}

#[gpui::test]
fn one_key_holds_one_thing(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.o.shell(|s, _, cx| s.set_aside_key(Some("f8".into()), cx));
    assert!(c.o.until(|s| s.client.aside_key().is_some()));
    c.o.shell(|s, _, cx| s.wait_for_ask_key(cx));
    for no in ["f8", "tab", "å", "cmd-k"] {
        c.o.cx.simulate_keystrokes(no);
        c.o.run_jobs();
        assert_eq!(c.o.shell(|s, _, _| s.client.ask_key()), None, "{no}");
    }
    c.o.cx.simulate_keystrokes("f9");
    assert!(c.o.until(|s| s.client.ask_key().as_deref() == Some("f9")));
    // And if the other is set to the same later, it has it.
    c.o.shell(|s, _, cx| s.set_aside_key(Some("f9".into()), cx));
    assert!(c.o.until(|s| s.client.aside_key().as_deref() == Some("f9")));
    c.o.cx.simulate_keystrokes("f9");
    assert_eq!(c.step(), None);
}

#[gpui::test]
fn others_see_whom_somebody_asks(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    let list: &'static str = Box::leak(format!("ask-list-{}", c.bo.id).into_boxed_str());
    assert!(c.o.cx.debug_bounds(list).is_none());
    c.sits(Some(c.atlas.id));
    assert!(c.o.cx.debug_bounds(list).is_some());
    let bo = seat(c.bo.id, c.room);
    let asks = VoiceStateDto {
        asking: Some(c.atlas.id),
        ..bo
    };
    let mark = c.o.shell(|s, _, _| s.ask_mark(&asks));
    assert_eq!(mark.as_deref(), Some("Asking Atlas"));
}

#[test]
fn your_agents_come_first_and_those_of_others_last() {
    let (me, bo) = (person("Ida"), person("Bo"));
    let agent = |name: &str, owner: &UserDto, connected: bool| yapp_protocol::agents::AgentDto {
        bot: bot(name),
        installation_id: yapp_domain::InstallationId::new(),
        owner: owner.clone(),
        connected,
        heard_at: None,
        off: false,
        stop: None,
        computer_label: None,
        places: vec![],
        scopes: vec![],
        channel: None,
        ways: vec![],
        models: vec![],
        usual_model: None,
        quick_model: None,
        deep_model: None,
        computer: None,
    };
    let agents = vec![
        agent("Bos", &bo, true),
        agent("Away", &me, false),
        agent("Atlas", &me, true),
    ];
    let mut readers = vec![me.clone(), bot("Polls")];
    readers.extend(agents.iter().map(|agent| agent.bot.clone()));
    let names = to_ask(readers, agents, me.id);
    let names: Vec<_> = (names.iter())
        .map(|one| one.bot.display_name.as_str())
        .collect();
    assert_eq!(names, ["Atlas", "Away", "Polls", "Bos"]);
}
