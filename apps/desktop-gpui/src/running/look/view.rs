//! How the Look page is drawn: what it will look like on top, then the icon, the colour and
//! the name, and the looks to go back to.

use gpui::{
    AnyElement, Context, Div, ExternalPaths, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::LookPlace;
use yapp_domain::{IconShape, Known as _, MAX_ICON_LETTERS, ProfileColour};
use yapp_protocol::look::LookPageDto;

use super::draft::{Picture, Sent, Shows, Under};
use super::{KEY_CONTEXT, LookPage, PastePicture};
use crate::avatar::{Paint, colour_name, initials};
use crate::blocking::shown_name;
use crate::form;
use crate::paged::find::Findable as _;
use crate::paged::{PAGE_TOP, PINNED, Pinned};
use crate::remote::Remote;
use crate::role_look::{COLOURS, listed};
use crate::running::pages::{LOOK_BANNER, LOOK_COLOUR, LOOK_ICON, LOOK_NAME};
use crate::segmented::{segment, segmented};
use crate::settings::ai_tools::day;
use crate::settings::helper_text;
use crate::theme::Theme;
use crate::ui::button::secondary_button;
use crate::ui::choice::choice;
use crate::ui::in_view::{InView, in_view};
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::problem::{not_yet, outcome};
use crate::ui::save_bar::{SaveBarIds, save_bar};
use crate::ui::waiting::loading;
use crate::workspace_banner::{self, Room, WorkspaceBanner};
use crate::workspace_icon::{Mark, WorkspaceIcon};

/// In a window lower than this, the drawing gives way to the icon alone.
const LOW: f32 = 560.0;

/// The icon in the drawing's rail, on an invite, on the welcome page; and each shape to pick.
const IN_RAIL: f32 = 36.0;
const ON_INVITE: f32 = 40.0;
const ON_WELCOME: f32 = 24.0;
const SHAPE: f32 = 32.0;

/// How wide the drawing's channel list is.
const IN_LIST: f32 = 168.0;

/// How wide the places beside it are.
const ELSEWHERE: f32 = 184.0;

impl Render for LookPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        self.images.set_scale(window.scale_factor());
        self.show_where_to_add(window, cx);
        self.give_back(self.draft.pictures(), cx);
        let name = self.new_name(cx);
        let first = initials(&name);
        self.letters
            .update(cx, |input, cx| input.set_placeholder(first, cx));
        let icon = self.icon(&name, cx);
        let banner = self.banner(window, cx);
        let locked = self.is_locked();
        let look: Vec<AnyElement> = match &self.saved {
            _ if !self.may.look => Vec::new(),
            Remote::Loading => vec![loading("Loading…", &t).small().into_any_element()],
            Remote::Failed(why) => {
                let again = retry_button("look-retry", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx)));
                let again = in_view("look-retry-part", again);
                vec![load_failed(why.clone(), again, &t).into_any_element()]
            }
            Remote::Loaded(_) if locked => vec![
                not_yet(
                    "The server's admins took this workspace's icon and banner away. Nobody here \
                     can choose new ones until they allow it.",
                    &t,
                )
                .into_any_element(),
            ],
            Remote::Loaded(page) => {
                let page = page.clone();
                vec![
                    self.render_icon(&icon, window, cx).into_any_element(),
                    self.render_colours(&icon, cx).into_any_element(),
                    self.render_under(cx).into_any_element(),
                    self.render_ways_back(&page, cx).into_any_element(),
                ]
            }
        };
        let rename = self.may.name.then(|| match self.is_name_locked() {
            true => not_yet(
                "The server's admins chose this workspace's name. Nobody here can change it \
                 until they allow it.",
                &t,
            )
            .into_any_element(),
            false => form::field("Name", &self.name, &t, window, cx).into_any_element(),
        });
        let low = f32::from(window.viewport_size().height) < LOW;
        let mut parts = look;
        // The name goes before the ways back, as it's changed with Save too.
        let at = parts.len().min(3);
        let named = rename.map(|field| {
            let field = div().findable(LOOK_NAME).child(field);
            in_view("look-name-part", field).into_any_element()
        });
        parts.splice(at..at, named);
        let height = self.drawing_height.clone();
        div()
            .on_children_prepainted(move |children, _, _| {
                height.set(
                    children
                        .first()
                        .map_or(px(0.0), |drawing| drawing.size.height),
                );
            })
            .id("look-page")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &PastePicture, _, cx| {
                    this.paste_picture(LookPlace::Icon, cx)
                }),
            )
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.dropped(LookPlace::Icon, paths, cx)
            }))
            .flex()
            .flex_col()
            .gap(Theme::space(5))
            .text_size(px(t.size.small))
            .child(match low {
                true => {
                    let line = in_one_line(&icon, &name);
                    self.drawn("look-drawing-small", &icon, banner.as_ref(), &name)
                        .child(line)
                }
                false => self.render_drawing(&icon, banner.as_ref(), &name),
            })
            .children(parts)
            .when_some(self.note.clone(), |d, note| d.child(outcome(note, &t)))
    }
}

