//! What the tone changes on screen: the message box's buttons, whether a GIF plays, a
//! poll's end, and choosing one.

use std::time::{Duration, Instant};

use gpui::TestAppContext;
use image::codecs::gif::GifEncoder;
use image::{Delay, Frame, Rgba, RgbaImage};
use yapp_domain::{
    ChannelId, Level, PollChoice, PollOptionId, Role as WorkspaceRole, Switch, Tone, WorkspaceId,
};
use yapp_protocol::http::{MessageDto, WorkspaceDto};
use yapp_protocol::polls::{PollDto, PollOptionDto};
use yapp_protocol::roles::StandingDto;

use super::*;
use crate::a11y_tree;
use crate::attachments::LocalFile;
use crate::gallery::testing::image;
use crate::shell_fixture::{Opened, message, open, person, workspace};

fn in_a_channel(
    cx: &mut TestAppContext,
    say: impl FnOnce(ChannelId) -> MessageDto,
) -> (Opened<'_>, WorkspaceId) {
    let home = workspace("Home", WorkspaceRole::Member, &["general"]);
    let (ws, said) = (home.id, say(home.channels[0].id));
    let mut o = open(cx, vec![home], vec![said]);
    o.cx.update(|_, cx| cx.set_reduce_motion(false));
    o.shell(|s, _, _| s.window_active = true);
    (o, ws)
}

fn set(o: &mut Opened<'_>, ws: WorkspaceId, tone: Tone) {
    o.shell(|s, _, cx| {
        s.client.pretend_tone(ws, tone);
        cx.notify();
    });
}

fn shows(o: &mut Opened<'_>, role: &str, label: &str) -> bool {
    a11y_tree::tree(o.cx).has(role, label)
}

/// Two frames, each a tenth of a second.
fn a_gif() -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut bytes);
        for shade in [0, 255] {
            let picture = RgbaImage::from_pixel(4, 3, Rgba([shade, 90, 90, 255]));
            let delay = Delay::from_numer_denom_ms(100, 1);
            let frame = Frame::from_parts(picture, 0, 0, delay);
            encoder.encode_frame(frame).expect("a frame");
        }
    }
    bytes
}

#[gpui::test]
fn gifs_and_stickers_are_within_reach_only_in_play(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let (mut o, ws) = in_a_channel(cx, |ch| message(ch, 1, &mira, "hello"));
    for (tone, reach) in [
        (Tone::Mixed, false),
        (Tone::Play, true),
        (Tone::Focus, false),
    ] {
        set(&mut o, ws, tone);
        for button in ["GIF", "Sticker"] {
            assert_eq!(shows(&mut o, "Button", button), reach, "{button}, {tone:?}");
        }
    }
    // Your own choice goes before the workspace's.
    set(&mut o, ws, Tone::Play);
    let client = o.shell(|s, _, _| s.client.clone());
    (o.rt.block_on(client.set_own_tone(Some(Tone::Focus)))).expect("kept");
    o.shell(|_, _, cx| cx.notify());
    assert!(!shows(&mut o, "Button", "GIF"));
}

#[gpui::test]
fn in_focus_a_gif_waits_for_play(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let mut cat = image("cat.gif");
    cat.content_type = "image/gif".into();
    let said = cat.clone();
    let (mut o, ws) = in_a_channel(cx, |ch| MessageDto {
        attachments: vec![said],
        ..message(ch, 1, &mira, "look")
    });
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("cat.gif");
    std::fs::write(&path, a_gif()).expect("written");
    set(&mut o, ws, Tone::Focus);
    o.shell(|s, _, cx| {
        s.local_files.insert(cat.id, LocalFile::Ready(path));
        cx.notify();
    });
    // Once to read it, once knowing that it moves.
    for _ in 0..3 {
        o.shell(|_, _, cx| cx.notify());
    }
    assert!(shows(&mut o, "Button", "Open cat.gif"));
    assert!(shows(&mut o, "Button", "Play cat.gif"));
    o.tab_to("Play cat.gif");
    o.press("enter");
    assert!(!shows(&mut o, "Button", "Play cat.gif"), "it's playing");
    let opened = o.shell(|s, _, _| s.image_viewer.is_some());
    assert!(!opened, "pressing Play isn't opening it");

    set(&mut o, ws, Tone::Play);
    assert!(!shows(&mut o, "Button", "Play cat.gif"));
}

