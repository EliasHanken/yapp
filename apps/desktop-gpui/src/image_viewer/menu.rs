//! The opened picture's right-click menu: what the buttons over it do, in words, and what
//! you can do with the message it's in. Open, it has the keys and the pointer for itself; the
//! press that closes it does nothing else.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Point, Styled as _, Window, div, point,
};
use yapp_client_core::cache::{MessageView, Timeline};
use yapp_domain::{AttachmentId, ChannelId};

use super::{KEY_STEP, zoom_switch};
use crate::composer::ComposeTarget;
use crate::file_menu::{self, FileAction, Held, Named, Thing};
use crate::icons::Icon;
use crate::image_zoom::{Frame, Zoom};
use crate::keys;
use crate::search::{Reply, Target};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::menu::{Menu, MenuEvent, MenuItem};

/// Which picture the open menu is for, and what it offers of the message it's in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PictureMenu {
    file: AttachmentId,
    can: OnMessage,
}

/// What you can do with the picture's message. All off for a picture seen by itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct OnMessage {
    reply: bool,
    go_to: bool,
    link: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewerAction {
    /// Actual size, or Fit to window.
    SwitchZoom,
    ZoomIn,
    ZoomOut,
    File(FileAction),
    Reply,
    GoTo,
    CopyLink,
    Close,
}

/// What the zoom of a picture that says its size can do now.
#[derive(Clone, Copy)]
struct Zooms {
    /// Its button to switch between two sizes and the key, if there's something to switch to.
    switch: Option<(Named, &'static str)>,
    /// Whether it isn't at its largest, and not at its smallest.
    larger: bool,
    smaller: bool,
}

impl Zooms {
    fn of(frame: Frame, zoom: Zoom) -> Zooms {
        Zooms {
            switch: zoom_switch(Some(frame), zoom).map(|(glyph, label, key)| ((glyph, label), key)),
            larger: zoom.can_grow(&frame),
            smaller: zoom.can_shrink(),
        }
    }
}

/// The menu's rows, with a line between two groups. `zooms`: none for a picture that
/// doesn't say its size.
fn rows(zooms: Option<Zooms>, thing: Thing, can: OnMessage) -> Vec<Vec<ViewerAction>> {
    let zooms = zooms.filter(|_| thing == Thing::Picture(Held::Here));
    let switches = zooms.is_some_and(|z| z.switch.is_some());
    let zoom = [
        (switches, ViewerAction::SwitchZoom),
        (zooms.is_some(), ViewerAction::ZoomIn),
        (zooms.is_some(), ViewerAction::ZoomOut),
    ];
    let file = (file_menu::rows(thing).into_iter())
        .filter(|a| *a != FileAction::Open)
        .map(|a| (true, ViewerAction::File(a)));
    let message = [
        (can.reply, ViewerAction::Reply),
        (can.go_to, ViewerAction::GoTo),
        (can.link, ViewerAction::CopyLink),
    ];
    let close = [(true, ViewerAction::Close)];
    let offered = |rows: &mut dyn Iterator<Item = (bool, ViewerAction)>| -> Vec<ViewerAction> {
        rows.filter_map(|(on, action)| on.then_some(action))
            .collect()
    };
    [
        offered(&mut zoom.into_iter()),
        offered(&mut file.into_iter()),
        offered(&mut message.into_iter()),
        offered(&mut close.into_iter()),
    ]
    .into_iter()
    .filter(|group| !group.is_empty())
    .collect()
}

/// `action`'s row. At an end of the zoom one stays where it is, dimmed, as its button does.
fn item(action: ViewerAction, zooms: Option<Zooms>) -> MenuItem<ViewerAction> {
    let named = |glyph, label| MenuItem::new(action, label).icon(glyph);
    match action {
        ViewerAction::SwitchZoom => {
            let ((glyph, label), key) = zooms.and_then(|z| z.switch).unwrap_or((
                (Icon::Shrink, "Fit to window"),
                keys::PICTURE_FITTED.shown(),
            ));
            named(glyph, label).shortcut(key)
        }
        ViewerAction::ZoomIn => named(Icon::ZoomIn, "Zoom in")
            .shortcut(keys::PICTURE_LARGER.shown())
            .enabled(zooms.is_some_and(|z| z.larger)),
        ViewerAction::ZoomOut => named(Icon::ZoomOut, "Zoom out")
            .shortcut(keys::PICTURE_SMALLER.shown())
            .enabled(zooms.is_some_and(|z| z.smaller)),
        ViewerAction::File(FileAction::Copy) => FileAction::Copy
            .item(action)
            .shortcut(keys::PICTURE_COPY.shown()),
        ViewerAction::File(file) => file.item(action),
        ViewerAction::Reply => named(Icon::Reply, "Reply"),
        ViewerAction::GoTo => named(Icon::Message, "Go to the message"),
        ViewerAction::CopyLink => named(Icon::Link, "Copy link to the message"),
        ViewerAction::Close => named(Icon::Close, "Close").shortcut(keys::CLOSE.shown()),
    }
}

/// Where `row` is, seen in `timeline`; `None` for one the server doesn't have yet.
fn place_of(timeline: Timeline, row: &MessageView) -> Option<Target> {
    let message = row.id?;
    match (timeline.thread_root(), row.seq) {
        (Some(root), _) => Some(Target::InThread {
            root,
            reply: Reply::Server(message),
        }),
        (None, Some(seq)) => Some(Target::Remote { message, seq }),
        (None, None) => None,
    }
}

/// Whose composer a reply in `timeline` is written in.
fn pane_of(timeline: Timeline) -> ComposeTarget {
    match timeline {
        Timeline::Channel(_) => ComposeTarget::Channel,
        Timeline::Thread { .. } => ComposeTarget::Thread,
    }
}

impl Shell {
    /// A right-click anywhere in the viewer: the picture's menu, at the pointer.
    pub(super) fn viewer_right_clicked(
        &mut self,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        self.open_picture_menu(press.position, window, cx);
        // Or a button under it would take the keys from the menu.
        window.prevent_default();
    }

