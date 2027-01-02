//! Profile pictures (M1 slice 7b). A person without one gets their initials on a
//! color of their own, stable across devices because it comes from their id.
//! Avatars are softly rounded squares, YAPP's shape, not circles. A picture is drawn
//! from a copy made at the exact pixels it covers ([`yapp_rendition`]), so it stays sharp.
//! Where presence matters most (a profile card, your own bar) the picture wears it as a
//! ring in the status colour ([`presence_ring`], [`ringed`]) instead of a dot badge.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, ImageSource, Img, IntoElement, ObjectFit,
    ParentElement as _, RenderImage, SharedString, Styled as _, StyledImage as _, div, hsla, img,
    px, white,
};
use tokio::sync::Semaphore;
use unicode_segmentation::UnicodeSegmentation as _;
use yapp_client_core::ClientHandle;
use yapp_domain::{LookPictureId, ProfileColour, ProfileImageId, Status, UserId, spread};
use yapp_protocol::http::UserDto;

use crate::ball::{Pattern, ball};
use crate::theme::contrast::{Need, legible_on, over};
use crate::theme::{Theme, ThemeColors};

mod banner;
mod cut;
pub(crate) mod look_banner;
mod picked;
mod shared;

pub use banner::{Banner, BannerFile, BannerRoom, Fit};
pub use cut::{Cut, CutFor, cut_file, cut_pasted};
pub use look_banner::{LookBanner, LookBanners};
pub use picked::refusal;

/// Pictures being shrunk at once: an original can be a big photo, so a screen full of
/// new faces decodes two at a time instead of all together.
static DECODES: Semaphore = Semaphore::const_new(2);
use crate::shell::Shell;

/// Up to two letters for a name: the first of its first two words ("Alice Liddell"
/// → "AL", "bob" → "B"); whole characters, so an emoji or accented letter stays one.
pub fn initials(name: &str) -> String {
    let letters: String = name
        .split_whitespace()
        .take(2)
        .filter_map(|word| word.graphemes(true).next())
        .collect::<String>()
        .to_uppercase();
    if letters.is_empty() {
        "?".to_owned()
    } else {
        letters
    }
}

/// The hues (in degrees) of people who chose no colour: as far apart as they can be told
/// from each other, and none of the yellow-greens, which go muddy when they're quiet.
const OWN_HUES: [f32; 12] = [
    354.0, 20.0, 40.0, 120.0, 150.0, 174.0, 196.0, 214.0, 236.0, 264.0, 292.0, 324.0,
];

/// Each of those hues comes lighter and deeper, so two people share one half as often.
const OWN_DEPTHS: [f32; 2] = [0.09, 0.19];

/// The paint of someone who chose none, from their id: the same on every device. Quieter
/// than a colour someone chose, as it says nothing of them.
fn own_paint(user: UserId) -> Paint {
    let nth = spread(user.as_uuid()) as usize % (OWN_HUES.len() * OWN_DEPTHS.len());
    Paint {
        hue: OWN_HUES[nth % OWN_HUES.len()] / 360.0,
        chroma: 0.7,
        darken: OWN_DEPTHS[nth / OWN_HUES.len()],
    }
}

/// What someone's picture fallback and banner band are painted in: a hue (0–1), how much
/// colour (1 for every hue the app picks; slate is nearly grey), and how much darker
/// than the app's own shades (for the bright hues, so white initials stay readable).
/// Each shade is a fixed saturation and lightness on it, so a colour reads the same in
/// light and dark.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paint {
    pub hue: f32,
    pub chroma: f32,
    pub darken: f32,
}

impl Paint {
    /// `user`'s paint: the colour they chose, or the one from their id ([`own_paint`])
    /// when they chose none or one this app doesn't know.
    pub fn of(user: UserId, colour: Option<ProfileColour>) -> Paint {
        colour.and_then(paint_of).unwrap_or_else(|| own_paint(user))
    }

    /// Whatever colour they chose isn't known yet: grey, which nobody has.
    pub const UNKNOWN: Paint = Paint {
        hue: 0.0,
        chroma: 0.0,
        darken: 0.0,
    };

