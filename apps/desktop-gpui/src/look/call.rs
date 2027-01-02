//! A made-up call to look at: nobody is in it and nothing is sent. The people in it are
//! made up too, with names of their own, so a tile looks as it does with someone in it.

use std::sync::Arc;
use std::time::Duration;

use time::OffsetDateTime;
use yapp_client_core::ClientEvent;
use yapp_client_core::ask::{AskStep, Asking};
use yapp_client_core::call::{
    AsideWay, AudioDevice, AudioDeviceId, AudioDeviceLists, CallState, CallStats, DeviceConnection,
    OnlySound, PersonStats, Picture, PlaysOn, ProgramSound, Reception, ScreenShare, ShareFrame,
    ShareId, ShareSoundState, ShareStarted, ShareTarget, SoundOf, Speaker, TalkingAside, Unheard,
    YourCamera, YourTerminal,
};
use yapp_client_core::speech::Words;
use yapp_client_core::speech::made_up::MadeUpSpeech;
use yapp_domain::{ChannelId, ReactionEmoji, UserId};
use yapp_protocol::aside::AsideDto;
use yapp_protocol::company::{OnlySoundDto, VoiceCompanyDto, WatchedShareDto};
use yapp_protocol::http::{UserDto, VoiceStateDto};
use yapp_protocol::ping::VoicePingDto;
use yapp_protocol::share::{ShareDto, ShareKind, ShareSlot};
use yapp_protocol::thrown::{ReactionThrownDto, Spot, ThrownAt};
use yapp_terminal::wire::{Row, Run, Update};

use super::hands::Hands;
use super::steps::MadeUpCall;
use crate::ask::{Owner, ToAsk};
use crate::pop_out::Target;
use crate::root::Root;
use crate::shell::Shell;

/// Whoever is in it beside you, in this order; more than these are numbered.
const NAMES: [&str; 24] = [
    "Ada", "Bo", "Mira", "Jon", "Tamsin", "Ines", "Kofi", "Pavel", "Rosa", "Silas", "Wren", "Lumi",
    "Bram", "Edda", "Noor", "Teo", "Uma", "Viggo", "Yara", "Zeno", "Hana", "Odin", "Pia", "Rune",
];

/// Microphones and speakers nobody has.
fn devices() -> AudioDeviceLists {
    let list = |names: [&str; 2]| {
        let device = |(i, name): (usize, &str)| AudioDevice {
            id: AudioDeviceId::new(name),
            name: name.into(),
            is_default: i == 0,
            connection: DeviceConnection::Other,
            plays_on: PlaysOn::NotKnown,
        };
        names.into_iter().enumerate().map(device).collect()
    };
    AudioDeviceLists {
        inputs: list(["Desk microphone", "Headset"]),
        outputs: list(["Headphones", "Speakers"]),
    }
}

/// A camera's picture, in pixels.
const PICTURE: (u32, u32) = (640, 360);
/// And your screen's.
const SCREEN: (u32, u32) = (1440, 900);
/// How long you've been in it.
const LASTED: Duration = Duration::from_secs(24 * 60 + 10);