/// Asked for less motion, YAPP starts nothing by itself, but you can still see the GIF
/// someone sent: it waits for Play, whatever the tone.
#[gpui::test]
fn with_less_motion_a_gif_waits_for_play_in_every_tone(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let mut cat = image("cat.gif");
    cat.content_type = "image/gif".into();
    let said = cat.clone();
    let (mut o, ws) = in_a_channel(cx, |ch| MessageDto {
        attachments: vec![said],
        ..message(ch, 1, &mira, "look")
    });
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("cat.gif");
    std::fs::write(&path, a_gif()).expect("written");
    o.cx.update(|_, cx| cx.set_reduce_motion(true));
    o.shell(|s, _, cx| {
        s.local_files.insert(cat.id, LocalFile::Ready(path.clone()));
        cx.notify();
    });
    for tone in [Tone::Mixed, Tone::Play, Tone::Focus] {
        set(&mut o, ws, tone);
        for _ in 0..3 {
            o.shell(|_, _, cx| cx.notify());
        }
        assert!(shows(&mut o, "Button", "Play cat.gif"), "{tone:?}");
    }
    let second_frame_drawn = |o: &mut Opened<'_>| {
        let file = gpui::Resource::Path(path.clone().into());
        o.shell(|_, window, cx| {
            let read = cx.fetch_asset::<gpui::ImgResourceLoader>(&file);
            let gif = read.expect("read").expect("a picture");
            window.has_image_frame_atlas_entry(gif.id, 1)
        })
    };
    assert!(!second_frame_drawn(&mut o), "it's at rest");
    o.tab_to("Play cat.gif");
    o.press("enter");
    assert!(!shows(&mut o, "Button", "Play cat.gif"), "it's playing");
    // It plays for three seconds, a tenth of a second a frame.
    let until = Instant::now() + Duration::from_secs(2);
    while !second_frame_drawn(&mut o) {
        assert!(Instant::now() < until, "it moves");
        o.shell(|_, _, cx| cx.notify());
    }
}

fn poll(votes: [u32; 3]) -> PollDto {
    let option = |(text, votes): (&str, u32)| PollOptionDto {
        id: PollOptionId::new(),
        text: text.into(),
        votes,
    };
    PollDto {
        options: ["Pizza", "Sushi", "Soup"]
            .into_iter()
            .zip(votes)
            .map(option)
            .collect(),
        choice: PollChoice::One,
        ends_at: None,
        closed: true,
        voters: votes.iter().sum(),
        mine: None,
    }
}

#[test]
fn a_poll_nobody_voted_in_has_no_winner() {
    assert_eq!(winners(&poll([0, 0, 0])), []);
    assert_eq!(cheer(&poll([0, 0, 0])), None);
    assert_eq!(winners(&poll([2, 2, 1])).len(), 2);
    assert_eq!(cheer(&poll([2, 2, 1])).as_deref(), Some("🤝 It's a tie!"));
}

#[gpui::test]
fn the_end_of_a_poll_is_plain_marked_or_cheered(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let (mut o, ws) = in_a_channel(cx, |ch| MessageDto {
        poll: Some(poll([1, 3, 0])),
        event: None,
        ..message(ch, 1, &mira, "Dinner?")
    });
    let option = |votes: &str| format!("Sushi, 3 votes, 75 percent{votes}");
    for (tone, marked, cheered) in [
        (Tone::Focus, false, false),
        (Tone::Mixed, true, false),
        (Tone::Play, true, true),
    ] {
        set(&mut o, ws, tone);
        assert_eq!(
            shows(&mut o, "RadioButton", &option(", most votes")),
            marked
        );
        assert_eq!(shows(&mut o, "RadioButton", &option("")), !marked);
        assert_eq!(shows(&mut o, "Note", "🎉 Sushi wins!"), cheered, "{tone:?}");
    }
}

/// Whoever has "Manage the workspace" chooses its tone, by whichever role.
#[gpui::test]
fn the_tone_is_offered_to_those_who_manage_the_workspace(cx: &mut TestAppContext) {
    for (level, switch, offered) in [
        (Level::Staff, Switch::ManageWorkspace, true),
        (Level::Staff, Switch::ManageChannels, false),
        (Level::Member, Switch::MovePeople, false),
    ] {
        let home = WorkspaceDto {
            standing: Some(StandingDto {
                level,
                switches: vec![switch],
                roles: Vec::new(),
            }),
            ..workspace("Home", WorkspaceRole::Member, &["general"])
        };
        let ws = home.id;
        let mut o = open(cx, vec![home], vec![]);
        set(&mut o, ws, Tone::Play);
        o.shell(|s, window, cx| s.open_run(0, crate::running::RunPage::Welcome, window, cx));
        assert_eq!(shows(&mut o, "RadioGroup", "Tone"), offered, "{switch:?}");
    }
}