impl LookPage {
    /// The icon as it's being changed.
    fn icon(&mut self, name: &str, cx: &mut Context<Self>) -> WorkspaceIcon {
        let kept = self.shown().kept_picture().and_then(|id| {
            let (client, rt) = (self.client.clone(), self.rt.clone());
            (self.images).picture(id, ON_INVITE, &client, &rt, cx, |page| &mut page.images)
        });
        self.shown().icon(self.workspace, name, kept)
    }

    /// The banner as it's being changed.
    fn banner(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<WorkspaceBanner> {
        let look = self.shown().look(Sent::default());
        let (client, rt) = (self.client.clone(), self.rt.clone());
        let kept = self.banners.show(
            workspace_banner::picture_of(&look),
            (IN_LIST * 2.0, workspace_banner::height(IN_LIST * 2.0)),
            window.scale_factor(),
            (&client, &rt),
            cx,
            |page| &mut page.banners,
        );
        match self.shown().banner_to_send() {
            Some(cut) => Some(WorkspaceBanner::Picture(cut.picture.clone())),
            None => WorkspaceBanner::of(&look, kept),
        }
    }

    // ---- how it will look ----------------------------------------------------------------

    /// The app's window with the workspace open: the icon in the rail, the name over the
    /// channels, and the rest only hinted at. Beside it an invite and the welcome page.
    fn render_drawing(
        &self,
        icon: &WorkspaceIcon,
        banner: Option<&WorkspaceBanner>,
        name: &str,
    ) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let line = |width: f32| div().h(px(8.0)).w(px(width)).rounded_full().bg(c.line);
        let chosen = self.shown().look(Sent::default()).colour;
        let open = match chosen.is_some_and(|colour| colour.is_known()) {
            true => workspace_banner::tint(icon, &t).background,
            false => c.selected,
        };
        let channel = |(width, is_open): (f32, bool)| {
            div()
                .px(Theme::space(1))
                .py(px(7.0))
                .rounded(px(t.radius.sm))
                .when(is_open, |d| d.bg(open))
                .child(line(width))
        };
        // Higher with a banner in it.
        let height = match banner {
            Some(_) => 136.0 + workspace_banner::height(IN_LIST),
            None => 136.0,
        };
        let rail = div()
            .flex_none()
            .px(Theme::space(2))
            .py(Theme::space(3))
            .bg(c.rail)
            .child(
                div()
                    .p(px(2.0))
                    .border_2()
                    .border_color(c.text)
                    .rounded(px(crate::workspace_icon::corner(IN_RAIL) + 4.0))
                    .child(icon.render(IN_RAIL)),
            );
        let list = div()
            .flex_none()
            .w(px(IN_LIST))
            .bg(c.sidebar)
            .flex()
            .flex_col()
            .child(
                div()
                    .p(Theme::space(3))
                    .truncate()
                    .text_size(px(t.size.body))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name.to_owned()),
            )
            .children(banner.map(|banner| {
                let inset = Theme::space(2);
                let room = Room {
                    width: IN_LIST - 2.0 * f32::from(inset),
                    corner: t.radius.sm,
                    into: c.sidebar,
                };
                banner.render(icon, room).mx(inset)
            }))
            .child(
                // Its channels, with the open one on top.
                div()
                    .px(Theme::space(2))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children([(88.0, true), (64.0, false), (104.0, false)].map(channel)),
            );
        let message = |long: f32| {
            div()
                .flex()
                .gap(Theme::space(2))
                .child(div().flex_none().size(px(24.0)).rounded_full().bg(c.line))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(line(56.0))
                        .child(line(long)),
                )
        };
        let messages = div()
            .flex_1()
            .min_w_0()
            .m(px(6.0))
            .p(Theme::space(3))
            .rounded(px(t.radius.sm))
            .bg(c.bg)
            .flex()
            .flex_col()
            .justify_end()
            .gap(Theme::space(3))
            .children([176.0, 128.0].map(message));
        let window = div()
            .flex_1()
            .min_w(px(IN_LIST + 100.0))
            .h(px(height))
            .flex()
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.sidebar)
            .overflow_hidden()
            .child(rail)
            .child(list)
            .child(messages);
        let card = |title: &'static str, size: f32, on_top: Option<Div>| {
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .child(
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(title),
                )
                .child(
                    div()
                        .rounded(px(t.radius.md))
                        .border_1()
                        .border_color(c.line)
                        .bg(c.panel)
                        .children(on_top)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(Theme::space(2))
                                .p(Theme::space(2))
                                .child(icon.render(size))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(name.to_owned()),
                                ),
                        ),
                )
        };
        let on_welcome = banner.map(|banner| {
            // Inside the card's line.
            let room = Room {
                width: ELSEWHERE - 2.0,
                corner: t.radius.md - 1.0,
                into: c.panel,
            };
            (banner.render(icon, room)).debug_selector(|| "look-welcome-banner".to_owned())
        });
        let elsewhere = div()
            .flex_none()
            .w(px(ELSEWHERE))
            .flex()
            .flex_col()
            .justify_between()
            .gap(Theme::space(2))
            .child(card("In an invite", ON_INVITE, None))
            .child(card("On the welcome page", ON_WELCOME, on_welcome));
        self.drawn("look-drawing", icon, banner, name)
            .flex()
            .flex_wrap()
            .gap(Theme::space(4))
            .child(window)
            .child(elsewhere)
    }

    /// The drawing in one line, for the window around the page to keep on top once that has
    /// `scrolled` the drawing itself away. A screen reader has that one still.
    pub(in crate::running) fn pinned(
        &mut self,
        scrolled: Pixels,
        cx: &mut Context<Self>,
    ) -> Pinned {
        let height = self.drawing_height.get();
        let left = Theme::space(PAGE_TOP) + height - scrolled;
        let away = height > px(0.0) && left < height.min(px(PINNED));
        Pinned(away.then(|| {
            let name = self.new_name(cx);
            let icon = self.icon(&name, cx);
            in_one_line(&icon, &name).into_any_element()
        }))
    }

    /// A drawing, which says in words what's on it.
    fn drawn(
        &self,
        id: &'static str,
        icon: &WorkspaceIcon,
        banner: Option<&WorkspaceBanner>,
        name: &str,
    ) -> Stateful<Div> {
        let on = match &icon.mark {
            Mark::Letters(letters) => format!("the letters {letters}"),
            Mark::Emoji(emoji) => {
                let name = yapp_client_core::emoji::get(emoji).map_or(emoji.as_str(), |e| e.name());
                format!("the emoji {name}")
            }
            Mark::Picture(_) => "a picture".to_owned(),
        };
        let colour = colour_name(icon.colour).to_lowercase();
        let under = match banner {
            Some(WorkspaceBanner::Drawn) => ", with a drawn banner",
            Some(WorkspaceBanner::Picture(_) | WorkspaceBanner::Coming) => {
                ", with a picture as its banner"
            }
            None => "",
        };
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .role(Role::Image)
            .aria_label(SharedString::from(format!(
                "How {name} will look: {on} on {colour}{under}"
            )))
    }

    // ---- the icon ------------------------------------------------------------------------

    fn render_icon(
        &self,
        icon: &WorkspaceIcon,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let kinds = Shows::ALL.map(|shows| {
            let id = SharedString::from(format!("look-{}", shows.label().to_lowercase()));
            segment(id, shows.label(), self.draft.shows == shows, &t)
                .on_click(cx.listener(move |this, _, _, cx| this.show(shows, cx)))
        });
        let chosen = match self.draft.shows {
            Shows::Letters => self.render_letters(icon, window, cx),
            Shows::Emoji => self.render_emoji(cx),
            Shows::Picture => self.render_picture(cx),
        };
        part(LOOK_ICON, &t)
            .child(in_view(
                "look-kinds-part",
                segmented("look-icon", "What's on it", &t).children(kinds),
            ))
            .child(chosen)
    }

    fn render_letters(
        &self,
        icon: &WorkspaceIcon,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme;
        let shapes = IconShape::ALL.map(|shape| {
            let one = WorkspaceIcon {
                shape,
                ..icon.clone()
            };
            let word = shape.as_str();
            choice(
                format!("look-shape-{word}"),
                word.to_owned(),
                icon.shape == shape,
                crate::workspace_icon::corner(SHAPE) + 4.0,
                &t,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.pick_shape(shape, cx)))
            .child(one.render(SHAPE))
        });
        column()
            .child(in_view(
                "look-letters-part",
                div()
                    .flex()
                    .items_end()
                    .gap(Theme::space(2))
                    .child(div().w(px(160.0)).child(form::field(
                        "Letters",
                        &self.letters,
                        &t,
                        window,
                        cx,
                    )))
                    .child(
                        secondary_button("look-shuffle", "Shuffle", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.shuffle(cx))),
                    ),
            ))
            .children(self.letters_problem().map(|why| not_yet(why, &t)))
            .child(helper_text(
                format!("Up to {MAX_ICON_LETTERS}. Leave it empty for the first of the name."),
                &t,
            ))
            .child(
                wrapped()
                    .id("look-shapes")
                    .role(Role::RadioGroup)
                    .aria_label("Shape")
                    .children(each_in_view("look-shape-part", shapes)),
            )
    }

    fn render_emoji(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let label = match (&self.picker, &self.draft.emoji) {
            (Some(_), _) => "Close the emoji",
            (None, Some(_)) => "Pick another emoji…",
            (None, None) => "Pick an emoji…",
        };
        let open = self.picker.as_ref().map(|(picker, _)| picker.clone());
        column()
            .child(in_view(
                "look-emoji-part",
                div().flex().child(
                    secondary_button("look-emoji-pick", label, &t)
                        .track_focus(&self.emoji_button)
                        .aria_expanded(open.is_some())
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_emoji(window, cx))),
                ),
            ))
            .children(open.map(|picker| in_view("look-picker-part", picker)))
    }

    fn render_picture(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        column()
            .child(self.picture_buttons(LookPlace::Icon, self.draft.picture.as_ref(), cx))
            .child(helper_text(
                "Or drop one on this page. PNG, JPEG, GIF or WebP, up to 20 MB. The middle is \
                 kept, standing still, and nothing about where or when it was taken goes along.",
                &t,
            ))
    }

    // ---- the colour ----------------------------------------------------------------------

    fn render_colours(&self, icon: &WorkspaceIcon, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let colours = COLOURS.map(|colour| {
            swatch("look-colour", colour, icon.colour == colour, &t)
                .on_click(cx.listener(move |this, _, _, cx| this.pick_colour(colour, cx)))
        });
        part(LOOK_COLOUR, &t).child(
            wrapped()
                .id("look-colours")
                .role(Role::RadioGroup)
                .aria_label("Which colour")
                .children(each_in_view("look-colour-part", colours)),
        )
    }

    // ---- under the name -------------------------------------------------------------------

    fn render_under(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let kinds = Under::ALL.map(|under| {
            let id = SharedString::from(format!("look-banner-{}", under.label().to_lowercase()));
            segment(id, under.label(), self.draft.under == under, &t)
                .on_click(cx.listener(move |this, _, _, cx| this.put_under(under, cx)))
        });
        let says = match self.draft.under {
            Under::Nothing => "Under the name, on top of the channels.",
            Under::Drawn => "Made from the icon's shape and colour.",
            Under::Picture => {
                "Or drop one here. PNG, JPEG, GIF or WebP, up to 20 MB. It's three times as wide \
                 as it's high: the middle is kept, standing still, and its lower edge fades away."
            }
        };
        let picture = (self.draft.under == Under::Picture)
            .then(|| self.picture_buttons(LookPlace::Banner, self.draft.banner.as_ref(), cx));
        part(LOOK_BANNER, &t)
            // Before the page around it takes it for the icon.
            .on_action(cx.listener(|this, _: &PastePicture, _, cx| {
                this.paste_picture(LookPlace::Banner, cx)
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.dropped(LookPlace::Banner, paths, cx)
            }))
            .child(in_view(
                "look-banner-kinds-part",
                segmented("look-banner", "What's under the name", &t).children(kinds),
            ))
            .children(picture)
            .child(helper_text(says, &t))
    }

    /// The ways to pick the picture at `place`, where `now` is.
    fn picture_buttons(
        &self,
        place: LookPlace,
        now: Option<&Picture>,
        cx: &mut Context<Self>,
    ) -> InView {
        let t = self.theme;
        let choose = match (self.cutting == Some(place), now) {
            (true, _) => "Getting it ready…",
            (false, Some(_)) => "Choose another…",
            (false, None) => "Choose a picture…",
        };
        let (part, choose_id, paste_id) = match place {
            LookPlace::Icon => (
                "look-picture-part",
                "look-picture-choose",
                "look-picture-paste",
            ),
            LookPlace::Banner => (
                "look-banner-part",
                "look-banner-choose",
                "look-banner-paste",
            ),
        };
        in_view(
            part,
            wrapped()
                .child(
                    secondary_button(choose_id, choose, &t)
                        .when(place == LookPlace::Icon, |d| {
                            d.track_focus(&self.picture_button)
                        })
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.choose_picture(place, cx)),
                        ),
                )
                .child(
                    secondary_button(paste_id, "Paste", &t)
                        .on_click(cx.listener(move |this, _, _, cx| this.paste_picture(place, cx))),
                ),
        )
    }

    // ---- the looks to go back to ---------------------------------------------------------

    fn render_ways_back(&self, page: &LookPageDto, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let who = page.changed_by.as_ref().zip(page.changed_at);
        let changed = who.map(|(who, at)| {
            let line = format!("{} changed it on {}.", shown_name(who), day(&self.tz, at));
            helper_text(line, &t)
        });
        // Changes that aren't saved would be lost.
        let back = page.last.as_ref().filter(|_| self.unsaved(cx).is_empty());
        let until = back.map(|last| {
            let until = day(&self.tz, last.until);
            helper_text(
                format!("The look before this one is kept until {until}."),
                &t,
            )
        });
        let back = back.map(|_| {
            secondary_button("look-put-back", "Put back the last look", &t)
                .on_click(cx.listener(|this, _, _, cx| this.put_back(cx)))
        });
        let name_stays = back.is_some().then(|| {
            let says = "The name stays as it is.";
            helper_text(says, &t).id("look-name-stays")
        });
        let nobodys = self.draft.look(Sent::default());
        let made_up = nobodys.colour.is_none()
            && nobodys.shape.is_none()
            && nobodys.icon == yapp_protocol::look::IconDto::Name
            && self.draft.to_send().is_none();
        let make_up = (!made_up).then(|| {
            secondary_button("look-make-up", "Use the made-up one", &t)
                .on_click(cx.listener(|this, _, _, cx| this.make_up(cx)))
        });
        column().children(changed).children(until).child(in_view(
            "look-ways-back-part",
            wrapped()
                .children(back)
                .children(name_stays)
                .children(make_up),
        ))
    }

    /// The bar for what isn't saved, for the window around it to pin at the bottom.
    pub(crate) fn save_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let changes = self.unsaved(cx);
        if changes.is_empty() {
            return None;
        }
        let changed = format!("You changed {}.", listed(&changes));
        let summary = match (self.busy, self.changed_too(cx)) {
            (true, _) => "Saving…".to_owned(),
            (false, Some(too)) => format!("{changed} {too}"),
            (false, None) => changed,
        };
        let ids = SaveBarIds {
            undo: "look-undo",
            save: "look-save",
        };
        let undo = cx.listener(|this, _, window, cx| {
            this.undo(cx);
            window.focus(&this.focus, cx);
        });
        let save = cx.listener(|this, _, window, cx| {
            this.save(cx);
            window.focus(&this.focus, cx);
        });
        Some(save_bar(ids, summary, self.busy, undo, save, &self.theme).into_any_element())
    }

    pub(crate) fn save_by_key(&mut self, cx: &mut Context<Self>) {
        self.save(cx);
    }
}