    /// A shade of it: `saturation` (scaled by its chroma) and `lightness`, 0–1.
    pub fn shade(self, saturation: f32, lightness: f32, alpha: f32) -> Hsla {
        hsla(
            self.hue,
            saturation * self.chroma,
            (lightness - self.darken).max(0.0),
            alpha,
        )
    }

    /// The paint of a colour someone chose; `None` when they chose none or one this app
    /// doesn't know, where names and rings keep the app's own look.
    pub fn chosen(colour: Option<ProfileColour>) -> Option<Paint> {
        colour.and_then(paint_of)
    }

    /// Their name in this colour, readable as words wherever a message is drawn.
    pub fn name(self, t: &Theme) -> Hsla {
        let c = t.colors;
        let on_page = |token| over(token, c.bg).into();
        let surfaces = [c.bg, on_page(c.hover), on_page(c.mention_me), c.panel];
        legible_on(t, self.fill(), &surfaces, Need::Words)
    }

    /// A ring in this colour, standing out as a mark wherever faces in voice are drawn.
    pub fn ring(self, t: &Theme) -> Hsla {
        let c = t.colors;
        legible_on(t, self.fill(), &[c.bg, c.sidebar, c.panel], Need::Mark)
    }

    /// The picture fallback's fill, under white initials.
    pub fn fill(self) -> Hsla {
        self.shade(0.5, 0.45, 1.0)
    }
}

/// The paint of a chosen colour; `None` for one a newer server knows.
fn paint_of(colour: ProfileColour) -> Option<Paint> {
    let (degrees, chroma, darken) = match colour {
        ProfileColour::Amber => (32.0, 1.0, 0.0),
        ProfileColour::Teal => (166.0, 1.0, 0.04),
        ProfileColour::Blue => (209.0, 1.0, 0.0),
        ProfileColour::Violet => (255.0, 1.0, 0.0),
        ProfileColour::Rose => (335.0, 1.0, 0.0),
        ProfileColour::Green => (135.0, 1.0, 0.04),
        ProfileColour::Slate => (230.0, 0.3, 0.0),
        ProfileColour::Coral => (8.0, 1.0, 0.0),
        ProfileColour::Unknown => return None,
    };
    Some(Paint {
        hue: degrees / 360.0,
        chroma,
        darken,
    })
}

/// A colour's name, for its swatch.
pub fn colour_name(colour: ProfileColour) -> &'static str {
    match colour {
        ProfileColour::Amber => "Amber",
        ProfileColour::Teal => "Teal",
        ProfileColour::Blue => "Blue",
        ProfileColour::Violet => "Violet",
        ProfileColour::Rose => "Rose",
        ProfileColour::Green => "Green",
        ProfileColour::Slate => "Slate",
        ProfileColour::Coral => "Coral",
        ProfileColour::Unknown => "A newer colour",
    }
}

/// The corner radius of an avatar `size` across: a circle.
pub fn corner(size: f32) -> f32 {
    size * 0.5
}

/// The size of the initials on an avatar `size` across.
pub fn initials_size(size: f32) -> f32 {
    (size * 0.4).max(9.0)
}

/// How far to lift the initials so capitals look centred: the line box keeps room
/// below the baseline for descenders that capitals don't have, so centring the box
/// leaves them a little low.
pub fn initials_lift(size: f32) -> f32 {
    initials_size(size) * 0.05
}

/// The colour of the presence ring for `status`: the status colour, a muted ring when
/// offline, and none for a status a newer server knows (neither online nor offline).
/// Never the only sign: wherever a ring is drawn, the status is in words beside it or in
/// the picture's name ([`presence_name`]).
pub fn presence_ring(status: Status, t: &Theme) -> Option<Hsla> {
    match status {
        Status::Unknown => None,
        known => Some(crate::status::color(known, t)),
    }
}

/// What a ringed picture of `name` is called for a screen reader: their name and status.
pub fn presence_name(name: &str, status: Status) -> String {
    format!("{name}, {}", crate::status::label(status))
}

/// The presence ring's measurements around a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ring {
    /// The band of background between the picture and the ring.
    pub gap: f32,
    /// The ring itself.
    pub width: f32,
}