    /// The Menu key or ⇧F10 in the viewer: the same, in the middle of the window.
    pub(super) fn viewer_menu_keyed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = window.viewport_size();
        self.open_picture_menu(point(size.width / 2.0, size.height / 2.0), window, cx);
    }

    fn open_picture_menu(
        &mut self,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(viewer) = &self.image_viewer else {
            return;
        };
        let target = PictureMenu {
            file: viewer.gallery.current().id,
            can: self.may_do_with_message(),
        };
        self.picture_menu.open_at(target, at, window, cx);
        cx.notify();
    }

    /// The message the shown picture is in, and the list it's seen in.
    fn message_of_picture(&self) -> Option<(Timeline, MessageView)> {
        let viewer = self.image_viewer.as_ref()?;
        let timeline = viewer.beyond.timeline()?;
        let row = self.client.message(viewer.gallery.message()?).ok()??;
        (!row.deleted).then_some((timeline, row))
    }

    fn may_do_with_message(&self) -> OnMessage {
        let Some((timeline, row)) = self.message_of_picture() else {
            return OnMessage::default();
        };
        let pane = pane_of(timeline);
        // Another channel may have opened behind the viewer: the answer would go there.
        let still_there = self.timeline_of(pane) == Some(timeline);
        OnMessage {
            reply: still_there && self.row_actions_for(pane, &row).reply,
            go_to: place_of(timeline, &row).is_some(),
            link: (row.id)
                .is_some_and(|m| self.client.message_link(timeline.channel(), m).is_some()),
        }
    }

    fn picture_menu_chose(
        &mut self,
        event: MenuEvent<ViewerAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let at = self.picture_menu.point();
        // It gives the keys back first, so what's done next finds them in the viewer.
        self.picture_menu.close(window, cx);
        let MenuEvent::Chose(action) = event else {
            return;
        };
        match action {
            ViewerAction::SwitchZoom => self.switch_zoom(at, window, cx),
            ViewerAction::ZoomIn => self.step_zoom(KEY_STEP, at, window, cx),
            ViewerAction::ZoomOut => self.step_zoom(1.0 / KEY_STEP, at, window, cx),
            ViewerAction::File(action) => self.run_viewer_file(action, window, cx),
            ViewerAction::Close => self.close_image_viewer(window, cx),
            ViewerAction::Reply | ViewerAction::GoTo | ViewerAction::CopyLink => {
                self.run_on_message(action, window, cx)
            }
        }
    }

    /// Reply to the picture's message, go there or copy its link.
    fn run_on_message(
        &mut self,
        action: ViewerAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let can = self.may_do_with_message();
        let Some((timeline, row)) = self.message_of_picture() else {
            return;
        };
        match (action, place_of(timeline, &row)) {
            (ViewerAction::Reply, _) if can.reply => {
                self.close_image_viewer(window, cx);
                self.start_reply(pane_of(timeline), &row, window, cx);
            }
            (ViewerAction::GoTo, Some(target)) => {
                self.close_image_viewer(window, cx);
                self.go_to_message(timeline.channel(), target, window, cx);
            }
            (ViewerAction::CopyLink, _) => {
                if let Some(message) = row.id {
                    self.copy_message_link(timeline.channel(), message, cx);
                }
            }
            _ => {}
        }
    }

