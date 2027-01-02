//! Pictures you send arrive in the chat in pieces, where their message will be: each piece gets
//! its colours once that much of the picture has gone up. Then the message takes their place,
//! with the pictures where they are, and opens the room for its name and words above them.
//!
//! Only where nothing is between the pictures and the message they become: a draft whose files
//! are all still pictures, going to a chat you see that has messages. Any other draft waits in
//! its field until it's sent, and so do all of them with less motion asked for. So does a second
//! one for a chat where some are on their way already.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, Hsla, ImgResourceLoader, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Resource, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, canvas, div, img, point, px, quad,
};
use tokio::sync::watch;
use yapp_client_core::GoingUp;
use yapp_client_core::cache::{MessageView, Timeline};
use yapp_domain::AttachmentId;

use crate::attachments::{IMAGE_MAX_H, IMAGE_MAX_W, as_card, fit_within};
use crate::composer::ComposeTarget;
use crate::motion::{self, Moving};
use crate::reply_place::Goes;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::theme::contrast::over;

mod room;
#[cfg(test)]
mod tests;
use self::room::Room;

/// Of a picture as wide as it's high, or wider: across and down. Of a high one the other way.
const ACROSS: usize = 8;
const DOWN: usize = 5;
const PIECES: usize = ACROSS * DOWN;
/// Of several pieces that came at once, each comes this long after the one before.
const NEXT: Duration = Duration::from_millis(18);
/// The last of them begins by then, however many they are.
const ALL_BEGIN: Duration = Duration::from_millis(140);
/// A message that isn't there this long after its pictures went up won't come.
const ROW_WITHIN: Duration = Duration::from_secs(2);
/// As many messages are remembered that just took the place of their pictures, and as many
/// pictures. One that's never drawn again would stay otherwise.
const MOST: usize = 8;
const MOST_PICTURES: usize = MOST * yapp_domain::MAX_ATTACHMENTS_PER_MESSAGE;

/// The pictures on their way up, and those whose message just took their place.
#[derive(Default)]
pub(crate) struct PicturesSent {
    on_way: Vec<OnWay>,
    /// What left each draft, until that was sent.
    not_in_field: HashMap<Timeline, Vec<PathBuf>>,
    /// How high the files are in each of the two fields, as last drawn.
    files_high: [Rc<Cell<Pixels>>; 2],
    /// The messages that took their place, by their local id, until their room is open.
    landed: Vec<(i64, Room)>,
    /// By the file each became: drawn until the message has its own picture ready.
    there: Vec<(AttachmentId, Picture)>,
}

/// The pictures of one draft.
struct OnWay {
    /// Where they were written, and where they go.
    of: Timeline,
    to: Timeline,
    files: watch::Receiver<Vec<GoingUp>>,
    pictures: Vec<Picture>,
    room: Room,
    /// They didn't go up, and are in the draft again, or their message didn't come: their room
    /// closes.
    failed: bool,
}

/// One picture, as it is on this device.
#[derive(Clone)]
struct Picture {
    path: PathBuf,
    name: SharedString,
    /// How large it's drawn.
    size: (f32, f32),
    pieces: Pieces,
}

/// How much of each piece is seen.
#[derive(Clone)]
struct Pieces {
    /// In the order they come.
    shown: [Moving; PIECES],
    came: usize,
}

impl Pieces {
    fn none(now: Instant) -> Self {
        Pieces {
            shown: [Moving::share(0.0, now); PIECES],
            came: 0,
        }
    }

    /// How many of `file`'s have come. The last one has when the server has it all.
    fn of(file: &GoingUp) -> usize {
        match file.there {
            Some(_) => PIECES,
            None => {
                let share = file.sent as f64 / file.size.max(1) as f64;
                ((share * PIECES as f64) as usize).min(PIECES - 1)
            }
        }
    }

    /// As many have come as `file` says.
    fn follow(&mut self, file: &GoingUp, now: Instant) {
        let new = Pieces::of(file).saturating_sub(self.came);
        let next = NEXT.min(ALL_BEGIN / new.max(1) as u32);
        for (nth, piece) in self.shown.iter_mut().skip(self.came).take(new).enumerate() {
            piece.go(1.0, motion::COLOUR, now + next * nth as u32);
        }
        self.came += new;
    }

    fn all_seen(&self, now: Instant) -> bool {
        self.came == PIECES && !self.moves(now)
    }

    fn moves(&self, now: Instant) -> bool {
        self.shown.iter().any(|piece| piece.moves(now))
    }
}