/// Puts you in `call` in the open channel, with the others known by name.
pub(super) fn make_up(hands: &mut Hands<Root>, call: MadeUpCall) -> Result<(), String> {
    let others: Vec<UserDto> = (1..call.people).map(other).collect();
    let last = others.last().map(|person| person.id);
    let first = others.first().map(|person| person.id);
    let chosen: Vec<UserId> = others.iter().take(2).map(|person| person.id).collect();
    let all: Vec<UserId> = others.iter().map(|person| person.id).collect();
    let others_speak = all.clone();
    let watching: Vec<UserId> = others.iter().map(|person| person.id).collect();
    // Whom the last one talks aside to: the one before, or you.
    let aside = call.aside.then(|| {
        let before = others.iter().rev().nth(1).map(|person| person.id);
        (last, before)
    });
    let atlas = UserDto {
        username: "atlas".into(),
        display_name: "Atlas".into(),
        bot: true,
        ..other(1)
    };
    let agent = atlas.id;
    let chosen_too = chosen.clone();
    let heard_by = chosen.clone();
    let mut people: Vec<UserDto> = others.iter().cloned().chain([atlas.clone()]).collect();
    let music = UserDto {
        display_name: "Music".into(),
        username: "music-bot".into(),
        bot: true,
        ..other(1)
    };
    let bot = call.bot_plays.then_some(music.id);
    people.extend(bot.map(|_| music));
    in_shell(hands, move |shell, _| {
        let known = shell.client.clone();
        drop(
            shell
                .rt
                .spawn(async move { known.pretend_people(people).await }),
        );
        Some(())
    })?;
    // Their names are kept by the time their tiles are drawn.
    let known = hands.wait_for(|hands| {
        let knows = |shell: &mut Shell, _: &mut gpui::Context<Shell>| {
            bot.or(last)
                .is_none_or(|last| shell.client.known_user(last).is_some())
                .then_some(())
        };
        in_shell(hands, knows).ok()
    });
    known.ok_or("the made-up people were never kept")?;
    in_shell(hands, move |shell, cx| {
        let channel = shell.channel?;
        let me = shell.client.user_id();
        let in_it = std::iter::once(me).chain(others.iter().map(|person| person.id));
        let seats: Vec<VoiceStateDto> = in_it
            .enumerate()
            .map(|(nth, user)| VoiceStateDto {
                user_id: user,
                channel_id: channel,
                self_mute: nth % 5 == 2,
                self_deaf: false,
                sharing: (call.theirs && nth == 1).then_some(ShareDto {
                    kind: Some(ShareKind::Screen),
                    since: OffsetDateTime::UNIX_EPOCH,
                    sound: true,
                }),
                camera: call.cameras && nth % 2 == 1,
                muted_by_staff: false,
                aside: (aside.filter(|(who, _)| *who == Some(user))).map(|(_, to)| AsideDto {
                    to: [to.unwrap_or(me)].into_iter().collect(),
                    talking: true,
                }),
                terminal: None,
                second_share: (call.theirs && call.second && nth == 1).then_some(ShareDto {
                    kind: Some(ShareKind::Window),
                    since: OffsetDateTime::UNIX_EPOCH,
                    sound: false,
                }),
                asking: (call.agent && nth == 1).then_some(agent),
            })
            .collect();
        let with_camera: Vec<UserId> = (seats.iter().filter(|seat| seat.camera))
            .map(|seat| seat.user_id)
            .collect();
        shell
            .client
            .pretend_in_call(channel, seats, YourCamera::Off);
        shell.stage_folded = call.folded.then_some(channel);
        if call.share {
            // As a system that can leave YAPP out would have it.
            let hides = shell.client.hides_app_in_shares() && !call.seen;
            let started = ShareStarted {
                shows_this_app: !hides,
                leaves_app_out: hides,
                sound: Some(SoundOf::Computer),
                ..ShareStarted::default()
            };
            // As if picked in the app's own picker, which marks the same (`TestScreens`).
            let screen = ShareTarget::Screen(1);
            shell
                .your_share
                .picked(screen, Some("Test display 1".to_owned()));
            (shell.client).pretend_sharing(screen, started);
            if call.sound {
                (shell.client).pretend_share_sound_is(ShareSoundState::On);
            }
            shell.client.pretend_server_lets_two_share(true);
            shell.your_share_changed();
        }
        let second = match (call.share && call.second, call.picking) {
            (true, false) => {
                let window = ShareTarget::Window(3);
                (shell.your_second_share).picked(window, Some("Test window".to_owned()));
                ScreenShare::On(window)
            }
            (true, true) => ScreenShare::Starting(ShareTarget::SystemPicker),
            (false, _) => ScreenShare::Off,
        };
        (shell.client).pretend_share_in(ShareSlot::Second, second, ShareStarted::default());
        if !call.yours_plays {
            shell.client.pretend_only_sound(OnlySound::Off);
        }
        if call.theirs && !call.share {
            shell.client.pretend_share(ScreenShare::Off);
        }
        if call.stopping {
            shell.client.pretend_share(ScreenShare::Stopping);
        }
        if call.terminal {
            let watchers = chosen_too;
            (shell.client).pretend_your_terminal(YourTerminal::On { watchers });
            shell.client.pretend_your_screen(terminal());
            shell.your_terminal_changed();
            shell.terminal_screen_came(me, cx);
        }
        cx.notify();
        Some(with_camera)
    })
    // Once their tiles are there and have said how big they are, which waits until that
    // size has rested: the app's own call, which isn't in this one, takes the cameras for
    // unwanted when it hears that.
    .and_then(|with_camera| {
        hands.live(2 * super::SETTLE);
        in_shell(hands, move |shell, cx| {
            let client = shell.client.clone();
            cameras_come(shell, &with_camera, cx);
            if call.share {
                let me = client.user_id();
                client.pretend_share_frame(me, desktop());
                shell.share_frame_came(me.into(), cx);
                if call.second && !call.picking {
                    let second = ShareId::new(me, ShareSlot::Second);
                    client.pretend_share_frame(second, notes());
                    shell.share_frame_came(second, cx);
                }
            }
            cx.notify();
            Some(with_camera)
        })
    })
    .and_then(|with_camera| {
        if !(call.plays || call.bot_plays || call.yours_plays) {
            return Ok(());
        }
        in_shell(hands, move |shell, cx| {
            pretend_sounds(shell, call, (&heard_by, bot), cx)
        })?;
        // The app's own call hears of that, and takes them for unwanted once more.
        hands.live(2 * super::SETTLE);
        in_shell(hands, move |shell, cx| {
            cameras_come(shell, &with_camera, cx);
            Some(())
        })
    })?;
    if call.plays || call.yours_plays {
        // Who watches came with that.
    } else if call.watched {
        in_shell(hands, move |shell, cx| {
            let me = shell.client.user_id();
            let user_id = first.filter(|_| call.theirs).unwrap_or(me);
            let watchers = watching.into_iter().filter(|user| *user != user_id);
            let shares = vec![WatchedShareDto {
                user_id,
                watchers: watchers.take(2).collect(),
                up_to: None,
            }];
            let channel = shell.channel?;
            // Who watches is only known once the server spoke of the seats, yours too.
            let seats = shell.client.voice_in(channel);
            shell.client.pretend_in_voice(channel, seats);
            shell.client.pretend_server_says_who_watches(true);
            shell.client.pretend_company(VoiceCompanyDto {
                shares,
                ..VoiceCompanyDto::none(channel)
            });
            cx.notify();
            Some(())
        })?;
    }
    in_shell(hands, move |shell, cx| {
        let yours = call.chip.then_some(TalkingAside {
            to: chosen,
            held: call.held,
            way: match call.held {
                true => AsideWay::Open,
                false => AsideWay::Ready,
            },
            refused: None,
        });
        shell.client.pretend_server_has_asides(true);
        shell.client.pretend_talking_aside(yours);
        let soon = call.alone.then(|| Duration::from_secs(25));
        shell.client.pretend_leaving_alone(soon);
        if call.agent {
            pretend_asking(shell, atlas, call);
        }
        cx.notify();
        Some(())
    })?;
    if let Some(user) = first.filter(|_| call.out) {
        in_shell(hands, move |shell, cx| {
            shell.pretend_popped_out(Target::Person(user), cx);
            Some(())
        })?;
    }
    if call.devices {
        // Again after the app's own call, which finds none in its first seconds.
        for _ in 0..4 {
            in_shell(hands, |shell, cx| {
                let (user, level) = (shell.client.user_id(), 0.55);
                shell.client.pretend_call_state(CallState::Connected);
                shell.client.pretend_audio_devices(devices());
                (shell.client).pretend_speakers(vec![Speaker { user, level }]);
                cx.notify();
                Some(())
            })?;
            hands.live(Duration::from_secs(1));
        }
    }
    if call.weak {
        // A tile says so once it has been so for a while; and the app's own call, which has
        // nobody to connect to, says in the first seconds that this one isn't connected.
        for _ in 0..7 {
            in_shell(hands, |shell, cx| {
                pretend_weak(shell, shell.channel?, aside.and_then(|(who, _)| who));
                cx.notify();
                Some(())
            })?;
            hands.live(Duration::from_secs(1));
        }
    }
    in_shell(hands, move |shell, cx| {
        if let Some(sharer) = first.filter(|_| call.watching) {
            shell.client.watch_share(sharer);
            shell.client.pretend_share_frame(sharer, desktop());
            shell.share_frame_came(sharer.into(), cx);
            shell.share_made_smaller = call.smaller.then(|| sharer.into());
            if call.second {
                let second = ShareId::new(sharer, ShareSlot::Second);
                shell.client.watch_share(second);
                shell.client.pretend_share_frame(second, notes());
                shell.share_frame_came(second, cx);
            }
        }
        let third = others_speak.get(2).or(others_speak.first());
        let speaks = [
            third.filter(|_| call.speaks).copied(),
            others_speak.last().filter(|_| call.last_speaks).copied(),
            (call.you_speak || call.devices).then(|| shell.client.user_id()),
        ];
        let speaks = speaks.into_iter().flatten();
        let speaks = speaks.map(|user| Speaker { user, level: 0.6 });
        shell.client.pretend_speakers(speaks.collect());
        shell.speaking_changed(cx);
        shell.pretend_in_call_since(LASTED, cx);
        cx.notify();
        Some(())
    })?;
    in_shell(hands, move |shell, cx| {
        shell.client.pretend_server_has_thrown_reactions(true);
        shell.client.pretend_server_has_camera(true);
        cx.notify();
        Some(())
    })?;
    if call.thrown {
        in_shell(hands, move |shell, cx| {
            throw_some(shell, shell.channel?, call, &all, cx);
            Some(())
        })?;
    }
    Ok(())
}