impl Ring {
    /// The ring for a picture `size` across: 2 px apart and 2 px wide on a small
    /// picture, 3 and 3 from about 60 px up.
    pub fn for_size(size: f32) -> Ring {
        let step = (size * 0.05).round().clamp(2.0, 3.0);
        Ring {
            gap: step,
            width: step,
        }
    }

    /// How far the ring reaches past the picture's edge.
    pub fn reach(self) -> f32 {
        self.gap + self.width
    }
}

/// `picture` (`size` across) inside a presence ring of `ring`'s colour, the band between
/// them see-through. With no ring it keeps the same footprint, so nothing moves when a
/// status becomes known.
pub fn ringed(picture: AnyElement, size: f32, ring: Option<Hsla>) -> Div {
    let Ring { gap, width } = Ring::for_size(size);
    // The ring's corners run parallel to the picture's, as round as it is.
    div()
        .flex_none()
        .p(px(gap))
        .border(px(width))
        .border_color(ring.unwrap_or(gpui::transparent_black()))
        .rounded(px(corner(size) + gap + width))
        .child(picture)
}

/// A small picture on the server: a person's, or the one on a workspace's icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PictureId {
    Person(ProfileImageId),
    Workspace(LookPictureId),
}

impl From<ProfileImageId> for PictureId {
    fn from(id: ProfileImageId) -> Self {
        PictureId::Person(id)
    }
}

impl From<LookPictureId> for PictureId {
    fn from(id: LookPictureId) -> Self {
        PictureId::Workspace(id)
    }
}

/// A picture or banner made for one size.
enum Made<T> {
    /// On its way, and what's drawn until then: never what someone without one has.
    Loading(T),
    Ready(T),
    /// It couldn't be, when it was last tried.
    Failed(Instant),
}

impl<T: Clone> Made<T> {
    fn ready(&self) -> Option<T> {
        match self {
            Made::Ready(made) => Some(made.clone()),
            Made::Loading(_) | Made::Failed(_) => None,
        }
    }

    /// What to draw: it, or its stand-in while it's on its way.
    fn shown(&self) -> Option<T> {
        match self {
            Made::Ready(made) | Made::Loading(made) => Some(made.clone()),
            Made::Failed(_) => None,
        }
    }
}

/// Profile pictures and banners, and the pictures on workspaces' icons, fetched once each and made at the size they're drawn on
/// this display. A view keeps one, tells it the display's scale as it renders
/// ([`set_scale`](Self::set_scale)), and asks it for images.
pub struct ProfileImages {
    pictures: HashMap<(PictureId, u32), Made<Arc<RenderImage>>>,
    banners: banner::Banners,
    scale: f32,
}

impl Default for ProfileImages {
    fn default() -> Self {
        Self {
            pictures: HashMap::new(),
            banners: banner::Banners::default(),
            scale: 1.0,
        }
    }
}

