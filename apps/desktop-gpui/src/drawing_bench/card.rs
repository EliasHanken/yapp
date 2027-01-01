//! What lies in the chat grows into a page beside it and goes back, as pictures, and what each
//! frame of that costs.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Bounds, Context, IntoElement as _, ParentElement as _, Styled as _, Window, div, point, px,
    size,
};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use yapp_client_core::Appearance;
use yapp_client_core::cache::Cache;
use yapp_client_core::panels::PanelKey;
use yapp_domain::{AttachmentId, ChannelId, DocId, DocPictureId, MessageId, UserId, WorkspaceId};
use yapp_protocol::http::{AttachmentDto, MessageDto, WorkspaceDto};
use yapp_protocol::panels::{PanelDto, RowTone};

use super::ball::{save, with_pictures};
use super::{Chat, WIDE, print};
use crate::appearance::choose;
use crate::attachments::LocalFile;
use crate::beside_chat::{Card, Face, Pictured};
use crate::composer::ComposeTarget;
use crate::shell::Shell;
use crate::theme::Theme;

const RESULT_DOC: DocId = DocId::from_uuid(uuid::Uuid::from_u128(9));
const RESULT_ROW: i64 = 9;
const RESULT: Card = Card::Doc(RESULT_DOC, RESULT_ROW);
const DOC_PICTURE: DocPictureId = DocPictureId::from_uuid(uuid::Uuid::from_u128(8));
const TITLE: &str = "Dark theme";
const SAID: [(&str, &str); 8] = [
    (
        "Mika",
        "I tried the big number on the status page. One word is better: \"Yes\".",
    ),
    (
        "Noor",
        "Agreed. And green only when it means something, or it turns into wallpaper.",
    ),
    (
        "Mika",
        "New icons are in the folder. The bin finally looks like a bin and not like a bucket with a hat, and the three small ones are drawn anew so that they can be told apart at the size they have in a list.",
    ),
    (
        "Noor",
        "The start page is a third faster since this morning. Nothing clever: two pictures were fetched twice, and one of them was never shown to anyone.",
    ),
    (
        "Mika",
        "Who has the small phone this week? I'd like to see the large text on it.",
    ),
    ("Noor", "It's on my desk."),
    (
        "Mika",
        "Some people write to us at night that the page is too bright. They're right, it's a lamp.",
    ),
    (
        "Noor",
        "Then it gets a dark one. It asks the computer which it likes, and you can choose yourself.",
    ),
];

/// A team, and what its agent did.
struct World {
    channel: ChannelId,
    tab: PanelDto,
    /// Whose message has a thread.
    root: MessageId,
    /// The one that says it's done.
    done: MessageId,
    picture: AttachmentDto,
    file: PathBuf,
}

fn person(id: UserId, name: &str, bot: bool) -> Value {
    json!({ "id": id, "username": name.to_lowercase(), "display_name": name, "bot": bot })
}

/// Draws the settings in the dark, as the agent would send them, into `folder`.
fn picture(folder: &Path) -> Result<(AttachmentDto, PathBuf), String> {
    let (wide, high) = (960_u32, 420_u32);
    let drawn = image::RgbImage::from_fn(wide, high, |x, y| {
        let row = (y / 70) % 6;
        let is_line = (x > 300 && x < 300 + 90 * (row + 2)) && (y % 70 > 26 && y % 70 < 44);
        let is_switch = x > 840 && x < 900 && y % 70 > 22 && y % 70 < 48;
        image::Rgb(match (x < 220, is_line, is_switch) {
            (true, ..) => [22, 24, 38],
            (_, true, _) => [120, 126, 158],
            (_, _, true) => [134, 142, 255],
            _ => [34, 37, 56],
        })
    });
    let file = folder.join("settings.png");
    drawn.save(&file).map_err(|e| e.to_string())?;
    let about = json!({ "id": AttachmentId::new(), "name": "settings.png", "size": 20_000,
        "content_type": "image/png", "image": { "width": wide, "height": high } });
    let about = serde_json::from_value(about).map_err(|e| e.to_string())?;
    Ok((about, file))
}

