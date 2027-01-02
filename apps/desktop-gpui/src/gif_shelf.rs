//! The picker's GIFs tab (M1.5 slice 6): GIFs trending now, your favorites, the ones
//! you sent lately, or a search, from the server's GIF provider; click one to put it in
//! the message you're writing (see `draft_gif.rs`), or its star to keep it as a favorite. It has its own search box, as its results come
//! from elsewhere and are never mixed with emoji or stickers (the provider's terms), and
//! it names the provider. GIFs sit in two columns at their own shape; the next page
//! loads as you scroll near the end. The arrows walk them (`gif_shelf/keyboard.rs`).

mod keyboard;

use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    Img, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_protocol::http::{GifDto, GifPageDto};

use crate::attachments::{IMAGE_MAX_H, IMAGE_MAX_W, fit_within};
use crate::gif_images::{GifImage, GifImages};
use crate::gif_library::GifLibrary;
use crate::gif_play;
use crate::keys;
use crate::moving_picture::moving_picture;
use crate::remote::Remote;
use crate::shell::Shell;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::gliding::{Look, here, pill, words};
use crate::ui::grid::Grid;
use crate::ui::note::note;
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::tabs::Tabs;
use crate::ui::tooltip::Tips as _;
use crate::ui::waiting::loading;

pub(crate) use keyboard::{SendGif, StarGif};

/// How long typing pauses before the search goes out.
const SEARCH_AFTER: Duration = Duration::from_millis(350);
/// A column's width, the gap between GIFs, and how short or tall one may be drawn.
const COLUMN_W: f32 = 157.0;
const GAP: f32 = 6.0;
const MIN_H: f32 = 70.0;
const MAX_H: f32 = 260.0;
/// The next page loads once the end is this near.
const LOAD_WITHIN: f32 = 300.0;

pub enum GifEvent {
    /// A GIF was picked; found by `query` (none from trending).
    Picked {
        gif: GifDto,
        query: Option<String>,
        /// Send it at once, not when the message is.
        send: bool,
    },
    Dismiss,
}

/// Which GIFs show while nothing is searched for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Trending,
    Favorites,
    Recent,
}

/// A page of GIFs or more from the provider, and where the next one starts.
struct Fetched {
    provider: String,
    gifs: Vec<GifDto>,
    next_page: Option<u32>,
}

/// Where each GIF goes in two columns `width` wide, keeping its shape (between
/// [`MIN_H`] and [`MAX_H`] tall): under the shorter column, so they end up even.
/// Returns each column's GIFs as (index, height).
pub(crate) fn columns(sizes: &[(u32, u32)], width: f32) -> [Vec<(usize, f32)>; 2] {
    let mut cols: [Vec<(usize, f32)>; 2] = [Vec::new(), Vec::new()];
    let mut heights = [0.0_f32; 2];
    for (i, (w, h)) in sizes.iter().enumerate() {
        let tall = (width * (*h).max(1) as f32 / (*w).max(1) as f32).clamp(MIN_H, MAX_H);
        let col = usize::from(heights[1] < heights[0]);
        cols[col].push((i, tall.round()));
        heights[col] += tall + GAP;
    }
    cols
}

pub struct GifShelf {
    client: ClientHandle,
    rt: crate::job::Jobs,
    theme: Theme,
    images: Entity<GifImages>,
    library: Entity<GifLibrary>,
    input: Entity<TextInput>,
    section: Section,
    /// GIFs sent lately, as of opening (or of switching to them).
    recent: Vec<GifDto>,
    /// The search the fetched GIFs are for; empty for trending.
    query: String,
    /// `None` inside: this server has no GIF search.
    fetched: Remote<Option<Fetched>>,
    loading_more: bool,
    scroll: ScrollHandle,
    /// The GIFs shown.
    grid: Grid,
    sections: Tabs,
    /// The page being fetched, and the pause before a search; replacing either cancels
    /// the older one, so a slow answer can't overwrite a newer one.
    load: Option<Task<()>>,
    wait: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<GifEvent> for GifShelf {}

impl Focusable for GifShelf {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl GifShelf {
    pub fn new(
        client: ClientHandle,
        rt: crate::job::Jobs,
        theme: Theme,
        images: Entity<GifImages>,
        library: Entity<GifLibrary>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input =
            cx.new(|cx| TextInput::new("Search GIFs", crate::shell::input_colors(&theme), cx));
        let subs = vec![
            cx.subscribe(&input, |this, _, _: &Changed, cx| this.typed(cx)),
            cx.subscribe_in(&input, window, |this, _, _: &Submit, window, cx| {
                this.search_or_enter(window, cx)
            }),
            cx.subscribe(&input, |_, _, _: &Cancel, cx| cx.emit(GifEvent::Dismiss)),
            cx.observe(&images, |_, _, cx| cx.notify()),
            cx.observe(&library, |_, _, cx| cx.notify()),
        ];
        let recent = library.read(cx).recent();
        let scroll = ScrollHandle::new();
        let mut shelf = GifShelf {
            client,
            rt,
            theme,
            images,
            library,
            input,
            section: Section::Trending,
            recent,
            query: String::new(),
            fetched: Remote::Loading,
            loading_more: false,
            grid: Grid::new(scroll.clone(), cx),
            sections: Tabs::new(cx),
            scroll,
            load: None,
            wait: None,
            _subs: subs,
        };
        shelf.load_first(cx);
        shelf
    }

