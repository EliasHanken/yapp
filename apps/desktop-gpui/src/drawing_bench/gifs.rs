//! What a chat full of GIFs costs, and which parts of the window are drawn for them. Nobody does
//! anything meanwhile.

use std::path::Path;
use std::time::{Duration, Instant};

use image::codecs::gif::GifEncoder;
use image::{Delay, Frame, Rgba, RgbaImage};
use serde_json::json;
use yapp_domain::{AttachmentId, MessageId, UserId};
use yapp_protocol::http::MessageDto;

use super::ball::with_pictures;
use crate::attachments::LocalFile;
use crate::shell::Shell;

/// How long a frame of each stays, in milliseconds: slow ones and smooth ones, as people send
/// them.
const STAYS: [u32; 6] = [100, 100, 100, 70, 50, 40];
/// They come one after the other, as files do.
const COMES: Duration = Duration::from_millis(37);
const LOOKED_AT: Duration = Duration::from_secs(20);

/// `frames` frames that stay for `stays` each.
fn gif(stays: u32, frames: u8) -> Result<Vec<u8>, String> {
    let frame = |nth: u8| {
        let picture = RgbaImage::from_fn(180, 90, |x, y| {
            Rgba([x as u8 ^ (nth * 16), y as u8, nth * 20, 255])
        });
        Frame::from_parts(picture, 0, 0, Delay::from_numer_denom_ms(stays, 1))
    };
    let mut file = Vec::new();
    let written = GifEncoder::new(&mut file).encode_frames((0..frames).map(frame));
    written.map_err(|e| e.to_string())?;
    Ok(file)
}

/// How often the rail, the sidebar and the messages were drawn so far.
fn drawn(shell: &Shell, cx: &gpui::App) -> [usize; 3] {
    let sections = &shell.sections;
    [&sections.rail, &sections.sidebar, &sections.messages].map(|s| s.read(cx).drawn)
}

/// Puts GIFs in the first channel of the store `fixture`, a copy, and prints how much of a
/// processor they take.
pub fn run(fixture: &Path) -> Result<(), String> {
    let said = |e: &dyn std::fmt::Display| e.to_string();
    let (mut chat, client, rt) = super::open(fixture, super::WIDE, with_pictures)?;
    let places = client.workspaces().map_err(|e| said(&e))?;
    let channel = places.iter().flat_map(|w| &w.channels).next();
    let channel = channel.ok_or("a fixture without a channel")?;
    let (id, latest) = (channel.id, channel.latest_seq.get());
    let folder = tempfile::tempdir().map_err(|e| said(&e))?;
    let (mut messages, mut files) = (Vec::new(), Vec::new());
    for (nth, stays) in (1..).zip(STAYS) {
        let (file, path) = (
            AttachmentId::new(),
            folder.path().join(format!("{nth}.gif")),
        );
        std::fs::write(&path, gif(stays, 12)?).map_err(|e| said(&e))?;
        let message = json!({ "id": MessageId::new(), "channel_id": id, "seq": latest + nth,
            "author": { "id": UserId::new(), "username": "ann", "display_name": "Ann" },
            "client_message_id": uuid::Uuid::now_v7(), "body": "",
            "created_at": "2027-01-01T12:00:00Z",
            "attachments": [{ "id": file, "name": format!("{nth}.gif"), "size": 1,
                "content_type": "image/gif", "image": { "width": 180, "height": 90 } }] });
        messages.push(serde_json::from_value::<MessageDto>(message).map_err(|e| said(&e))?);
        files.push((file, path));
    }
    (rt.block_on(client.cache_for_tests().apply_messages(messages))).map_err(|e| said(&e))?;
    chat.frames(1, |_, shell, window, cx| {
        window.activate_window();
        shell.select_channel(id, cx);
        shell.focus_composer(window, cx);
    })?;
    goes_on(&mut chat, Duration::from_secs(2), 60)?;
    let print = |chat: &mut super::Chat, hz: u32| {
        let seen = goes_on(chat, LOOKED_AT, hz)?;
        let seconds = LOOKED_AT.as_secs_f64();
        let pictures = seen.refreshes as f64 / seconds;
        let each = seen.took.as_secs_f64() * 1000.0 / seen.drawn[2].max(1) as f64;
        // Without a window GPUI draws at once, and not once a refresh: so what one drawing takes,
        // as often as a window would.
        let [rail, sidebar, messages] = seen.drawn.map(|n| n as f64 / seconds);
        println!(
            "{hz} Hz: {pictures:.1} pictures a second, {each:.3} ms each, {:.2} % of a core; \
             drawn a second: rail {rail:.1}, sidebar {sidebar:.1}, messages {messages:.1}",
            pictures * each / 10.0
        );
        Ok::<_, String>(())
    };
    println!("without GIFs:");
    print(&mut chat, 240)?;
    for (file, path) in files {
        chat.frames(1, |_, shell, _, cx| {
            shell
                .local_files
                .insert(file, LocalFile::Ready(path.clone()));
            cx.notify();
        })?;
        goes_on(&mut chat, COMES, 1000)?;
    }
    goes_on(&mut chat, Duration::from_secs(2), 60)?;
    println!("{} GIFs, frames of {STAYS:?} ms:", STAYS.len());
    print(&mut chat, 60)?;
    print(&mut chat, 240)?;
    println!("one drawing of the window for:");
    super::print("everything", &chat.frames(600, |_, _, _, cx| cx.notify())?);
    let messages = |_, shell: &mut Shell, _: &mut _, cx: &mut gpui::Context<Shell>| {
        shell.sections.messages.update(cx, |_, cx| cx.notify())
    };
    super::print("the messages", &chat.frames(600, messages)?);
    let over = |_, shell: &mut Shell, _: &mut _, cx: &mut gpui::Context<Shell>| {
        shell.lit_faces.light.update(cx, |_, cx| cx.notify())
    };
    super::print("a small view", &chat.frames(600, over)?);
    Ok(())
}

struct Seen {
    /// Refreshes of the screen that had something new.
    refreshes: usize,
    drawn: [usize; 3],
    /// Of the processor, for all of it.
    took: Duration,
}

/// `time` goes by, a refresh of a screen of `hz` after the other.
fn goes_on(chat: &mut super::Chat, time: Duration, hz: u32) -> Result<Seen, String> {
    let window = chat.window;
    let drawn = |chat: &mut super::Chat| {
        let read = |shell: &mut Shell, _: &mut _, cx: &mut gpui::Context<Shell>| drawn(shell, cx);
        window.update(&mut chat.cx, read).map_err(|e| e.to_string())
    };
    let begins = drawn(chat)?;
    let (mut before, mut refreshes, mut took) = (begins, 0, Duration::ZERO);
    let refresh = Duration::from_secs(1) / hz;
    for _ in 0..time.as_nanos() / refresh.as_nanos() {
        let from = Instant::now();
        chat.cx.advance_clock(refresh);
        let next = |_: &mut Shell, window: &mut gpui::Window, cx: &mut gpui::Context<Shell>| {
            window.simulate_next_frame(cx)
        };
        (window.update(&mut chat.cx, next)).map_err(|e| e.to_string())?;
        chat.cx.run_until_parked();
        let now = drawn(chat)?;
        if now != before {
            took += from.elapsed();
            refreshes += 1;
        }
        before = now;
    }
    let drawn = [0, 1, 2].map(|part| before[part] - begins[part]);
    Ok(Seen {
        refreshes,
        drawn,
        took,
    })
}