/// A picture of each share of others that you watch, and of each camera of theirs, on its
/// tile or in its own window.
pub(super) fn pictures_come(shell: &mut Shell, cx: &mut gpui::Context<Shell>) {
    let client = shell.client.clone();
    let me = client.user_id();
    for share in client.watched_shares() {
        if share.user == me {
            continue;
        }
        let picture = match share.slot.is_second() {
            true => notes(),
            false => desktop(),
        };
        client.pretend_share_frame(share, picture);
        shell.on_event(Some(ClientEvent::ShareFrame { share }), cx);
    }
    let seats = client.voice_here().map(|room| client.voice_in(room));
    let seats = seats.into_iter().flatten();
    let on = seats.filter(|seat| seat.camera && seat.user_id != me);
    let on: Vec<UserId> = on.map(|seat| seat.user_id).collect();
    client.pretend_cameras_received(on.iter().copied());
    for (nth, user_id) in on.into_iter().enumerate() {
        client.pretend_camera_frame(user_id, picture(nth));
        shell.on_event(Some(ClientEvent::CameraFrame { user_id }), cx);
    }
}

/// Two of `others` throw a reaction at the first one's tile and at your share or theirs, and
/// one at yours: from the last on, so that who throws isn't whom it lands on.
fn throw_some(
    shell: &mut Shell,
    channel_id: ChannelId,
    call: MadeUpCall,
    others: &[UserId],
    cx: &mut gpui::Context<Shell>,
) {
    let me = shell.client.user_id();
    let first = others.first().copied().unwrap_or(me);
    let mut on = vec![
        (first, ThrownAt::Person, (2_500, 3_500), "🎉"),
        (first, ThrownAt::Person, (7_500, 6_000), "😂"),
        (me, ThrownAt::Person, (5_000, 5_000), "👍"),
    ];
    if call.share || call.theirs {
        let whose = if call.share { me } else { first };
        on.push((whose, ThrownAt::Screen, (7_200, 3_000), "👀"));
        on.push((whose, ThrownAt::Screen, (2_000, 7_500), "🔥"));
        if call.second {
            on.push((whose, ThrownAt::SecondScreen, (5_000, 5_000), "👏"));
        }
    }
    for (by, (user_id, at, (x, y), emoji)) in others.iter().rev().cycle().zip(on) {
        let Ok(emoji) = ReactionEmoji::parse(emoji) else {
            continue;
        };
        let thrown = ReactionThrownDto {
            channel_id,
            by: *by,
            user_id,
            at,
            spot: Spot { x, y },
            emoji,
        };
        shell.reaction_came(thrown, cx);
    }
}

