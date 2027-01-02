//! Who has a page open: a small picture of each in its header, with a ring in the colour their
//! cursor has in the page. The names are the sign, the colour helps.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderImage, Role, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, div, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::live_docs::{DocsOpenNow, WatchingDocs};
use yapp_domain::{DocId, ProfileColour, UserId, WorkspaceId};
use yapp_protocol::http::UserDto;

use crate::avatar::{self, Paint, ProfileImages, avatar, ringed};
use crate::icons::{Icon, icon};
use crate::job::Jobs;
use crate::theme::Theme;
use crate::ui::tooltip::{Tips as _, Tooltip};

/// How large a picture is in the page's header.
pub(super) const IN_HEADER: f32 = 22.0;
/// And in a row of the list.
pub(super) const IN_LIST: f32 = 18.0;
/// So many pictures, and then "+3".
pub(super) const AT_MOST: usize = 5;
/// Two hues nearer than this (of 1) are one to the eye.
const ALIKE: f32 = 20.0 / 360.0;

/// Someone who has the page open.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Person {
    pub id: UserId,
    /// `None` until it's known who that is.
    pub user: Option<UserDto>,
    pub paint: Paint,
    /// They have a cursor in it. The others read.
    pub writes: bool,
}

impl Person {
    pub(super) fn name(&self) -> SharedString {
        name_of(self.user.as_ref())
    }

    /// "Mira, writing".
    fn says(&self) -> String {
        let does = if self.writes { "writing" } else { "reading" };
        format!("{}, {does}", self.name())
    }

    /// Their picture, `size` across.
    pub(super) fn face(&self, size: f32, images: &ProfileImages, t: &Theme) -> AnyElement {
        face(self.user.as_ref(), size, images, t)
    }
}

pub(super) fn name_of(user: Option<&UserDto>) -> SharedString {
    match user {
        Some(user) if user.display_name.is_empty() => user.username.clone().into(),
        Some(user) => user.display_name.clone().into(),
        None => "Someone".into(),
    }
}

pub(super) fn face(
    user: Option<&UserDto>,
    size: f32,
    images: &ProfileImages,
    t: &Theme,
) -> AnyElement {
    let Some(user) = user else {
        return div()
            .flex_none()
            .size(px(size))
            .rounded(px(avatar::corner(size)))
            .bg(t.colors.hover)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(Icon::Members, size * 0.6, t.colors.muted))
            .into_any_element();
    };
    let picture: Option<Arc<RenderImage>> =
        (user.avatar).and_then(|id| images.ready_picture(id, size));
    avatar(user, picture, size)
}

/// Who people are, as far as this device knows. `None` where the server was asked, or nobody knows.
#[derive(Default)]
pub(super) struct Known(HashMap<UserId, Option<UserDto>>);

impl Known {
    /// Who `id` is. The server is asked once about someone who's new here, and `heard` gets its
    /// answer.
    pub(super) fn who<V: 'static>(
        &mut self,
        id: UserId,
        client: &ClientHandle,
        rt: &Jobs,
        cx: &mut Context<V>,
        heard: fn(&mut V, UserDto, &mut Context<V>),
    ) -> Option<UserDto> {
        if let Some(known) = self.0.get(&id) {
            return known.clone();
        }
        let known = client.known_user(id);
        self.0.insert(id, known.clone());
        if known.is_none() {
            let client = client.clone();
            let job = rt.spawn(async move { client.profile(id).await });
            cx.spawn(async move |view, cx| {
                if let Ok(Ok(profile)) = job.await {
                    let _ = view.update(cx, |view, cx| heard(view, profile.user, cx));
                }
            })
            .detach();
        }
        known
    }

    /// Who `id` is, if that was asked before.
    pub(super) fn get(&self, id: UserId) -> Option<&UserDto> {
        self.0.get(&id)?.as_ref()
    }

    pub(super) fn learn(&mut self, user: UserDto) {
        self.0.insert(user.id, Some(user));
    }

    /// `user` may have another name now. Whether they were known.
    pub(super) fn forget(&mut self, user: UserId) -> bool {
        self.0.remove(&user).is_some()
    }
}