// ---- small parts -----------------------------------------------------------------------

fn column() -> Div {
    div().flex().flex_col().gap(Theme::space(2))
}

/// `choices`, each brought into view by itself: in a low window not all of them fit.
fn each_in_view<const N: usize>(
    part: &'static str,
    choices: [Stateful<Div>; N],
) -> impl Iterator<Item = InView> {
    let choices = choices.into_iter().enumerate();
    choices.map(move |(at, choice)| in_view((part, at), choice))
}

/// The icon and the name beside each other.
fn in_one_line(icon: &WorkspaceIcon, name: &str) -> Div {
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(Theme::space(3))
        .child(icon.render(IN_RAIL))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(name.to_owned()),
        )
}

fn wrapped() -> Div {
    div().flex().flex_wrap().items_center().gap(px(6.0))
}

/// A part of the page called `name`, which searching the pages finds.
fn part(name: &'static str, t: &Theme) -> Stateful<Div> {
    let part = column().id(name).role(Role::Group).aria_label(name);
    part.findable(name).child(
        div()
            .text_size(px(t.size.small))
            .font_weight(FontWeight::MEDIUM)
            .child(name),
    )
}

/// A colour to choose.
fn swatch(of: &'static str, colour: ProfileColour, chosen: bool, t: &Theme) -> Stateful<Div> {
    const SIZE: f32 = 24.0;
    let name = colour_name(colour);
    let fill = Paint::chosen(Some(colour)).map(Paint::fill);
    let id = format!("{of}-{}", name.to_lowercase());
    choice(id, name.to_owned(), chosen, SIZE / 2.0 + 4.0, t).child(
        div()
            .size(px(SIZE))
            .rounded_full()
            .bg(fill.unwrap_or(t.colors.muted)),
    )
}