/// Which piece of `across` in a row comes as the `nth`: from the top left on, and a little out of
/// line.
fn order(across: usize) -> [usize; PIECES] {
    let late = |piece: usize| {
        let (x, y) = (piece % across, piece / across);
        let strays = (piece * 7 + 3) % 10;
        x * 10 + y * 17 + strays * 3
    };
    let mut order = std::array::from_fn(|piece| piece);
    order.sort_by_key(|piece| (late(*piece), *piece));
    order
}

impl Picture {
    /// The picture, with what hasn't come yet covered in `cover` and parted by `lines`.
    fn drawn(&self, [cover, lines]: [Hsla; 2], now: Instant) -> AnyElement {
        let moves = self.pieces.moves(now);
        let hidden = self.pieces.shown.map(|piece| 1.0 - piece.at(now));
        let across = match self.size {
            (wide, high) if high > wide => DOWN,
            _ => ACROSS,
        };
        let covers = canvas(
            move |_, window, _| {
                if moves {
                    window.request_animation_frame();
                }
            },
            move |whole: Bounds<_>, _, window, _| {
                let down = PIECES / across;
                // On whole points, so that no line of the picture shows between two of them.
                let edge = |far: Pixels, nth: usize, of: usize| {
                    px((f32::from(far) * nth as f32 / of as f32).round())
                };
                for (piece, hidden) in order(across).into_iter().zip(hidden) {
                    if hidden <= 0.0 {
                        continue;
                    }
                    let (x, y) = (piece % across, piece / across);
                    let corner = |x, y| {
                        let at = point(
                            edge(whole.size.width, x, across),
                            edge(whole.size.height, y, down),
                        );
                        whole.origin + at
                    };
                    window.paint_quad(quad(
                        Bounds::from_corners(corner(x, y), corner(x + 1, y + 1)),
                        px(0.0),
                        cover.opacity(hidden.min(1.0)),
                        px(0.5),
                        lines.opacity(hidden.min(1.0)),
                        Default::default(),
                    ));
                }
            },
        );
        div()
            .relative()
            .size_full()
            .child(img(self.path.clone()).size_full())
            .child(covers.absolute().top_0().left_0().size_full())
            .into_any_element()
    }
}

impl OnWay {
    fn follow(&mut self, now: Instant) {
        let files = self.files.borrow();
        for (picture, file) in self.pictures.iter_mut().zip(files.iter()) {
            picture.pieces.follow(file, now);
        }
    }

    /// What the first of them is called by the server, which tells their message.
    fn first(&self) -> Option<AttachmentId> {
        self.files.borrow().first().and_then(|file| file.there)
    }

    fn says(&self) -> String {
        let files = self.files.borrow();
        let there = files.iter().filter(|file| file.there.is_some()).count();
        match files.len() {
            1 => "Sending…".to_owned(),
            all => format!("{there} of {all} pictures sent"),
        }
    }
}

impl PicturesSent {
    /// Whether the chat shows the file at `path` of `timeline`'s draft, so its field doesn't. Also
    /// while its message has it and the draft isn't cleared yet.
    pub(crate) fn has(&self, timeline: Option<Timeline>, path: &Path) -> bool {
        let left = timeline.and_then(|of| self.not_in_field.get(&of));
        left.is_some_and(|left| left.iter().any(|gone| gone == path))
    }

    /// Whether there are any such files of `timeline`'s draft.
    pub(crate) fn has_some_of(&self, timeline: Option<Timeline>) -> bool {
        timeline.is_some_and(|of| self.not_in_field.contains_key(&of))
    }

    /// Tells how high `target`'s files are, in whose row this is.
    pub(crate) fn files_are_here(&self, target: ComposeTarget) -> impl IntoElement + use<> {
        let high = self.files_high[target as usize].clone();
        let here = canvas(move |at, _, _| high.set(at.size.height), |_, _, _, _| {});
        here.absolute().top_0().left_0().size_full()
    }

    /// `timeline`'s draft was sent, or it wasn't (`went`): then its pictures are in its field again.
    pub(crate) fn sending_ends(&mut self, timeline: Timeline, went: bool, now: Instant) {
        self.not_in_field.remove(&timeline);
        if went {
            return;
        }
        for sent in self.on_way.iter_mut().filter(|sent| sent.of == timeline) {
            sent.failed = true;
            sent.room.closes(now);
        }
    }

