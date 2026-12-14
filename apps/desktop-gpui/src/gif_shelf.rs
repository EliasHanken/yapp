//! The picker's GIFs tab (M1.5 slice 6): GIFs trending now, or a search, from the
//! server's GIF provider; click one to send it. It has its own search box, as its
//! results come from elsewhere and are never mixed with emoji or stickers (the
//! provider's terms), and it names the provider. "More" loads the next page.

use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, Render, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription,
    Task, Window, div, img, prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_protocol::http::{GifDto, GifPageDto};

use crate::attachments::{IMAGE_MAX_H, IMAGE_MAX_W, fit_within};
use crate::errors;
use crate::gif_images::{GifImage, GifImages};
use crate::remote::Remote;
use crate::shell::Shell;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;

/// How long typing pauses before the search goes out.
const SEARCH_AFTER: Duration = Duration::from_millis(350);
const CELL_W: f32 = 155.0;
const CELL_H: f32 = 110.0;

pub enum GifEvent {
    /// A GIF was picked, to send; found by `query` (none from trending).
    Picked {
        gif: GifDto,
        query: Option<String>,
    },
    Dismiss,
}

/// What the tab shows: a page of GIFs or more, and where the next one starts.
struct Shown {
    provider: String,
    gifs: Vec<GifDto>,
    next_page: Option<u32>,
}

pub struct GifShelf {
    client: ClientHandle,
    rt: tokio::runtime::Handle,
    theme: Theme,
    images: Entity<GifImages>,
    input: Entity<TextInput>,
    /// The search the shown GIFs are for; empty for trending.
    query: String,
    /// `None` inside: this server has no GIF search.
    shown: Remote<Option<Shown>>,
    loading_more: bool,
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
        rt: tokio::runtime::Handle,
        theme: Theme,
        images: Entity<GifImages>,
        cx: &mut Context<Self>,
    ) -> Self {
        let input =
            cx.new(|cx| TextInput::new("Search GIFs", crate::shell::input_colors(&theme), cx));
        let subs = vec![
            cx.subscribe(&input, |this, _, _: &Changed, cx| this.typed(cx)),
            cx.subscribe(&input, |this, _, _: &Submit, cx| {
                this.wait = None;
                this.load_first(cx);
            }),
            cx.subscribe(&input, |_, _, _: &Cancel, cx| cx.emit(GifEvent::Dismiss)),
            cx.observe(&images, |_, _, cx| cx.notify()),
        ];
        let mut shelf = GifShelf {
            client,
            rt,
            theme,
            images,
            input,
            query: String::new(),
            shown: Remote::Loading,
            loading_more: false,
            load: None,
            wait: None,
            _subs: subs,
        };
        shelf.load_first(cx);
        shelf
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
        if query == self.query && matches!(self.shown, Remote::Loaded(_)) {
            return;
        }
        self.query = query;
        self.shown = Remote::Loading;
        self.fetch(1, cx);
        cx.notify();
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Remote::Loaded(Some(Shown {
            next_page: Some(page),
            ..
        })) = self.shown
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
            Remote::Loaded(None) => return self.shown = Remote::Loaded(None),
            // A failed "More" keeps what's shown.
            Remote::Failed(_) | Remote::Loading if page > 1 => return,
            Remote::Failed(e) => return self.shown = Remote::Failed(e),
            Remote::Loading => return,
        };
        let placeholder = format!("Search {}", answer.provider);
        self.input
            .update(cx, |input, cx| input.set_placeholder(placeholder, cx));
        match (&mut self.shown, page) {
            (Remote::Loaded(Some(shown)), p) if p > 1 => {
                shown.gifs.extend(answer.gifs);
                shown.next_page = answer.next_page;
            }
            _ => {
                self.shown = Remote::Loaded(Some(Shown {
                    provider: answer.provider,
                    gifs: answer.gifs,
                    next_page: answer.next_page,
                }))
            }
        }
    }

    fn pick(&mut self, gif: GifDto, cx: &mut Context<Self>) {
        let query = (!self.query.is_empty()).then(|| self.query.clone());
        cx.emit(GifEvent::Picked { gif, query });
    }

    fn render_cell(&mut self, i: usize, gif: &GifDto, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let image = self
            .images
            .update(cx, |images, cx| images.get(&gif.preview, cx));
        let label: SharedString = match gif.title.trim() {
            "" => "GIF".into(),
            title => title.to_owned().into(),
        };
        let picked = gif.clone();
        div()
            .id(("gif", i))
            .role(Role::Button)
            .aria_label(label)
            .tab_stop(true)
            .w(px(CELL_W))
            .h(px(CELL_H))
            .rounded(px(t.radius.sm))
            .overflow_hidden()
            .bg(c.surface_hover)
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .hover(|s| s.border_color(c.accent))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(picked.clone(), cx)))
            .map(|d| match image {
                // An id lets an animated image play (GPUI keeps its frame there).
                GifImage::Ready(image) => d.child(
                    img(image)
                        .id(("gif-img", i))
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                ),
                GifImage::Loading => d,
                GifImage::Failed => d
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(t.size.caption))
                    .text_color(c.ink_muted)
                    .child("Couldn't load"),
            })
    }
}