    fn searching(&self) -> bool {
        !self.query.is_empty()
    }

    /// Search once typing pauses; straight back to trending when the box is emptied.
    fn typed(&mut self, cx: &mut Context<Self>) {
        if self.input.read(cx).text().trim().is_empty() {
            self.wait = None;
            return self.load_first(cx);
        }
        self.wait = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_AFTER).await;
            let _ = this.update(cx, |this, cx| this.load_first(cx));
        }));
    }

    /// The first page for what's in the box (trending when it's empty).
    fn load_first(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).text().trim().to_owned();
        if query == self.query && matches!(self.fetched, Remote::Loaded(_)) {
            return;
        }
        self.query = query;
        self.fetched = Remote::Loading;
        self.loading_more = false;
        self.back_to_top();
        self.fetch(1, cx);
        cx.notify();
    }

    fn show(&mut self, section: Section, cx: &mut Context<Self>) {
        self.section = section;
        if section == Section::Recent {
            self.recent = self.library.read(cx).recent();
        }
        self.back_to_top();
        cx.notify();
    }

    /// Other GIFs show: from the first.
    fn back_to_top(&mut self) {
        self.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        self.grid.begin();
    }

    /// Near the end of fetched GIFs: the next page, if there is one.
    fn load_more_if_near_end(&mut self, cx: &mut Context<Self>) {
        let fetching = self.searching() || self.section == Section::Trending;
        let (offset, max) = (self.scroll.offset().y, self.scroll.max_offset().y);
        if fetching && -offset >= max - px(LOAD_WITHIN) {
            self.load_more(cx);
        }
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Remote::Loaded(Some(Fetched {
            next_page: Some(page),
            ..
        })) = self.fetched
        else {
            return;
        };
        if !self.loading_more {
            self.loading_more = true;
            self.fetch(page, cx);
            cx.notify();
        }
    }

    fn fetch(&mut self, page: u32, cx: &mut Context<Self>) {
        let (client, query) = (self.client.clone(), self.query.clone());
        let job = self.rt.spawn(async move {
            match query.is_empty() {
                true => client.trending_gifs(page).await,
                false => client.search_gifs(&query, page).await,
            }
        });
        self.load = Some(cx.spawn(async move |this, cx| {
            let answer = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.arrived(page, answer, cx);
                cx.notify();
            });
        }));
    }

    fn arrived(&mut self, page: u32, answer: Remote<Option<GifPageDto>>, cx: &mut Context<Self>) {
        self.loading_more = false;
        let answer = match answer {
            Remote::Loaded(Some(p)) => p,
            Remote::Loaded(None) => return self.fetched = Remote::Loaded(None),
            // A failed next page keeps what's shown.
            Remote::Failed(_) | Remote::Loading if page > 1 => return,
            Remote::Failed(e) => return self.fetched = Remote::Failed(e),
            Remote::Loading => return,
        };
        let placeholder = format!("Search {}", answer.provider);
        self.input
            .update(cx, |input, cx| input.set_placeholder(placeholder, cx));
        match (&mut self.fetched, page) {
            (Remote::Loaded(Some(fetched)), p) if p > 1 => {
                fetched.gifs.extend(answer.gifs);
                fetched.next_page = answer.next_page;
            }
            _ => {
                self.fetched = Remote::Loaded(Some(Fetched {
                    provider: answer.provider,
                    gifs: answer.gifs,
                    next_page: answer.next_page,
                }))
            }
        }
    }

    fn pick(&mut self, gif: GifDto, send: bool, cx: &mut Context<Self>) {
        let query = self.searching().then(|| self.query.clone());
        cx.emit(GifEvent::Picked { gif, query, send });
    }

    /// The GIFs to show, or why there are none.
    fn shown(&self, cx: &gpui::App) -> Result<Vec<GifDto>, String> {
        let fetched = || match &self.fetched {
            Remote::Loading => Err("Loading…".to_owned()),
            Remote::Failed(e) => Err(e.clone()),
            Remote::Loaded(None) => Err(UNAVAILABLE.to_owned()),
            Remote::Loaded(Some(f)) if f.gifs.is_empty() => Err("No GIFs found.".to_owned()),
            Remote::Loaded(Some(f)) => Ok(f.gifs.clone()),
        };
        // Without GIF search here, none can be sent: not even favorites.
        if matches!(self.fetched, Remote::Loaded(None)) {
            return Err(UNAVAILABLE.to_owned());
        }
        match (self.searching(), self.section) {
            (true, _) | (false, Section::Trending) => fetched(),
            (false, Section::Favorites) => match self.library.read(cx).favorites() {
                [] => Err("No favorites yet: star a GIF to keep it here.".to_owned()),
                list => Ok(list.to_vec()),
            },
            (false, Section::Recent) => match self.recent.as_slice() {
                [] => Err("GIFs you send show up here.".to_owned()),
                list => Ok(list.to_vec()),
            },
        }
    }

    fn render_cell(
        &mut self,
        i: usize,
        gif: &GifDto,
        height: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let image = self
            .images
            .update(cx, |images, cx| images.get(&gif.preview, cx));
        let favorite = self.library.read(cx).is_favorite(gif);
        let title = match gif.title.trim() {
            "" => "GIF",
            title => title,
        };
        let label: SharedString = match favorite {
            true => format!("{title}, starred").into(),
            false => title.to_owned().into(),
        };
        let (picked, starred) = (gif.clone(), gif.clone());
        let group = SharedString::from(format!("gif-cell-{i}"));
        let cell = div()
            .id(("gif", i))
            .group(group.clone())
            .role(Role::Button)
            .aria_label(label)
            .relative()
            .w(px(COLUMN_W))
            .h(px(height))
            .rounded(px(t.radius.sm))
            .overflow_hidden()
            .bg(c.hover)
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .hover(|s| s.border_color(c.text))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(picked.clone(), false, cx)))
            .child(gif_face(image, ("gif-img", i), &t))
            .child(
                star(("gif-star", i), favorite, StarShown::Always, group, &t)
                    // The grid is one stop; ⌘S does this in it.
                    .tab_stop(false)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.library.update(cx, |l, cx| l.toggle(&starred, cx));
                    })),
            );
        self.grid.cell(i, cell, window, &t).into_any_element()
    }

    fn render_sections(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        const SECTIONS: [(Section, &str); 3] = [
            (Section::Trending, "Trending"),
            (Section::Favorites, "Favorites"),
            (Section::Recent, "Recent"),
        ];
        let tabs = SECTIONS.iter().enumerate().map(|(i, &(section, name))| {
            let active = self.section == section;
            let tab = div().id(("gif-section", i)).aria_label(name);
            self.sections
                .tab(tab, active, window, &t)
                .px(Theme::space(2))
                .py(px(2.0))
                .rounded(px(t.radius.sm))
                .text_size(px(t.size.caption))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if active { c.accent_text } else { c.muted })
                .when(active, |d| d.child(here()))
                .cursor_pointer()
                .when(!active, |d| d.hover(|s| s.bg(c.hover)))
                .child(words(name, active, [c.muted, c.accent_text]))
                .on_click(cx.listener(move |this, _, _, cx| this.show(section, cx)))
        });
        let tabs: Vec<_> = tabs.collect();
        let at = SECTIONS.iter().position(|(s, _)| *s == self.section);
        let row = div().id("gif-sections").role(Role::TabList);
        let shelf = cx.weak_entity();
        self.sections
            .row(
                row,
                at.unwrap_or(0),
                SECTIONS.len(),
                window,
                move |i, _, cx| {
                    let _ = shelf.update(cx, |this, cx| this.show(SECTIONS[i].0, cx));
                },
            )
            .aria_label("GIFs")
            .child(pill(Look::new(c.accent_pill, t.radius.sm)))
            .flex()
            .gap(px(2.0))
            .px(Theme::space(2))
            .pt(Theme::space(2))
            .children(tabs)
    }
}