    /// The room that `row` of `timeline` comes in, if it is the message of pictures that were on
    /// their way: the one they had, until that is open and its words, if they `fly`, are there.
    /// If it `stands`, that is at once.
    pub(crate) fn room_of(
        &mut self,
        row: &MessageView,
        timeline: Option<Timeline>,
        fly: bool,
        stands: bool,
        now: Instant,
    ) -> Option<Room> {
        let became = (self.on_way.iter())
            .position(|sent| !sent.failed && Some(sent.to) == timeline && has(row, sent.first()));
        if let Some(at) = became {
            let mut sent = self.on_way.remove(at);
            sent.follow(now);
            let ids: Vec<_> = (sent.files.borrow().iter())
                .filter_map(|file| file.there)
                .collect();
            self.there.extend(ids.into_iter().zip(sent.pictures));
            self.landed.push((row.local_id, sent.room));
            keep_newest(&mut self.there, MOST_PICTURES);
            keep_newest(&mut self.landed, MOST);
        }
        if stands {
            let landed = self.landed.iter_mut();
            (landed.filter(|(id, _)| *id == row.local_id)).for_each(|(_, room)| room.stands());
        }
        // It learns how high its message is as that is drawn first.
        self.landed
            .retain(|(id, room)| *id != row.local_id || became.is_some() || fly || room.moves(now));
        let room = self.landed.iter().find(|(id, _)| *id == row.local_id);
        room.map(|(_, room)| room.clone())
    }

    /// The picture that became `file`. Its message may be drawn before it took its place.
    fn picture_of(&mut self, file: AttachmentId, now: Instant) -> Option<&Picture> {
        if let Some(at) = self.there.iter().position(|(id, _)| *id == file) {
            return Some(&self.there[at].1);
        }
        self.on_way.iter_mut().find_map(|sent| {
            let files = sent.files.borrow();
            let nth = files.iter().position(|going| going.there == Some(file));
            drop(files);
            sent.follow(now);
            sent.pictures.get(nth?)
        })
    }
}

fn keep_newest<T>(of: &mut Vec<T>, most: usize) {
    of.drain(..of.len().saturating_sub(most));
}

/// Whether `row` is the message with `file`.
fn has(row: &MessageView, file: Option<AttachmentId>) -> bool {
    file.is_some_and(|id| row.attachments.iter().any(|file| file.id == id))
}

impl Shell {
    /// `target`'s draft is sent where it `goes`: its pictures set out, if the chat can show them
    /// come. What's given is to be told how far its files are.
    pub(crate) fn pictures_leave(
        &mut self,
        target: ComposeTarget,
        goes: Goes,
        cx: &mut Context<Self>,
    ) -> watch::Sender<Vec<GoingUp>> {
        let files = (self.composer(target))
            .map(|composer| composer.model().attachments().to_vec())
            .unwrap_or_default();
        let (tells, told) = watch::channel(files.iter().map(|f| GoingUp::of(f.bytes)).collect());
        let now = cx.background_executor().now();
        let pictures: Option<Vec<_>> = (files.iter())
            .map(|file| {
                let (wide, high) = self.draft_pictures.still(file)?;
                Some(Picture {
                    path: file.path.clone(),
                    name: file.name.clone().into(),
                    size: fit_within(wide, high, IMAGE_MAX_W, IMAGE_MAX_H),
                    pieces: Pieces::none(now),
                })
            })
            .collect();
        let (Some(of), Some(pictures)) = (self.timeline_of(target), pictures) else {
            return tells;
        };
        let channel = of.channel();
        let to = match goes.thread_root {
            Some(root) => Timeline::Thread { channel, root },
            None => Timeline::Channel(channel),
        };
        let pane = [ComposeTarget::Channel, ComposeTarget::Thread]
            .into_iter()
            .find(|pane| self.timeline_of(*pane) == Some(to));
        let list = pane.and_then(|pane| self.list_of(pane));
        let seen = list.is_some_and(|list| list.len() > 0) && !self.window_covered();
        if pictures.is_empty() || !seen || cx.reduce_motion() {
            return tells;
        }
        let sent = &mut self.pictures_sent;
        let from = sent.files_high[target as usize].get().into();
        sent.on_way
            .retain(|sent| sent.of != of && !(sent.failed && !sent.room.moves(now)));
        // There's one place for them under a chat, and these would be seen nowhere.
        if sent.on_way.iter().any(|sent| sent.to == to) {
            return tells;
        }
        let left = pictures.iter().map(|picture| picture.path.clone());
        sent.not_in_field.insert(of, left.collect());
        sent.on_way.push(OnWay {
            of,
            to,
            files: told.clone(),
            pictures,
            room: Room::opens(from, now),
            failed: false,
        });
        self.follow_pictures(told, cx);
        tells
    }