/// Keeps it in the store at `path`.
fn world(path: &Path) -> Result<World, String> {
    let said = |e: &dyn std::fmt::Display| e.to_string();
    let (picture, file) = picture(path.parent().ok_or("a store in no folder")?)?;
    // The same each time, since the place's colour comes from it.
    let workspace = WorkspaceId::from_uuid(uuid::Uuid::from_u128(7));
    let (channel, order, root) = (ChannelId::new(), MessageId::new(), MessageId::new());
    let done_id = MessageId::new();
    let you = person(UserId::from_uuid(uuid::Uuid::nil()), "Kim", false);
    let atlas = person(UserId::new(), "Atlas", true);
    let (mika, noor) = (
        person(UserId::new(), "Mika", false),
        person(UserId::new(), "Noor", false),
    );
    let who = |name: &str| if name == "Mika" { &mika } else { &noor };
    let now = OffsetDateTime::now_utc();
    let at = |n: i64| {
        let at = now - time::Duration::minutes(7 * (20 - n));
        at.format(&Rfc3339).unwrap_or_default()
    };
    let message = |n: i64, id: MessageId, author: &Value, body: &str, more: Value| {
        let mut message = json!({ "id": id, "channel_id": channel, "seq": n, "author": author,
            "client_message_id": uuid::Uuid::now_v7(), "body": body, "created_at": at(n) });
        for (name, value) in more.as_object().into_iter().flatten() {
            message[name] = value.clone();
        }
        message
    };
    let mut messages: Vec<Value> = (1..)
        .zip(SAID)
        .map(|(n, (name, body))| {
            let (id, more) = match n {
                8 => {
                    let thread = json!({ "root_id": root, "channel_id": channel, "last_seq": 3,
                        "reply_count": 3, "last_reply_at": at(18), "repliers": [mika, noor],
                        "rev": 1 });
                    (root, json!({ "thread": thread }))
                }
                _ => (MessageId::new(), json!({})),
            };
            message(n, id, who(name), body, more)
        })
        .collect();
    messages.push(message(
        9,
        order,
        &you,
        "@atlas give the settings a dark theme",
        json!({}),
    ));
    let reply = json!({ "attachments": [picture], "reply_to": { "id": order, "seq": 9 } });
    let done = "Done. The settings have a dark theme, and ask which one you want. It's on the tab **Dark theme**.";
    messages.push(message(10, done_id, &atlas, done, reply));
    let replies = [
        ("Mika", "Does it change by itself in the evening?"),
        (
            "Noor",
            "If your computer does. Else it stays as you chose it.",
        ),
        ("Mika", "Good. Then I know which one I want."),
    ];
    for (n, (name, body)) in (1..).zip(replies) {
        let more = json!({ "seq": null, "thread_root": root, "thread_seq": n });
        messages.push(message(15 + n, MessageId::new(), who(name), body, more));
    }
    let channels: Vec<Value> = [("general", channel, 10), ("design", ChannelId::new(), 0)]
        .map(|(name, id, seq)| {
            json!({ "id": id, "workspace_id": workspace, "name": name, "kind": "public",
                "latest_seq": seq, "last_read_seq": seq })
        })
        .into();
    let places = json!([{ "id": workspace, "name": "Northlight", "role": "owner",
        "channels": channels }]);
    let places: Vec<WorkspaceDto> = serde_json::from_value(places).map_err(|e| said(&e))?;
    let messages: Vec<MessageDto> =
        serde_json::from_value(messages.into()).map_err(|e| said(&e))?;
    let rt = tokio::runtime::Runtime::new().map_err(|e| said(&e))?;
    let kept = rt.block_on(async {
        let cache = Cache::open(path)?;
        cache.upsert_directory(places, Vec::new()).await?;
        cache.apply_messages(messages).await?;
        cache.close().await;
        Ok::<_, yapp_client_core::ClientError>(())
    });
    kept.map_err(|e| said(&e))?;
    let tab = json!({ "installation_id": uuid::Uuid::now_v7(), "panel_id": "job",
        "title": TITLE, "bot": atlas, "state": "shown", "rev": 1,
        "job": { "order": order, "owner": UserId::from_uuid(uuid::Uuid::nil()), "over": true } });
    let tab = serde_json::from_value(tab).map_err(|e| said(&e))?;
    Ok(World {
        channel,
        tab,
        root,
        done: done_id,
        picture,
        file,
    })
}