/// The cameras of `users` are received, and each has sent a picture.
fn cameras_come(shell: &mut Shell, users: &[UserId], cx: &mut gpui::Context<Shell>) {
    let client = shell.client.clone();
    client.pretend_cameras_received(users.iter().copied());
    for (nth, user) in users.iter().enumerate() {
        client.pretend_camera_frame(*user, picture(nth));
        shell.camera_frame_came(*user, cx);
    }
    cx.notify();
}

/// The first of `others` shares only the sound of a made-up program, which the second hears;
/// or you do, for both. A `bot` plays beside them.
fn pretend_sounds(
    shell: &mut Shell,
    call: MadeUpCall,
    (others, bot): (&[UserId], Option<UserId>),
    cx: &mut gpui::Context<Shell>,
) -> Option<()> {
    let me = shell.client.user_id();
    let sound = |user_id, from: &str, listeners| OnlySoundDto {
        user_id,
        from: Some(from.to_owned()),
        since: OffsetDateTime::UNIX_EPOCH,
        listeners,
        bot: false,
    };
    let mut sounds = Vec::new();
    if let [first, rest @ ..] = others
        && call.plays
    {
        sounds.push(sound(*first, "Test player", rest.to_vec()));
    }
    sounds.extend(bot.map(|bot| OnlySoundDto {
        bot: true,
        ..sound(bot, "Night Drive", others.iter().take(1).copied().collect())
    }));
    shell.client.pretend_only_sound(OnlySound::Off);
    if call.yours_plays {
        sounds.push(sound(me, "Test browser", others.to_vec()));
        shell.client.pretend_only_sound(OnlySound::On {
            of: ProgramSound::new(2, "Test browser"),
            silenced: false,
            unheard: call.unheard.then_some(Unheard::NothingComes),
        });
    }
    let channel = shell.channel?;
    // Who shares is only known once the server spoke of the seats, yours too.
    let seats = shell.client.voice_in(channel);
    shell.client.pretend_in_voice(channel, seats);
    shell.client.pretend_server_says_who_watches(true);
    shell.client.pretend_company(VoiceCompanyDto {
        sounds,
        ..VoiceCompanyDto::none(channel)
    });
    shell.your_sound_changed();
    shell.hearing_changed(cx);
    cx.notify();
    Some(())
}