const UNAVAILABLE: &str = "This server doesn't offer GIF search.";

/// A GIF's image as far as it has got.
pub(crate) fn gif_face(image: GifImage, id: impl Into<gpui::ElementId>, t: &Theme) -> AnyElement {
    match image {
        GifImage::Ready(image) => moving_picture(id, image, Img::size_full).into_any_element(),
        GifImage::Loading => div().into_any_element(),
        GifImage::Failed => div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(t.size.caption))
            .text_color(t.colors.muted)
            .child("Couldn't load")
            .into_any_element(),
    }
}

/// Where an unstarred GIF shows its star.
#[derive(Clone, Copy)]
enum StarShown {
    /// Faintly, always: the picker, where starring is what the Favorites tab asks for.
    Always,
    /// Only while the pointer is over the GIF: in messages, so they stay clean.
    OnHover,
}

/// A GIF's favorite star, in its top corner: filled on a favorite; on the others shown
/// as `shown` says, and in full while the pointer is over the GIF (`group`).
fn star(
    id: impl Into<gpui::ElementId>,
    favorite: bool,
    shown: StarShown,
    group: SharedString,
    t: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    let label = if favorite {
        "Remove from favorites"
    } else {
        "Add to favorites"
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .map(reachable)
        .absolute()
        .top(px(4.0))
        .right(px(4.0))
        .size(px(24.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(t.radius.sm))
        .bg(gpui::black().opacity(0.55))
        .text_size(px(14.0))
        .text_color(if favorite { c.accent } else { gpui::white() })
        .cursor_pointer()
        .tip(crate::ui::tooltip::Tooltip::builder(label, *t))
        .when(!favorite, |d| match shown {
            StarShown::Always => d
                .opacity(0.6)
                .group_hover(group, |s| s.opacity(1.0))
                .focus_visible(|s| s.opacity(1.0)),
            StarShown::OnHover => d
                .invisible()
                .group_hover(group, |s| s.visible())
                .focus_visible(|s| s.visible()),
        })
        .child(if favorite { "★" } else { "☆" })
}

impl Render for GifShelf {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let shown = self.shown(cx);
        let (gifs, message) = match shown {
            Ok(gifs) => (gifs, None),
            Err(why) => (Vec::new(), Some(why)),
        };
        self.grid.holds(gifs.len());
        let sizes: Vec<(u32, u32)> = gifs
            .iter()
            .map(|g| (g.preview.width, g.preview.height))
            .collect();
        let cols: Vec<AnyElement> = columns(&sizes, COLUMN_W)
            .into_iter()
            .map(|col| {
                let cells: Vec<AnyElement> = col
                    .into_iter()
                    .map(|(i, h)| self.render_cell(i, &gifs[i], h, window, cx))
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(GAP))
                    .children(cells)
                    .into_any_element()
            })
            .collect();
        let fetching = self.searching() || self.section == Section::Trending;
        let more =
            fetching && matches!(&self.fetched, Remote::Loaded(Some(f)) if f.next_page.is_some());
        let provider = match &self.fetched {
            Remote::Loaded(Some(f)) => Some(f.provider.clone()),
            _ => None,
        };
        let sections = (!self.searching()).then(|| self.render_sections(window, cx));
        let grid = self.grid.frame(
            div()
                .id("gif-grid")
                .aria_label("GIFs")
                .aria_description(keys::spoken(&[keys::PICK, keys::SEND_GIF, keys::STAR_GIF])),
            window,
            cx.listener(Self::grid_key),
        );
        div()
            .key_context("Gifs")
            .on_action(cx.listener(Self::send_lit))
            .on_action(cx.listener(Self::star_lit))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .text_size(px(t.size.body))
            .child(
                div()
                    .px(Theme::space(3))
                    .py(Theme::space(2))
                    .border_b_1()
                    .border_color(c.line)
                    .child(self.input.clone()),
            )
            .children(sections)
            .child(
                div()
                    .id("gif-body")
                    .flex_1()
                    .min_h_0()
                    .on_scroll(cx.listener(|this, _, _, cx| this.load_more_if_near_end(cx)))
                    .px(Theme::space(2))
                    .py(Theme::space(2))
                    .flex()
                    .flex_col()
                    .gap(px(GAP))
                    .children(message.map(|text| {
                        let failed = matches!(&self.fetched, Remote::Failed(e) if *e == text);
                        let line = match failed {
                            true => problem(text, &t).text_color(c.muted),
                            false if matches!(self.fetched, Remote::Loading) => {
                                div().id("gifs-loading").child(loading(text, &t))
                            }
                            false => note(text, &t),
                        };
                        line.px(Theme::space(1)).text_size(px(t.size.caption))
                    }))
                    .child(grid.flex().gap(px(GAP)).children(cols))
                    .when(more, |d| {
                        let label = if self.loading_more {
                            "Loading…"
                        } else {
                            "More"
                        };
                        d.child(
                            div().px(Theme::space(1)).child(
                                crate::form::link("gif-more", label, c.accent_text, &t)
                                    .on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
                            ),
                        )
                    })
                    .scrolls_with(&self.scroll, &t)
                    .on_moved(cx, Self::load_more_if_near_end),
            )
            .children(provider.map(|p| {
                div()
                    .px(Theme::space(3))
                    .py(Theme::space(1))
                    .border_t_1()
                    .border_color(c.line)
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(format!("Powered by {p}"))
            }))
    }
}

