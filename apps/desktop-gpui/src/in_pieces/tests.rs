//! Pictures you send come in pieces where their message will be, and it takes their place.

use std::time::Instant;

use gpui::{Bounds, Pixels, TestAppContext, px, size};
use yapp_client_core::ClientEvent;
use yapp_domain::{ChannelId, Role};
use yapp_protocol::http::{AttachmentDto, ImageInfo, MessageDto, UserDto};

use super::*;
use crate::attachments::LocalFile;
use crate::motion::frames::{a_second, frame};
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};

type Tells = watch::Sender<Vec<GoingUp>>;

/// A chat with `said` messages of Ann's, and these pictures in the draft.
struct Sending<'a> {
    o: Opened<'a>,
    channel: ChannelId,
    files: Vec<PathBuf>,
    said: i64,
}

const WIDE: (u32, u32) = (320, 200);

fn draft<'a>(cx: &'a mut TestAppContext, said: i64, files: &[(&str, (u32, u32))]) -> Sending<'a> {
    let home = workspace("Home", Role::Member, &["general"]);
    let channel = home.channels[0].id;
    let ann = person("Ann");
    let rows = (1..=said).map(|nth| message(channel, nth, &ann, "One of many lines"));
    let mut o = open(cx, vec![home], rows.collect());
    o.cx.simulate_resize(size(px(1200.0), px(800.0)));
    o.bring_to_front();
    let files: Vec<PathBuf> = (files.iter())
        .map(|(name, (wide, high))| {
            let path = o.dir.path().join(name);
            match name.ends_with(".png") {
                true => image::RgbImage::new(*wide, *high)
                    .save(&path)
                    .expect("made"),
                false => std::fs::write(&path, "words").expect("written"),
            }
            path
        })
        .collect();
    let added = files.clone();
    o.shell(|s, window, cx| {
        s.focus_composer(window, cx);
        s.add_files(ComposeTarget::Channel, added, cx);
    });
    let pictures = files
        .iter()
        .filter(|f| f.extension() == Some("png".as_ref()));
    let pictures = pictures.count();
    assert!(o.until(|s| {
        let files = s.composer.model().attachments();
        files
            .iter()
            .filter(|f| s.draft_pictures.still(f).is_some())
            .count()
            == pictures
    }));
    a_second(o.cx);
    Sending {
        o,
        channel,
        files,
        said,
    }
}

impl Sending<'_> {
    /// Sends the draft, as far as its pictures and words setting out.
    fn sends(&mut self) -> Tells {
        self.o.shell(|s, _, cx| {
            let target = ComposeTarget::Channel;
            let goes = s.goes(target);
            s.words_leave(target, goes, "", true, cx);
            s.pictures_leave(target, goes, cx)
        })
    }

    fn at(&mut self, name: &str) -> Option<Bounds<Pixels>> {
        let name: &'static str = Box::leak(name.to_owned().into_boxed_str());
        self.o.cx.debug_bounds(name)
    }

    fn came(&mut self) -> usize {
        self.o
            .shell(|s, _, _| s.pictures_sent.on_way[0].pictures[0].pieces.came)
    }

    /// Whether a frame is asked for, for the pictures on their way.
    fn moves(&mut self) -> bool {
        self.o.shell(|s, _, cx| {
            let now = cx.background_executor().now();
            let sent = &s.pictures_sent.on_way[0];
            sent.room.moves(now) || sent.pictures.iter().any(|p| p.pieces.moves(now))
        })
    }

    fn in_field(&mut self) -> bool {
        crate::a11y_tree::tree(self.o.cx)
            .with_role("ListItem")
            .iter()
            .any(|item| (item.label.as_deref()).is_some_and(|label| label.contains(".png")))
    }

    /// The server has all of them, and their message is in the chat.
    fn arrives(&mut self, tells: &Tells) {
        let n = self.said + 1;
        let me = self.o.shell(|s, _, _| s.client.user_id());
        let me = UserDto {
            id: me,
            ..person("Ida")
        };
        let files: Vec<AttachmentDto> = (self.files.iter())
            .map(|path| {
                let (width, height) = image::image_dimensions(path).expect("a picture");
                AttachmentDto {
                    id: AttachmentId::new(),
                    name: yapp_client_core::name_of(path),
                    size: 100,
                    content_type: "image/png".into(),
                    image: Some(ImageInfo { width, height }),
                    sticker: false,
                    voice: None,
                    video: None,
                }
            })
            .collect();
        let here: Vec<_> = files.iter().map(|f| f.id).zip(self.files.clone()).collect();
        self.o.shell(|s, _, _| {
            for (id, path) in here {
                s.local_files.insert(id, LocalFile::Ready(path));
            }
        });
        tells.send_modify(|going| {
            for (going, file) in going.iter_mut().zip(&files) {
                going.there = Some(file.id);
            }
        });
        let said = MessageDto {
            attachments: files,
            ..message(self.channel, n, &me, "")
        };
        let kept = self.o.cache.apply_messages(vec![said]);
        self.o.rt.block_on(kept).expect("kept");
        let channel_id = self.channel;
        self.o
            .shell(|s, _, cx| s.on_event(Some(ClientEvent::MessagesChanged { channel_id }), cx));
    }
}