/// Of those with you in `channel`, some have a weak connection and some a poor one, and the
/// fourth has lost it; but not `but`.
fn pretend_weak(shell: &Shell, channel: ChannelId, but: Option<UserId>) {
    let client = &shell.client;
    let me = client.user_id();
    let others = client
        .voice_in(channel)
        .into_iter()
        .map(|seat| seat.user_id);
    let others: Vec<UserId> = others
        .filter(|user| *user != me && Some(*user) != but)
        .collect();
    // The round trip of each, in milliseconds.
    let pings = others.iter().zip([60, 400, 1000].into_iter().cycle());
    let pings = pings.map(|(user, rtt_ms)| VoicePingDto {
        user_id: *user,
        rtt_ms,
    });
    client.pretend_call_state(CallState::Connected);
    client.pretend_server_has_voice_pings(true);
    client.pretend_voice_pings(channel, pings.collect());
    let lost = others.get(3).copied();
    let heard = |user: &UserId| PersonStats {
        user: *user,
        cut_off: Some(*user) == lost,
        missed: false,
        reception: Reception {
            jitter_buffer: Some(Duration::from_millis(20)),
            ..Reception::default()
        },
    };
    client.pretend_call_sample(CallStats {
        round_trip: Some(Duration::from_millis(12)),
        people: others.iter().map(heard).collect(),
        ..CallStats::default()
    });
}