impl ProfileImages {
    /// The window's scale factor (2 on Retina); pictures asked for after this are made
    /// for it.
    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale;
    }

    /// How many pictures and banners are on their way.
    pub(crate) fn under_way(&self) -> usize {
        let pictures = self.pictures.values();
        let pictures = pictures.filter(|made| matches!(made, Made::Loading(_)));
        pictures.count() + self.banners.under_way()
    }

    /// The picture made for `size` points, or its stand-in (never starts one: for
    /// rendering code whose view called [`picture`](Self::picture) earlier).
    pub fn ready_picture(&self, id: impl Into<PictureId>, size: f32) -> Option<Arc<RenderImage>> {
        self.pictures.get(&(id.into(), self.side(size)))?.shown()
    }

    /// Ask again for the pictures that couldn't be had, when they're next drawn: there's a
    /// connection now.
    pub fn retry_pictures(&mut self) {
        (self.pictures).retain(|_, made| !matches!(made, Made::Failed(_)));
    }

    /// The picture made for `size` points; `None` if it couldn't be had. If it isn't ready,
    /// fetch the original (once) and make it, and redraw the view (whose cache `slot`
    /// finds) when done. Until then it's a stand-in ([`shared::stand_in`]).
    pub fn picture<V: 'static>(
        &mut self,
        id: impl Into<PictureId>,
        size: f32,
        client: &ClientHandle,
        rt: &crate::job::Jobs,
        cx: &mut Context<V>,
        slot: fn(&mut V) -> &mut ProfileImages,
    ) -> Option<Arc<RenderImage>> {
        let key = (id.into(), self.side(size));
        if let Some(made) = self.pictures.get(&key) {
            return made.shown();
        }
        let shared_key = (client.account_key(), key.0, key.1);
        if let Some(made) = shared::made(shared_key) {
            self.pictures.insert(key, Made::Ready(made.clone()));
            return Some(made);
        }
        let stand_in = shared::stand_in(shared_key);
        self.pictures.insert(key, Made::Loading(stand_in.clone()));
        let job = rt.spawn(make_picture(client.clone(), key.0, key.1));
        cx.spawn(async move |this, cx| {
            let image = job.await.unwrap_or_else(|e| {
                log::warn!("making a profile picture: {e}");
                None
            });
            let _ = this.update(cx, |view, cx| {
                let state = match image {
                    Some(image) => {
                        let image = Arc::new(image);
                        shared::keep(shared_key, &image);
                        Made::Ready(image)
                    }
                    None => Made::Failed(cx.background_executor().now()),
                };
                let before = slot(view).pictures.insert(key, state);
                if let Some(Made::Loading(stand_in)) = before {
                    // Given back to GPUI, or the GPU keeps its copy.
                    cx.drop_image(stand_in, None);
                }
                cx.notify();
            });
        })
        .detach();
        Some(stand_in)
    }

    fn side(&self, size: f32) -> u32 {
        yapp_rendition::side_px(size, self.scale)
    }
}

/// Fetch picture `id` (kept on disk after the first time) and make it `side` pixels
/// across, off the UI thread. `None` (logged) if it can't be had.
async fn make_picture(client: ClientHandle, id: PictureId, side: u32) -> Option<RenderImage> {
    let file = match id {
        PictureId::Person(id) => client.profile_image_file(id).await,
        PictureId::Workspace(id) => client.look_picture_file(id).await,
    };
    let path = file
        .inspect_err(|e| log::warn!("fetching a picture: {e}"))
        .ok()?;
    // Held while decoding; the semaphore is never closed.
    let _turn = DECODES.acquire().await.ok()?;
    let made = tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&path)
            .inspect_err(|e| log::warn!("reading a profile picture: {e}"))
            .ok()?;
        let frames = yapp_rendition::rendition(&bytes, side)
            .inspect_err(|e| log::warn!("making a profile picture: {e}"))
            .ok()?;
        Some(render_image(frames))
    })
    .await;
    made.inspect_err(|e| log::warn!("making a profile picture: {e}"))
        .ok()
        .flatten()
}

/// Frames in RGBA order as a GPUI image, which wants BGRA.
pub(crate) fn render_image(mut frames: Vec<image::Frame>) -> RenderImage {
    for frame in &mut frames {
        for pixel in frame.buffer_mut().pixels_mut() {
            pixel.0.swap(0, 2);
        }
    }
    RenderImage::new(frames)
}

/// The picture in `file`, `side` pixels each way and standing still, or why not. Off the UI
/// thread.
pub async fn still(file: Vec<u8>, side: u32) -> Result<RenderImage, String> {
    // Held while decoding; the semaphore is never closed.
    let _turn = DECODES.acquire().await.map_err(|e| e.to_string())?;
    let made = tokio::task::spawn_blocking(move || {
        let picture = yapp_rendition::upright(&file)?;
        let picture = yapp_rendition::square(&picture, side);
        Ok(render_image(vec![image::Frame::new(picture)]))
    });
    let made = made.await.map_err(|e| e.to_string())?;
    made.map_err(|e: yapp_rendition::RenditionError| e.to_string())
}

/// `picture` filling an avatar `size` across. Its corners are its own: GPUI clips to
/// straight ones only.
fn face(picture: Arc<RenderImage>, size: f32) -> Img {
    img(ImageSource::Render(picture))
        .size_full()
        .rounded(px(corner(size)))
        .object_fit(ObjectFit::Cover)
}