fn near(a: Pixels, b: Pixels) -> bool {
    (a - b).abs() <= px(1.0)
}

#[gpui::test]
fn a_piece_comes_once_that_much_has_gone(cx: &mut TestAppContext) {
    let mut s = draft(cx, 40, &[("cat.png", WIDE)]);
    assert!(s.in_field());
    let tells = s.sends();
    a_second(s.o.cx);
    let drawn = s.at("sending-cat.png").expect("in the chat");
    assert_eq!(
        (drawn.size.width, drawn.size.height),
        (px(320.0), px(200.0))
    );
    assert!(!s.in_field(), "it's one thing, in one place");
    assert_eq!(s.came(), 0);
    tells.send_modify(|files| files[0].sent = files[0].size / 2);
    s.o.cx.run_until_parked();
    let came = s.came();
    assert!((19..=20).contains(&came), "{came} of 40");
    assert!(s.moves(), "they're seen to come");
    a_second(s.o.cx);
    assert!(!s.moves(), "and nothing is drawn while it waits");
    // All of it has left, and the server hasn't said that it has it.
    tells.send_modify(|files| files[0].sent = files[0].size);
    s.o.cx.run_until_parked();
    assert_eq!(s.came(), PIECES - 1);
}

#[gpui::test]
fn the_message_takes_the_place_of_its_pictures(cx: &mut TestAppContext) {
    let mut s = draft(cx, 40, &[("cat.png", WIDE), ("dog.png", (100, 240))]);
    let tells = s.sends();
    a_second(s.o.cx);
    let before = ["sending-cat.png", "sending-dog.png"].map(|name| s.at(name).expect("there"));
    s.arrives(&tells);
    for nth in 0..80 {
        let now = ["picture-cat.png", "picture-dog.png"].map(|name| s.at(name).expect("there"));
        for (was, is) in before.iter().zip(now) {
            assert!(
                near(was.top(), is.top()) && near(was.left(), is.left()),
                "frame {nth}: from {was:?} to {is:?}"
            );
            assert_eq!(was.size, is.size);
        }
        frame(s.o.cx);
    }
    assert!(s.at("sending-cat.png").is_none());
    a_second(s.o.cx);
    let left =
        s.o.shell(|s, _, _| (s.pictures_sent.on_way.len(), s.pictures_sent.there.len()));
    assert_eq!(left, (0, 0), "the message has its own");
}

/// The field gets lower as they leave it, and their room is as high as that at once.
#[gpui::test]
fn the_chat_never_goes_down_as_they_set_out(cx: &mut TestAppContext) {
    let mut s = draft(cx, 40, &[("cat.png", WIDE)]);
    let mut before = s.at("text-39").expect("the last one").top();
    let _tells = s.sends();
    for nth in 0..60 {
        let now = s.at("text-39").expect("the last one").top();
        assert!(
            now <= before + px(1.0),
            "frame {nth}: {before:?} to {now:?}"
        );
        before = now;
        frame(s.o.cx);
    }
}

/// A small one may be there before its room is open.
#[gpui::test]
fn one_that_is_there_at_once_goes_on_from_where_it_is(cx: &mut TestAppContext) {
    let mut s = draft(cx, 40, &[("cat.png", WIDE)]);
    let tells = s.sends();
    for _ in 0..4 {
        frame(s.o.cx);
    }
    let mut before = s.at("sending-cat.png").expect("on its way").bottom();
    s.arrives(&tells);
    for nth in 0..60 {
        let now = s.at("picture-cat.png").expect("there").bottom();
        // The field gets lower softly meanwhile, and the end of the chat with it.
        assert!(
            (before - now).abs() < px(6.0),
            "frame {nth}: from {before:?} to {now:?}"
        );
        before = now;
        frame(s.o.cx);
    }
}