impl Shell {
    /// The GIFs the composer can send in the open channel. `None` with no channel open.
    pub(crate) fn gif_shelf(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<GifShelf>> {
        self.channel?;
        let (client, rt, theme) = (self.client.clone(), self.rt.clone(), self.theme);
        let (images, library) = (self.gif_images.clone(), self.gif_library.clone());
        Some(cx.new(|cx| GifShelf::new(client, rt, theme, images, library, window, cx)))
    }

    /// A message's GIF at its preview's size (at most an inline image's), playing as it's
    /// done here (`gif_play.rs`), with its favorite star; it holds still while the system
    /// asks for less motion.
    pub(crate) fn render_gif(
        &mut self,
        gif: &GifDto,
        local_id: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let file = &gif.preview;
        let (w, h) = fit_within(file.width, file.height, IMAGE_MAX_W, IMAGE_MAX_H);
        let image = self
            .gif_images
            .update(cx, |images, cx| images.get(file, cx));
        let favorite = self.gif_library.read(cx).is_favorite(gif);
        let group = SharedString::from(format!("gif-msg-{local_id}"));
        let starred = gif.clone();
        let (face, play) = match image {
            GifImage::Ready(image) => {
                let source = gif_play::Source::Held(image);
                self.render_picture(gif_play::Which::Gif(local_id), source, "the GIF", cx)
            }
            image => (gif_face(image, ("gif-msg-img", local_id as u64), &t), None),
        };
        div()
            .pt(Theme::space(1))
            .child(
                div()
                    .group(group.clone())
                    .relative()
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(t.radius.md))
                    .overflow_hidden()
                    .bg(c.hover)
                    .child(face)
                    .children(play)
                    .child(
                        star(
                            ("gif-msg-star", local_id as u64),
                            favorite,
                            StarShown::OnHover,
                            group,
                            &t,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.gif_library.update(cx, |l, cx| l.toggle(&starred, cx));
                        })),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use yapp_protocol::http::GifFileDto;

    use super::*;

    /// A GIF called `title`, in the shape given. Its files are on a port nobody answers.
    pub(crate) fn gif(title: &str, width: u32, height: u32) -> GifDto {
        let file = GifFileDto {
            url: format!("http://127.0.0.1:9/{title}"),
            width,
            height,
            size: 1,
        };
        GifDto {
            id: title.to_owned(),
            title: title.to_owned(),
            preview: file.clone(),
            full: file.clone(),
            still: file,
        }
    }

    impl GifShelf {
        /// The provider answered with `gifs`, and there is another page or not.
        pub(crate) fn pretend_found(
            &mut self,
            gifs: Vec<GifDto>,
            next_page: Option<u32>,
            cx: &mut Context<Self>,
        ) {
            self.load = None;
            let page = GifPageDto {
                provider: "Tests".into(),
                gifs,
                next_page,
            };
            self.arrived(1, Remote::Loaded(Some(page)), cx);
            cx.notify();
        }

        /// The provider couldn't be asked.
        pub(crate) fn pretend_failed(&mut self, why: &str, cx: &mut Context<Self>) {
            self.load = None;
            self.arrived(1, Remote::Failed(why.into()), cx);
            cx.notify();
        }

        /// What's in the search box.
        pub(crate) fn search_text(&self, cx: &gpui::App) -> String {
            self.input.read(cx).text().to_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gifs_keep_their_shape_and_go_under_the_shorter_column() {
        // Square, tall, square, wide: the third goes left (shorter), the fourth right.
        let cols = columns(&[(100, 100), (100, 200), (100, 100), (200, 100)], 100.0);
        assert_eq!(cols[0], [(0, 100.0), (2, 100.0)]);
        assert_eq!(cols[1], [(1, 200.0), (3, MIN_H)]);
        let extreme = columns(&[(10, 1000), (1000, 1)], 100.0);
        assert_eq!(
            (extreme[0][0].1, extreme[1][0].1),
            (MAX_H, MIN_H),
            "kept within bounds"
        );
    }
}