/// `user`'s picture (`picture`, if made, for this `size`) at `size`, or their initials
/// on the colour from their id.
pub fn avatar(user: &UserDto, picture: Option<Arc<RenderImage>>, size: f32) -> AnyElement {
    avatar_in(user, picture, size, None)
}

/// [`avatar`], the initials on `colour` when they chose one.
pub fn avatar_in(
    user: &UserDto,
    picture: Option<Arc<RenderImage>>,
    size: f32,
    colour: Option<ProfileColour>,
) -> AnyElement {
    avatar_on(user, picture, size, Paint::of(user.id, colour))
}

/// [`avatar`], the initials on `paint`.
pub(crate) fn avatar_on(
    user: &UserDto,
    picture: Option<Arc<RenderImage>>,
    size: f32,
    paint: Paint,
) -> AnyElement {
    let frame = div()
        .flex_none()
        .size(px(size))
        .rounded(px(corner(size)))
        .overflow_hidden();
    if let Some(picture) = picture {
        return frame.child(face(picture, size)).into_any_element();
    }
    let name = if user.display_name.is_empty() {
        &user.username
    } else {
        &user.display_name
    };
    frame
        .bg(paint.fill())
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(initials_size(size)))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(white())
        .child(
            div()
                .line_height(px(initials_size(size)))
                .mt(px(-initials_lift(size)))
                .child(initials(name)),
        )
        .into_any_element()
}

/// The colour `user` chose, as this app knows it: only yours. Others' colours come with their
/// profile (on their card), not with the people a message or a list shows, so their faces,
/// names and rings keep the app's own look until the server sends colours with them.
pub(crate) fn chosen_colour(client: &ClientHandle, user: UserId) -> Option<ProfileColour> {
    let mine = user == client.user_id();
    mine.then(|| client.my_colour()).flatten()
}

/// `user`'s `picture` at `size`, where no view of the chat draws it: an agent's ball, or initials,
/// for who has none.
pub(crate) fn avatar_of(
    client: &ClientHandle,
    user: &UserDto,
    picture: Option<Arc<RenderImage>>,
    size: f32,
    c: &ThemeColors,
) -> AnyElement {
    if user.avatar.is_none() && user.bot && client.is_agent(user.id) {
        return agents_ball(user.id, size, c);
    }
    avatar_in(user, picture, size, chosen_colour(client, user.id))
}

/// The picture of an agent that has none: its ball, which stands still.
pub(crate) fn agents_ball(agent: UserId, size: f32, c: &ThemeColors) -> AnyElement {
    let id = SharedString::from(format!("picture-of-{agent}"));
    let dots = ball(id, Pattern::of(agent), None, size - 2.0, c).still();
    let round = div().flex_none().size(px(size)).rounded_full();
    let round = round.border_1().border_color(c.line);
    round.child(dots).into_any_element()
}

impl Shell {
    /// `user`'s avatar at `size`, fetching their picture if needed.
    pub(crate) fn render_avatar(
        &mut self,
        user: &UserDto,
        size: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let picture = user.avatar.and_then(|id| {
            self.profile_images
                .picture(id, size, &self.client, &self.rt, cx, |s| {
                    &mut s.profile_images
                })
        });
        // One with a picture of its own keeps that, also while it's fetched.
        if user.avatar.is_none() && user.bot && self.is_an_agent(user.id) {
            return agents_ball(user.id, size, &self.theme.colors);
        }
        avatar_in(user, picture, size, chosen_colour(&self.client, user.id))
    }