/// Draws on for `ms`, a frame at a time as a 120 Hz display does. How long each of those took in
/// which something was on its way.
fn goes_on(chat: &mut Chat, ms: u64) -> Result<Vec<Duration>, String> {
    let mut took = Vec::new();
    for _ in 0..ms / 8 {
        chat.cx.advance_clock(Duration::from_millis(8));
        let moves = chat
            .window
            .update(&mut chat.cx, |shell, _, _| shell.beside.moves());
        let moves = moves.map_err(|e| format!("{e:#}"))?;
        let from = Instant::now();
        let asked = chat
            .window
            .update(&mut chat.cx, |_, window, cx| window.simulate_next_frame(cx));
        asked.map_err(|e| format!("{e:#}"))?;
        if moves {
            took.push(from.elapsed());
        }
        chat.cx.run_until_parked();
    }
    Ok(took)
}

/// What's opened, by its name in the pictures.
type Opens = (
    &'static str,
    fn(&mut Shell, &World, &mut gpui::Window, &mut gpui::Context<Shell>),
);
const OPENS: [Opens; 4] = [
    ("doc", |shell, world, window, cx| {
        open_doc(shell, world, window, cx)
    }),
    ("picture", |shell, world, window, cx| {
        shell.open_image_viewer(world.picture.clone(), window, cx)
    }),
    ("job", |shell, world, window, cx| {
        let done = shell.client.message(world.done).ok().flatten();
        let Some(done) = done else { return };
        shell.open_panel_beside(PanelKey::from(&world.tab), done.local_id, window, cx);
        shell.job_stands_for_bench(
            (world.channel, &world.tab),
            ("Done", RowTone::Good, true),
            cx,
        );
    }),
    ("thread", |shell, world, window, cx| {
        if let Ok(Some(root)) = shell.client.message(world.root) {
            shell.open_thread(&root, window, cx);
        }
    }),
];

/// A card as the one an agent's result has: the picture of it, its name under that and a button.
/// It's drawn only on its way, since nothing in the chat draws one yet.
fn result_card(world: &World, t: &Theme) -> Face {
    let (wide, foot) = (306.0, 56.0);
    let (text, dim, act, on) = (t.colors.text, t.colors.muted, t.colors.act, t.colors.on_act);
    let draws = move || {
        let named = div().flex_1().child("Dark theme");
        let named = named.child(div().text_color(dim).child("Done in 21 s, 3 steps"));
        let button = div().px(px(14.0)).py(px(7.0)).rounded_full();
        let button = button.bg(act).text_color(on).child("Open it");
        let foot = div()
            .w_full()
            .h(px(foot))
            .px(px(14.0))
            .flex()
            .items_center();
        let foot = foot.text_size(px(13.0)).text_color(text).child(named);
        let all = div().size_full().flex().flex_col().justify_end();
        all.child(foot.child(button)).into_any_element()
    };
    Face {
        fill: t.colors.panel,
        round: px(20.0),
        picture: Some(Pictured {
            id: DOC_PICTURE,
            image: world.file.clone().into(),
            at: Bounds::new(
                point(px(0.0), px(0.0)),
                size(px(wide), px(wide * 420.0 / 960.0)),
            ),
            round: px(20.0),
            foot: px(foot),
        }),
        draws: Some(Rc::new(draws)),
    }
}

/// It lies under what the agent said. Nothing draws it, so it's told again before each way.
fn result_lies(shell: &Shell, world: &World) {
    let card = Bounds::new(point(px(372.0), px(330.0)), size(px(306.0), px(180.0)));
    let face = result_card(world, &shell.theme);
    (shell.beside.cards).put(RESULT, ComposeTarget::Channel, card, face);
}