    fn go_to_message(
        &mut self,
        channel: ChannelId,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.channel != Some(channel) {
            self.select_channel(channel, cx);
        }
        // What had the keys before may be far from there. A thread takes them itself.
        if !target.in_thread() {
            self.focus_composer(window, cx);
        }
        self.show_target(channel, target, window, cx);
    }

    /// The menu, if it's open, over a layer that keeps the presses beside it from the viewer.
    pub(super) fn render_picture_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let shown = self.image_viewer.as_ref()?.gallery.current().clone();
        // A picture looked for may have come in place of the one it was opened on.
        if (self.picture_menu.target()).is_some_and(|menu| menu.file != shown.id) {
            self.picture_menu.dismiss();
        }
        self.picture_menu.settle(window, cx);
        let can = self.picture_menu.target()?.can;
        let zoom = self.image_viewer.as_ref()?.zoom;
        let zooms = (self.viewer_frame(window)).map(|frame| Zooms::of(frame, zoom));
        let mut menu = Menu::new("picture-menu", file_menu::menu_name(&shown));
        let groups = rows(zooms, self.picture_thing(&shown), can);
        for (i, group) in groups.into_iter().enumerate() {
            if i > 0 {
                menu = menu.separator();
            }
            for action in group {
                menu = menu.item(item(action, zooms));
            }
        }
        // As dark as the viewer.
        let t = Theme::load(true);
        let menu = self.picture_menu.render(
            menu,
            |this: &mut Self| &mut this.picture_menu,
            |this, event, window, cx| this.picture_menu_chose(event, window, cx),
            &t,
            cx,
        )?;
        let layer = div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, press, window, cx| this.viewer_right_clicked(press, window, cx)),
            )
            .child(menu);
        Some(layer.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: OnMessage = OnMessage {
        reply: true,
        go_to: true,
        link: true,
    };

    /// Fitted, with an actual size to switch to.
    fn zooms() -> Option<Zooms> {
        Some(Zooms {
            switch: Some(((Icon::Enlarge, "Actual size"), "1")),
            larger: true,
            smaller: false,
        })
    }

    fn labels(zooms: Option<Zooms>, thing: Thing, can: OnMessage) -> Vec<Vec<&'static str>> {
        let label = |action| match action {
            ViewerAction::SwitchZoom => "Actual size",
            ViewerAction::ZoomIn => "Zoom in",
            ViewerAction::ZoomOut => "Zoom out",
            ViewerAction::File(file) => FileAction::look(file).1,
            ViewerAction::Reply => "Reply",
            ViewerAction::GoTo => "Go to the message",
            ViewerAction::CopyLink => "Copy link to the message",
            ViewerAction::Close => "Close",
        };
        let groups = rows(zooms, thing, can).into_iter();
        groups
            .map(|group| group.into_iter().map(label).collect())
            .collect()
    }

    #[test]
    fn a_picture_thats_here_offers_everything_in_the_designs_order() {
        let here = Thing::Picture(Held::Here);
        assert_eq!(
            labels(zooms(), here, ALL),
            [
                vec!["Actual size", "Zoom in", "Zoom out"],
                vec![
                    "Copy image",
                    "Save…",
                    "Show in folder",
                    "Open in default app"
                ],
                vec!["Reply", "Go to the message", "Copy link to the message"],
                vec!["Close"],
            ]
        );
    }

    #[test]
    fn a_picture_that_isnt_here_offers_no_zoom_and_nothing_that_needs_its_file() {
        for (held, file) in [
            (Held::Coming, vec!["Save…"]),
            (Held::Failed, vec!["Try again", "Save…"]),
        ] {
            let offered = labels(zooms(), Thing::Picture(held), OnMessage::default());
            assert_eq!(offered, [file, vec!["Close"]], "{held:?}");
        }
    }

    #[test]
    fn what_you_may_not_do_with_its_message_isnt_there() {
        let can = OnMessage {
            reply: false,
            ..ALL
        };
        let offered = labels(None, Thing::File, can).concat();
        assert_eq!(
            offered,
            [
                "Save…",
                "Go to the message",
                "Copy link to the message",
                "Close"
            ]
        );
    }
}