/// Each one's colour in a page, theirs for as long as it's open here.
#[derive(Default)]
pub(super) struct Paints(HashMap<UserId, Paint>);

impl Paints {
    /// `user`'s own colour if nobody in the page has one like it, else the next that's free.
    pub(super) fn of(&mut self, user: UserId) -> Paint {
        if let Some(paint) = self.0.get(&user) {
            return *paint;
        }
        let own = Paint::of(user, None);
        let others = ProfileColour::ALL.map(|colour| Paint::of(user, Some(colour)));
        let is_free = |paint: &Paint| !self.0.values().any(|taken| alike(*taken, *paint));
        let paint = std::iter::once(own).chain(others).find(is_free);
        let paint = paint.unwrap_or(own);
        self.0.insert(user, paint);
        paint
    }
}

fn alike(a: Paint, b: Paint) -> bool {
    let apart = (a.hue - b.hue).abs();
    let is_grey = |paint: Paint| paint.chroma < 0.5;
    is_grey(a) == is_grey(b) && (is_grey(a) || apart.min(1.0 - apart) < ALIKE)
}

/// What the row says to who hears it: "Mira, writing. Jonas, reading. And 3 more."
fn all_say(people: &[Person], unnamed: usize) -> String {
    let all = people.iter().map(|p| format!("{}.", p.says()));
    let rest = (unnamed > 0).then(|| format!("And {unnamed} more."));
    all.chain(rest).collect::<Vec<_>>().join(" ")
}

/// How many of `all` have a picture of their own, and how many "+3" stands for.
pub(super) fn shown(all: usize, most: usize) -> (usize, usize) {
    match all <= most {
        true => (all, 0),
        false => (most, all - most),
    }
}

/// The pictures of `people` in the page's header, at most `most` of them, and how many more there
/// are, with `unnamed` whom the server only counted. `go` makes a picture
/// one to press, for who has a place in the page to go to.
pub(super) fn row(
    people: &[Person],
    unnamed: usize,
    most: usize,
    images: &ProfileImages,
    t: &Theme,
    go: impl Fn(Stateful<gpui::Div>, &Person) -> Stateful<gpui::Div>,
) -> Option<AnyElement> {
    if people.is_empty() {
        return None;
    }
    let c = t.colors;
    let (faces, rest) = people.split_at(shown(people.len(), most).0);
    let more = rest.len() + unnamed;
    let faces = faces.iter().enumerate().map(|(ix, person)| {
        let says = SharedString::from(person.says());
        let ring: Option<Hsla> = person.writes.then(|| person.paint.ring(t));
        let selector = format!("doc-person: {says}");
        let face = div()
            .id(("doc-person", ix))
            .debug_selector(move || selector)
            .role(Role::Image)
            .aria_label(says.clone())
            .rounded(px(avatar::corner(IN_HEADER) + 4.0))
            .tip(Tooltip::builder(says, *t))
            .child(ringed(person.face(IN_HEADER, images, t), IN_HEADER, ring));
        go(face, person)
    });
    let row = div()
        .id("doc-people")
        .debug_selector(|| "doc-people".to_owned())
        .role(Role::Group)
        .aria_label(SharedString::from(format!(
            "Here now: {}",
            all_say(people, unnamed)
        )))
        .flex_none()
        .px(Theme::space(1))
        .flex()
        .items_center()
        .children(faces)
        .children((more > 0).then(|| {
            let rest = SharedString::from(all_say(rest, unnamed));
            div()
                .id("doc-people-more")
                .debug_selector(|| "doc-people-more".to_owned())
                .role(Role::Label)
                .aria_value(rest.clone())
                .tip(Tooltip::builder(rest, *t))
                .px(Theme::space(1))
                .text_size(px(t.size.small))
                .font_weight(FontWeight::MEDIUM)
                .text_color(c.muted)
                .child(format!("+{more}"))
        }));
    Some(row.into_any_element())
}