/// You leave the call, which was long enough to be asked about.
pub(super) fn over(hands: &mut Hands<Root>) -> Result<(), String> {
    in_shell(hands, |shell, cx| {
        shell.client.voice_here()?;
        // The app was never told of the made-up call.
        shell.on_event(Some(ClientEvent::VoiceChanged), cx);
        shell.call_question.was_a_real_call();
        shell.last_call.leaving();
        shell.client.pretend_left_call();
        shell.on_event(Some(ClientEvent::VoiceChanged), cx);
        cx.notify();
        Some(())
    })
}

/// A made-up call is still up: the app's own, which looks for a voice service now and then,
/// says there's none.
pub(super) fn keep_up(hands: &mut Hands<Root>) {
    let up = in_shell(hands, |shell, cx| {
        let lost = shell.client.call_state() == CallState::Unavailable;
        // Not after `call-over`: you left that one.
        let lost = lost && shell.client.voice_here().is_some();
        lost.then(|| {
            shell.client.pretend_call_state(CallState::Connected);
            cx.notify();
        })
    });
    // Without a chat, or with nothing lost, there's nothing to draw again.
    if up.is_ok() {
        hands.live(super::SETTLE);
    }
}

/// Does `change` to the chat, which must be there and say yes.
fn in_shell<T>(
    hands: &mut Hands<Root>,
    change: impl FnOnce(&mut Shell, &mut gpui::Context<Shell>) -> Option<T>,
) -> Result<T, String> {
    let done = hands.update(|root, _, cx| {
        let shell = root.chat()?.clone();
        shell.update(cx, change)
    })?;
    done.ok_or_else(|| "a call needs the chat, with a voice room or a conversation open".into())
}

fn other(nth: usize) -> UserDto {
    let name = match NAMES.get(nth - 1) {
        Some(name) => (*name).to_owned(),
        None => format!("Guest {nth}"),
    };
    UserDto {
        id: UserId::new(),
        username: name.to_lowercase().replace(' ', "-"),
        display_name: name,
        avatar: None,
        bot: false,
    }
}

/// Atlas, your agent, reads the call's chat; and you ask it, or did, as `call` says.
fn pretend_asking(shell: &mut Shell, atlas: UserDto, call: MadeUpCall) {
    let (to, channel) = (atlas.id, shell.client.voice_here());
    let whom = ToAsk {
        bot: atlas,
        of: Some(Owner::You),
        there: true,
    };
    let speech =
        MadeUpSpeech::saying("add the boat to the harbour and make the water a bit calmer");
    shell.client.pretend_speech(speech, &shell.rt);
    shell.pretend_to_ask(vec![whom]);
    shell.client.pretend_hold_ask(call.silent);
    let step = match (call.asking, call.asked) {
        (true, _) => AskStep::Listening,
        (false, true) => AskStep::Waiting,
        (false, false) => return,
    };
    let words = match call.asking {
        true => "Add the boat to the harbour and make",
        false => "Add the boat to the harbour and make the water a bit calmer.",
    };
    shell.client.pretend_asking(channel.map(|channel| Asking {
        to,
        channel,
        step,
        words: Words::new(words),
    }));
}

/// What your terminal shows.
fn terminal() -> Vec<Vec<u8>> {
    let lines = [
        "$ cargo test",
        "   Compiling lantern v0.3.0",
        "    Finished in 4.21s",
        "",
        "running 3 tests",
        "test a_lamp_lights ... ok",
        "test two_lamps_meet ... ok",
        "test the_wind_blows_one_out ... ok",
        "",
        "test result: ok. 3 passed; 0 failed",
        "$",
    ];
    let row = |text: &str| Row {
        runs: vec![Run {
            text: text.to_owned(),
            look: Default::default(),
        }],
        wraps: false,
    };
    let screen = Update::Screen {
        epoch: 1,
        n: 1,
        part: [1, 1],
        size: [64, 16],
        cursor: Some([lines.len() as u16 - 1, 2]),
        lines: (0..)
            .zip(lines)
            .filter(|(_, text)| !text.is_empty())
            .map(|(nth, text)| (nth, row(text)))
            .collect(),
        past: Vec::new(),
    };
    screen.packets()
}