    /// The paint of `user`'s [`chosen_colour`].
    pub(crate) fn chosen_paint(&self, user: UserId) -> Option<Paint> {
        Paint::chosen(chosen_colour(&self.client, user))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_take_the_first_two_words() {
        assert_eq!(initials("Alice Liddell"), "AL");
        assert_eq!(initials("  bob  "), "B");
        assert_eq!(initials("mary ann van der berg"), "MA");
        assert_eq!(initials("élodie"), "É");
        assert_eq!(initials("🦊 fox"), "🦊F");
        assert_eq!(initials(""), "?");
    }

    #[test]
    fn initials_are_lifted_a_little_and_in_proportion() {
        for size in [20.0, 24.0, 32.0, 80.0] {
            let lift = initials_lift(size);
            let font = initials_size(size);
            assert!(lift > 0.0, "{size}: capitals sit low without a lift");
            assert!(lift < font * 0.1, "{size}: a nudge, not a jump");
        }
        assert!(initials_lift(80.0) > initials_lift(20.0));
    }

    #[test]
    fn the_presence_ring_takes_the_status_colour_and_is_named_in_words() {
        for dark in [false, true] {
            let t = Theme::load(dark);
            let c = t.colors;
            let cases = [
                (Status::Online, Some(c.success), "Alice, Online"),
                (Status::Idle, Some(c.warning), "Alice, Idle"),
                (
                    Status::DoNotDisturb,
                    Some(c.danger),
                    "Alice, Do not disturb",
                ),
                (Status::Offline, Some(c.muted), "Alice, Offline"),
                (Status::Unknown, None, "Alice, Status unknown"),
            ];
            for (status, ring, name) in cases {
                assert_eq!(presence_ring(status, &t), ring, "{status:?}, dark: {dark}");
                assert_eq!(presence_name("Alice", status), name);
            }
        }
    }

    #[test]
    fn the_ring_grows_with_the_picture_and_stays_slim() {
        assert_eq!(
            Ring::for_size(28.0),
            Ring {
                gap: 2.0,
                width: 2.0
            }
        );
        assert_eq!(
            Ring::for_size(64.0),
            Ring {
                gap: 3.0,
                width: 3.0
            }
        );
        for size in [18.0, 28.0, 36.0, 64.0, 96.0, 200.0] {
            let ring = Ring::for_size(size);
            assert!(ring.reach() <= 6.0, "{size}: {ring:?}");
            assert!(ring.width >= 2.0, "{size}: a ring you can see");
        }
    }

    #[test]
    fn a_picture_has_the_avatars_round_corners_itself() {
        for size in [20.0, 32.0, 72.0] {
            let picture = Arc::new(render_image(vec![image::Frame::new(
                image::RgbaImage::new(1, 1),
            )]));
            let mut face = face(picture, size);
            let corners = &face.style().corner_radii;
            let round = Some(px(corner(size)).into());
            assert_eq!(corners.top_left, round, "{size}");
            assert_eq!(corners.top_right, round, "{size}");
            assert_eq!(corners.bottom_left, round, "{size}");
            assert_eq!(corners.bottom_right, round, "{size}");
        }
    }

    #[test]
    fn a_chosen_colour_replaces_the_one_from_the_id() {
        let id = UserId::new();
        let own = Paint::of(id, None);
        assert!(own.chroma < 1.0, "quieter than a colour someone chose");
        assert_eq!(
            Paint::of(id, Some(ProfileColour::Unknown)),
            own,
            "a colour a newer server knows draws as none"
        );
        let paints: Vec<Paint> = ProfileColour::ALL
            .into_iter()
            .map(|c| Paint::of(id, Some(c)))
            .collect();
        for (i, a) in paints.iter().enumerate() {
            for b in &paints[i + 1..] {
                let apart = (a.hue - b.hue).abs().min(1.0 - (a.hue - b.hue).abs());
                assert!(
                    apart > 0.04 || (a.chroma - b.chroma).abs() > 0.5,
                    "{a:?} and {b:?} look alike"
                );
            }
        }
        assert!(
            Paint::of(id, Some(ProfileColour::Slate)).chroma < 0.5,
            "slate is nearly grey"
        );
        assert_eq!(
            Paint::of(UserId::new(), Some(ProfileColour::Teal)),
            Paint::of(id, Some(ProfileColour::Teal)),
            "a chosen colour is the same for everyone who picks it"
        );
    }

    /// How well initials read on `paint` in a list, where the picture of someone who's away is
    /// fainter.
    fn when_away(paint: Paint) -> f32 {
        use crate::theme::contrast::{over, ratio};
        let mut least = f32::MAX;
        for t in [false, true].map(Theme::load) {
            for ground in [t.colors.bg, t.colors.sidebar] {
                let left = |color: Hsla| over(color.opacity(crate::ui::list::faded(&t)), ground);
                least = least.min(ratio(left(white()), left(paint.fill())));
            }
        }
        least
    }

    #[test]
    fn initials_stay_readable_on_every_colour() {
        use crate::theme::contrast::ratio;
        let id = UserId::new();
        for colour in ProfileColour::ALL {
            let fill = Paint::of(id, Some(colour)).fill();
            let contrast = ratio(fill.into(), white().into());
            assert!(contrast >= 3.0, "{colour:?}: {contrast}");
            let away = when_away(Paint::of(id, Some(colour)));
            assert!(away >= 3.0, "{colour:?}, away: {away}");
        }
    }

    #[test]
    fn no_colour_or_an_unknown_one_keeps_the_apps_own_look() {
        assert_eq!(Paint::chosen(None), None);
        assert_eq!(Paint::chosen(Some(ProfileColour::Unknown)), None);
        assert_eq!(
            Paint::chosen(Some(ProfileColour::Teal)),
            Some(Paint::of(UserId::new(), Some(ProfileColour::Teal)))
        );
    }

    #[test]
    fn a_name_in_its_colour_reads_wherever_a_message_is_drawn_in_both_themes() {
        use crate::theme::Token;
        use crate::theme::contrast::ratio;
        for dark in [false, true] {
            let t = Theme::load(dark);
            let c = t.colors;
            for colour in ProfileColour::ALL {
                let paint = Paint::chosen(Some(colour)).expect("one of the eight");
                let name = paint.name(&t);
                assert!(
                    (name.h - paint.hue).abs() < 0.01,
                    "{colour:?} stays its hue"
                );
                for surface in [Token::Bg, Token::Hover, Token::MentionMe, Token::Panel] {
                    let bg = laid_over(c.get(surface), c.bg);
                    let got = ratio(laid_over(name, bg).into(), bg.into());
                    assert!(
                        got >= 4.5,
                        "dark {dark}, {colour:?} on {surface:?}: {got:.2}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_voice_ring_in_its_colour_stands_out_in_both_themes() {
        use crate::theme::Token;
        use crate::theme::contrast::ratio;
        for dark in [false, true] {
            let t = Theme::load(dark);
            let c = t.colors;
            for colour in ProfileColour::ALL {
                let ring = Paint::chosen(Some(colour))
                    .expect("one of the eight")
                    .ring(&t);
                for surface in [Token::Bg, Token::Sidebar, Token::Panel] {
                    let bg = c.get(surface);
                    let got = ratio(ring.into(), bg.into());
                    assert!(
                        got >= 3.0,
                        "dark {dark}, {colour:?} on {surface:?}: {got:.2}"
                    );
                }
            }
        }
    }

    /// `color` painted over the opaque `under`.
    fn laid_over(color: Hsla, under: Hsla) -> Hsla {
        let (c, u) = (gpui::Rgba::from(color), gpui::Rgba::from(under));
        let mix = |a: f32, b: f32| a * c.a + b * (1.0 - c.a);
        gpui::Rgba {
            r: mix(c.r, u.r),
            g: mix(c.g, u.g),
            b: mix(c.b, u.b),
            a: 1.0,
        }
        .into()
    }

    #[test]
    fn every_colour_has_a_name() {
        let names: Vec<&str> = ProfileColour::ALL.into_iter().map(colour_name).collect();
        assert_eq!(
            names,
            [
                "Amber", "Teal", "Blue", "Violet", "Rose", "Green", "Slate", "Coral"
            ]
        );
    }

    #[test]
    fn people_without_a_colour_keep_theirs_and_share_it_with_few() {
        use crate::theme::contrast::ratio;

        let id = UserId::new();
        assert_eq!(own_paint(id), own_paint(id));
        let mut seen: Vec<Paint> = Vec::new();
        for paint in (0..2_000).map(|_| own_paint(UserId::new())) {
            if !seen.contains(&paint) {
                seen.push(paint);
            }
        }
        assert_eq!(seen.len(), OWN_HUES.len() * OWN_DEPTHS.len());
        for paint in seen {
            let away = when_away(paint);
            assert!(away >= 3.0, "{paint:?}, away: {away}");
            let contrast = ratio(paint.fill().into(), white().into());
            assert!(contrast >= 4.5, "{paint:?}: {contrast}");
        }
    }
}