/// Who has a page of the list open.
#[derive(Default)]
pub(super) struct Readers {
    pub users: Vec<Option<UserDto>>,
    /// How many more there are, whom the server only counted.
    pub unnamed: usize,
}

impl Readers {
    /// "Mira, Jonas, and 3 more".
    pub(super) fn names(&self) -> String {
        let names = self.users.iter().map(|u| name_of(u.as_ref()));
        let rest = (self.unnamed > 0).then(|| format!("and {} more", self.unnamed).into());
        names.chain(rest).collect::<Vec<SharedString>>().join(", ")
    }
}

/// How much room there is for faces in a row of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InList {
    /// Three, and "+2".
    Three,
    /// Two, or one and "+2".
    Two,
    /// One, whoever else is there.
    One,
}

impl InList {
    /// How many faces of `known` people, and how many more there are with `unnamed` others.
    fn shown(self, known: usize, unnamed: usize) -> (usize, usize) {
        let all = known + unnamed;
        let faces = match self {
            InList::Three => known.min(3),
            InList::Two if all > 2 => known.min(1),
            InList::Two => known,
            InList::One => return (known.min(1), 0),
        };
        (faces, all - faces)
    }
}

/// Small pictures of `readers`, who have a page of the list open. The row says who they are.
pub(super) fn small_row(
    page: DocId,
    readers: &Readers,
    room: InList,
    images: &ProfileImages,
    t: &Theme,
) -> Option<AnyElement> {
    let users = &readers.users;
    if users.is_empty() {
        return None;
    }
    let (faces, more) = room.shown(users.len(), readers.unnamed);
    let faces = (users.iter().take(faces)).map(|user| face(user.as_ref(), IN_LIST, images, t));
    let who = readers.names();
    let selector = format!("doc-open-by: {who}");
    let row = div()
        .id(SharedString::from(format!("doc-open-by-{page}")))
        .debug_selector(move || selector)
        .tip(Tooltip::builder(format!("Open now: {who}"), *t))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(2.0))
        .children(faces)
        .children((more > 0).then(|| {
            div()
                .ml(px(2.0))
                .text_size(px(t.size.small))
                .text_color(t.colors.muted)
                .child(format!("+{more}"))
        }));
    Some(row.into_any_element())
}

/// Hears who has which docs of a workspace open, for as long as it's held.
pub(super) struct Watching {
    rt: Jobs,
    told: Option<WatchingDocs>,
}

impl Watching {
    pub(super) fn begin(rt: &Jobs, client: &ClientHandle, workspace: WorkspaceId) -> Self {
        let _in = rt.enter();
        let told = Some(client.watch_docs(workspace));
        Watching {
            rt: rt.clone(),
            told,
        }
    }

    pub(super) fn now(&self) -> DocsOpenNow {
        self.told
            .as_ref()
            .map(WatchingDocs::now)
            .unwrap_or_default()
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        // The server is told as this ends, which needs the runtime.
        let _in = self.rt.enter();
        self.told = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_in_a_page_has_the_colour_of_another_while_one_is_free() {
        let mut paints = Paints::default();
        let people: Vec<UserId> = (0..6).map(|_| UserId::new()).collect();
        let theirs: Vec<Paint> = people.iter().map(|p| paints.of(*p)).collect();
        for (ix, paint) in theirs.iter().enumerate() {
            let before = &theirs[..ix];
            assert!(
                !before.iter().any(|other| alike(*other, *paint)),
                "{theirs:?}"
            );
        }
        let again: Vec<Paint> = people.iter().map(|p| paints.of(*p)).collect();
        assert_eq!(theirs, again, "and they keep it");
        for _ in 0..30 {
            paints.of(UserId::new());
        }
    }

    #[test]
    fn five_have_a_picture_and_the_others_are_counted() {
        assert_eq!(shown(1, 5), (1, 0));
        assert_eq!(shown(5, 5), (5, 0));
        assert_eq!(shown(8, 5), (5, 3));
    }
}