    /// Draws again as the pictures `told` of get on.
    fn follow_pictures(&self, mut told: watch::Receiver<Vec<GoingUp>>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let pieces = |files: &[GoingUp]| files.iter().map(Pieces::of).collect::<Vec<_>>();
            let mut came = pieces(&told.borrow());
            while told.changed().await.is_ok() {
                // It's told far more often than there's a piece to show.
                let now = pieces(&told.borrow_and_update());
                if now == came {
                    continue;
                }
                came = now;
                let drawn = this.update(cx, |_, cx| cx.notify());
                if drawn.is_err() {
                    return;
                }
            }
            cx.background_executor().timer(ROW_WITHIN).await;
            let _ = this.update(cx, |this, cx| {
                let now = cx.background_executor().now();
                let on_way = this.pictures_sent.on_way.iter_mut();
                for sent in on_way.filter(|sent| !sent.failed && sent.files.same_channel(&told)) {
                    sent.failed = true;
                    sent.room.closes(now);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// `row`, which is the `ix`th of `pane`, and under the last one the pictures on their way.
    pub(crate) fn with_pictures_under(
        &mut self,
        pane: ComposeTarget,
        ix: usize,
        row: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.pictures_sent.on_way.is_empty() {
            return row;
        }
        let Some(to) = self.timeline_of(pane) else {
            return row;
        };
        let Some(at) = self.pictures_sent.on_way.iter().position(|s| s.to == to) else {
            return row;
        };
        let first = self.pictures_sent.on_way[at].first();
        let Some(list) = self.list_of(pane).filter(|list| ix + 1 == list.len()) else {
            return row;
        };
        // Their message may be there with another one under it.
        if list.loaded_rows().any(|row| has(row, first)) {
            return row;
        }
        let now = cx.background_executor().now();
        let stands = cx.reduce_motion() || self.window_covered();
        let sent = &mut self.pictures_sent.on_way[at];
        if stands {
            sent.room.stands();
        }
        if sent.failed && !sent.room.moves(now) {
            self.pictures_sent.on_way.remove(at);
            return row;
        }
        sent.follow(now);
        let t = self.theme;
        let under = match sent.room.moves(now) {
            true => sent.room.around(sent.render(&t, now), now),
            false => sent.render(&t, now),
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(row)
            .child(under)
            .into_any_element()
    }

    /// The picture that became `file`, whose own is kept at `kept` if it's here. Until that can
    /// be drawn, and all pieces have come, it's drawn from where it was.
    pub(crate) fn picture_just_sent(
        &mut self,
        file: AttachmentId,
        kept: Option<PathBuf>,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let now = cx.background_executor().now();
        let colours = covers(&self.theme);
        let picture = self.pictures_sent.picture_of(file, now)?;
        let kept = kept.map(|path| Resource::Path(path.into()));
        let ready = kept.is_some_and(|kept| cx.fetch_asset::<ImgResourceLoader>(&kept).is_some());
        if ready && picture.pieces.all_seen(now) {
            self.pictures_sent.there.retain(|(id, _)| *id != file);
            return None;
        }
        Some(picture.drawn(colours, now))
    }
}

fn covers(t: &Theme) -> [Hsla; 2] {
    [over(t.colors.hover, t.colors.bg).into(), t.colors.bg]
}

impl OnWay {
    /// Laid out as the message will have them (`message_row.rs`).
    fn render(&self, t: &Theme, now: Instant) -> AnyElement {
        let pictures = self.pictures.iter().map(|picture| {
            let (wide, high) = picture.size;
            let says = format!("Sending {}", picture.name);
            as_card(div(), t)
                .id(SharedString::from(format!(
                    "sending-{}",
                    picture.path.display()
                )))
                .debug_selector({
                    let name = format!("sending-{}", picture.name);
                    move || name.clone()
                })
                .role(Role::Image)
                .aria_label(says)
                .w(px(wide))
                .h(px(high))
                .child(picture.drawn(covers(t), now))
        });
        div()
            .flex()
            .gap(Theme::space(3))
            .mx(Theme::space(2))
            .px(Theme::space(2))
            .pt(px(1.0))
            .pb(px(2.0))
            .child(div().flex_none().w(px(t.layout.avatar_size)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(t.size.small))
                            .text_color(t.colors.muted)
                            .child(self.says()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(Theme::space(2))
                            .pt(Theme::space(1))
                            .children(pictures),
                    ),
            )
            .into_any_element()
    }
}