/// The agent's page in Docs, out of a card under what it said.
fn open_doc(shell: &mut Shell, world: &World, window: &mut Window, cx: &mut Context<Shell>) {
    result_lies(shell, world);
    let text = format!(
        "Settings have a dark theme now.\n\n![The settings in the dark]({})\n\n## How it chooses\n\n\
         It asks the computer which one it likes, and you can choose yourself.\n\n\
         - Every page was looked at in both\n- Large text stays readable\n",
        yapp_protocol::docs::picture_address(DOC_PICTURE)
    );
    let page = json!({ "id": RESULT_DOC, "workspace_id": uuid::Uuid::from_u128(7), "kind": "page",
        "title": TITLE, "version": 1, "changed_at": at_now(), "text": text });
    let (Ok(page), Some(size)) = (serde_json::from_value(page), world.picture.image) else {
        return;
    };
    let picture = (DOC_PICTURE, size, world.file.clone());
    shell.doc_beside_for_bench(page, RESULT_ROW, picture, window, cx);
}

fn at_now() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_default()
}

/// Puts the pictures in `folder`, dark and light, and those of a narrow window; and prints what
/// the frames on the way cost.
pub fn run(folder: &Path) -> Result<(), String> {
    for (wide, size) in [(WIDE, ""), (640.0, "-narrow")] {
        for (theme, how) in [("dark", Appearance::Dark), ("light", Appearance::Light)] {
            let store = tempfile::tempdir().map_err(|e| e.to_string())?;
            let store = store.path().join("world.db");
            there_and_back(folder, &store, wide, how, &format!("{theme}{size}"))?;
        }
    }
    Ok(())
}

fn there_and_back(
    folder: &Path,
    store: &Path,
    wide: f32,
    how: Appearance,
    named: &str,
) -> Result<(), String> {
    let world = world(store)?;
    let (mut chat, _client, _rt) = super::open(store, wide, with_pictures)?;
    let window = chat.window;
    chat.cx.update(|cx| choose(how, cx));
    let (channel, tab) = (world.channel, world.tab.clone());
    let (picture, file) = (world.picture.id, world.file.clone());
    chat.frames(1, move |_, shell, window, cx| {
        window.activate_window();
        shell.left_at.details_open = false;
        shell.connection = yapp_client_core::ConnectionState::Online;
        shell.client.pretend_server_has_panels(true);
        shell.select_channel(channel, cx);
        let ask = shell.next_panels_ask();
        shell.list_answered(channel, ask, vec![tab.clone()], cx);
    })?;
    goes_on(&mut chat, 800)?;
    // Offline it couldn't be fetched.
    chat.frames(1, move |_, shell, _, cx| {
        let here = LocalFile::Ready(file.clone());
        shell.local_files.insert(picture, here);
        cx.notify();
    })?;
    goes_on(&mut chat, 400)?;
    for (what, open) in OPENS {
        let picture = |chat: &mut Chat, name: &str| {
            let to = folder.join(format!("{what}-{named}-{name}.png"));
            save(&mut chat.cx, window.into(), &to)
        };
        picture(&mut chat, "0-in-the-chat")?;
        chat.frames(1, |_, shell, window, cx| open(shell, &world, window, cx))?;
        let mut took = Vec::new();
        for (ms, name) in [(64, "1-sets-off"), (56, "2-a-third"), (56, "3-two-thirds")] {
            took.extend(goes_on(&mut chat, ms)?);
            picture(&mut chat, name)?;
        }
        took.extend(goes_on(&mut chat, 1000)?);
        picture(&mut chat, "4-open")?;
        chat.frames(1, |_, shell, window, cx| {
            if what == "doc" {
                result_lies(shell, &world);
            }
            shell.escape_or_leave_page(window, cx)
        })?;
        for (ms, name) in [(72, "5-back"), (72, "6-nearly-back")] {
            took.extend(goes_on(&mut chat, ms)?);
            picture(&mut chat, name)?;
        }
        took.extend(goes_on(&mut chat, 1000)?);
        picture(&mut chat, "7-in-the-chat-again")?;
        print(&format!("{what} {named}, there and back"), &took);
    }
    Ok(())
}