/// A window with lines of text, for a second share that isn't taken for the first.
fn notes() -> ShareFrame {
    let (width, height) = SCREEN;
    let mut bytes = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height {
        for column in 0..width {
            let (x, y) = (column as f32 / width as f32, row as f32 / height as f32);
            let (line, within) = ((y * 16.0) as u32, (y * 16.0).fract());
            let long = 0.45 + 0.4 * ((line * 7 % 5) as f32 / 5.0);
            let written = line > 1 && line % 5 != 4 && (0.35..0.6).contains(&within);
            let (red, green, blue) = match () {
                () if y < 0.07 => (214, 208, 196),
                () if written && (0.08..long).contains(&x) => (92, 88, 82),
                () => (246, 242, 233),
            };
            bytes.extend([blue, green, red, 255]);
        }
    }
    ShareFrame {
        width,
        height,
        picture: Picture::Bgra(Arc::new(bytes)),
    }
}

/// What your screen shows: hills at dusk, and a window on them.
fn desktop() -> ShareFrame {
    let (width, height) = SCREEN;
    let (wide, high) = (width as f32, height as f32);
    let mut bytes = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height {
        for column in 0..width {
            let (x, y) = (column as f32 / wide, row as f32 / high);
            let hill = |at: f32, tall: f32, waves: f32| at + tall * (x * waves + at * 9.0).sin();
            let window = (0.52..0.93).contains(&x) && (0.16..0.66).contains(&y);
            let (red, green, blue) = match () {
                () if window && y < 0.21 => (58.0, 62.0, 78.0),
                () if window => (32.0, 35.0, 46.0),
                () if y > hill(0.82, 0.05, 7.0) => (28.0, 52.0, 58.0),
                () if y > hill(0.66, 0.07, 5.0) => (52.0, 84.0, 92.0),
                () => (92.0 + 150.0 * y, 104.0 + 60.0 * y, 168.0 - 40.0 * y),
            };
            bytes.extend([blue as u8, green as u8, red as u8, 255]);
        }
    }
    ShareFrame {
        width,
        height,
        picture: Picture::Bgra(Arc::new(bytes)),
    }
}

/// Whether a camera's picture shows somebody at `(x, y)`, each from 0 to 1: their head as
/// high as people sit before a computer, and their shoulders.
fn somebody_at(x: f32, y: f32) -> bool {
    // As wide as it's high, in a picture of 16 to 9.
    let round = |middle: (f32, f32), wide: f32, high: f32| {
        let (dx, dy) = ((x - middle.0) * 16.0 / 9.0 / wide, (y - middle.1) / high);
        dx * dx + dy * dy <= 1.0
    };
    round((0.5, 0.43), 0.2, 0.26) || round((0.5, 1.12), 0.5, 0.38)
}

/// What the `nth` camera shows: somebody drawn in one colour before a wall in the same,
/// lighter towards the top, each its own.
fn picture(nth: usize) -> ShareFrame {
    let (width, height) = PICTURE;
    let tint = [
        (96, 140, 190),
        (150, 120, 170),
        (110, 160, 130),
        (180, 140, 100),
    ][nth % 4];
    let mut bytes = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height {
        let light = 1.15 - 0.5 * row as f32 / height as f32;
        for column in 0..width {
            let (x, y) = (column as f32 / width as f32, row as f32 / height as f32);
            let light = if somebody_at(x, y) { 0.5 } else { light };
            let shade = |part: u8| (f32::from(part) * light).min(255.0) as u8;
            bytes.extend([shade(tint.2), shade(tint.1), shade(tint.0), 255]);
        }
    }
    ShareFrame {
        width,
        height,
        picture: Picture::Bgra(Arc::new(bytes)),
    }
}