impl Render for GifShelf {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let note = |text: String| {
            div()
                .px(Theme::space(3))
                .py(Theme::space(2))
                .text_size(px(t.size.caption))
                .text_color(c.ink_muted)
                .child(text)
        };
        let (cells, more, provider, message) = match &self.shown {
            Remote::Loading => (Vec::new(), false, None, Some("Loading…".to_owned())),
            Remote::Failed(e) => (Vec::new(), false, None, Some(e.clone())),
            Remote::Loaded(None) => (
                Vec::new(),
                false,
                None,
                Some("This server doesn't offer GIF search.".to_owned()),
            ),
            Remote::Loaded(Some(shown)) => {
                let gifs = shown.gifs.clone();
                let empty = gifs.is_empty().then(|| "No GIFs found.".to_owned());
                let (more, provider) = (shown.next_page.is_some(), shown.provider.clone());
                let cells: Vec<_> = gifs
                    .iter()
                    .enumerate()
                    .map(|(i, g)| self.render_cell(i, g, cx).into_any_element())
                    .collect();
                (cells, more, Some(provider), empty)
            }
        };
        let heading = if self.query.is_empty() {
            "Trending"
        } else {
            "Matches"
        };
        div()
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
            .child(
                div()
                    .id("gif-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(Theme::space(3))
                            .pt(Theme::space(2))
                            .text_size(px(t.size.caption))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.ink_muted)
                            .child(heading),
                    )
                    .children(message.map(note))
                    .child(
                        div()
                            .id("gif-grid")
                            .role(Role::Grid)
                            .aria_label("GIFs")
                            .px(Theme::space(2))
                            .py(Theme::space(1))
                            .flex()
                            .flex_wrap()
                            .gap(px(6.0))
                            .children(cells),
                    )
                    .when(more, |d| {
                        let label = if self.loading_more {
                            "Loading…"
                        } else {
                            "More"
                        };
                        d.child(
                            div().px(Theme::space(3)).pb(Theme::space(2)).child(
                                crate::form::link("gif-more", label, c.accent, &t)
                                    .on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
                            ),
                        )
                    }),
            )
            .children(provider.map(|p| {
                div()
                    .px(Theme::space(3))
                    .py(Theme::space(1))
                    .border_t_1()
                    .border_color(c.line)
                    .text_size(px(t.size.caption))
                    .text_color(c.ink_muted)
                    .child(format!("Powered by {p}"))
            }))
    }
}

/// The composer's GIF button: the word, as no icon says "GIF" as plainly.
pub(crate) fn gif_button(id: &'static str, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    div()
        .id(id)
        .role(Role::Button)
        .aria_label("GIFs")
        .tab_stop(true)
        .h(px(22.0))
        .px(px(4.0))
        .flex_none()
        .flex()
        .items_center()
        .rounded(px(t.radius.sm))
        .border_1()
        .border_color(c.ink_muted)
        .text_size(px(10.0))
        .font_weight(FontWeight::BOLD)
        .text_color(c.ink_muted)
        .cursor_pointer()
        .hover(|s| s.bg(c.surface_hover).text_color(c.ink).border_color(c.ink))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .tooltip(crate::icons::Tooltip::builder("GIFs", *t))
        .child("GIF")
}

impl Shell {
    /// The GIFs the composer can send in the open channel. `None` with no channel open.
    pub(crate) fn gif_shelf(&self, cx: &mut Context<Self>) -> Option<Entity<GifShelf>> {
        self.channel?;
        let (client, rt, theme) = (self.client.clone(), self.rt.clone(), self.theme);
        let images = self.gif_images.clone();
        Some(cx.new(|cx| GifShelf::new(client, rt, theme, images, cx)))
    }

    /// Send `gif` (found by `query`) in the open channel; a failure shows under the
    /// composer.
    pub(crate) fn send_gif(&mut self, gif: GifDto, query: Option<String>, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else {
            return;
        };
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.send_gif(channel, &gif, query.as_deref()).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.composer_error = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(errors::user_message(&e, "the server")),
                    Err(e) => Some(e.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// A message's GIF, playing at its preview's size (at most an inline image's); it
    /// holds still while the system asks for less motion.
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
        div()
            .pt(Theme::space(1))
            .child(
                div()
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(t.radius.md))
                    .overflow_hidden()
                    .bg(c.surface_hover)
                    .map(|d| match image {
                        GifImage::Ready(image) => d.child(
                            img(image)
                                .id(SharedString::from(format!("gif-msg-{local_id}")))
                                .size_full(),
                        ),
                        GifImage::Loading => d,
                        GifImage::Failed => d
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(t.size.caption))
                            .text_color(c.ink_muted)
                            .child("This GIF couldn't load"),
                    }),
            )
            .into_any_element()
    }
}