#[gpui::test]
fn pictures_that_dont_go_up_are_in_the_field_again(cx: &mut TestAppContext) {
    let mut s = draft(cx, 40, &[("cat.png", WIDE)]);
    let _tells = s.sends();
    a_second(s.o.cx);
    s.o.shell(|s, _, cx| {
        let of = s.timeline_of(ComposeTarget::Channel).expect("open");
        (s.pictures_sent).sending_ends(of, false, cx.background_executor().now());
        cx.notify();
    });
    assert!(s.in_field());
    assert!(s.at("sending-cat.png").is_some(), "its room closes");
    a_second(s.o.cx);
    assert!(s.at("sending-cat.png").is_none());
}

/// Nobody is there to send them here, so this goes the whole way.
#[gpui::test]
fn offline_the_draft_is_whole_after_enter(cx: &mut TestAppContext) {
    let mut s = draft(cx, 40, &[("cat.png", WIDE)]);
    s.o.press("enter");
    assert!(s.o.until(|s| s.sending.is_empty()));
    a_second(s.o.cx);
    assert!(s.in_field());
    assert!(s.at("sending-cat.png").is_none());
}

#[gpui::test]
fn with_less_motion_they_wait_in_the_field(cx: &mut TestAppContext) {
    let mut s = draft(cx, 40, &[("cat.png", WIDE)]);
    s.o.cx.update(|_, cx| cx.set_reduce_motion(true));
    let tells = s.sends();
    s.o.cx.run_until_parked();
    assert!(s.at("sending-cat.png").is_none());
    assert!(s.in_field());
    s.arrives(&tells);
    assert!(s.at("picture-cat.png").is_some());
    let moving = s.o.shell(|s, _, _| !s.pictures_sent.landed.is_empty());
    assert!(!moving, "it's simply there");
}

/// What lies between the pictures and the end of their message would move them.
#[gpui::test]
fn with_another_file_they_wait_in_the_field(cx: &mut TestAppContext) {
    let mut s = draft(cx, 40, &[("cat.png", WIDE), ("notes.txt", WIDE)]);
    let _tells = s.sends();
    a_second(s.o.cx);
    assert!(s.at("sending-cat.png").is_none());
    assert!(s.in_field());
}

#[gpui::test]
fn in_an_empty_chat_they_wait_in_the_field(cx: &mut TestAppContext) {
    let mut s = draft(cx, 0, &[("cat.png", WIDE)]);
    let _tells = s.sends();
    a_second(s.o.cx);
    assert!(s.in_field());
}

/// In a thread the message's foot goes down as its room opens, and the pictures with it.
#[gpui::test]
fn in_a_thread_they_come_under_the_last_reply(cx: &mut TestAppContext) {
    let mut s = draft(cx, 1, &[("cat.png", WIDE)]);
    let ann = person("Ann");
    let channel_id = s.channel;
    let asked = (s.o).shell(|s, _, _| s.list.as_mut().and_then(|list| list.row(0)));
    let asked = asked.expect("there");
    let root = asked.id.expect("sent");
    let reply = MessageDto {
        thread_root: Some(root),
        thread_seq: Some(seq(1)),
        seq: None,
        ..message(channel_id, 2, &ann, "ok")
    };
    let kept = s.o.cache.apply_messages(vec![reply]);
    s.o.rt.block_on(kept).expect("kept");
    s.o.shell(|s, window, cx| {
        s.client.pretend_server_has_threads(true);
        s.on_event(Some(ClientEvent::MessagesChanged { channel_id }), cx);
        s.open_thread(&asked, window, cx);
    });
    a_second(s.o.cx);
    let _tells = s.o.shell(|s, _, cx| {
        let goes = Goes {
            reply_to: None,
            thread_root: Some(root),
        };
        s.pictures_leave(ComposeTarget::Channel, goes, cx)
    });
    a_second(s.o.cx);
    assert!(s.at("sending-cat.png").is_some());
}

#[test]
fn each_piece_has_its_turn() {
    for across in [ACROSS, DOWN] {
        let mut order = order(across);
        assert_eq!(order[0], 0, "from the top left");
        order.sort_unstable();
        assert_eq!(order, std::array::from_fn(|piece| piece));
    }
}

#[test]
fn many_at_once_take_no_longer_than_a_few() {
    let now = Instant::now();
    let mut pieces = Pieces::none(now);
    let there = GoingUp {
        there: Some(AttachmentId::new()),
        ..GoingUp::of(0)
    };
    pieces.follow(&there, now);
    assert!(!pieces.all_seen(now + ALL_BEGIN / 2));
    assert!(pieces.all_seen(now + Duration::from_millis(450)));
}
