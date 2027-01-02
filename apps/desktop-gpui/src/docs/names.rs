//! The people offered while a name is typed after an `@` in a page or in a comment on it, and
//! what's said once somebody is named who can't see the page.

use gpui::{
    Context, InteractiveElement as _, MouseButton, ParentElement as _, Role, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::composer::ListKey;
use yapp_domain::WorkspaceId;
use yapp_protocol::http::UserDto;

use super::here::{face, name_of};
use super::nameable;
use crate::avatar::ProfileImages;
use crate::blocking::shown_name;
use crate::friends::by_name;
use crate::job::Jobs;
use crate::theme::Theme;

/// So many are offered before the name is typed further.
const AT_MOST: usize = 6;
/// How large the picture of who's offered is.
const FACE: f32 = 20.0;
/// How high the row of one is.
const ROW: f32 = 28.0;

/// Who's offered.
#[derive(Default)]
pub(super) struct Names {
    /// Everyone in the workspace but bots and you, once somebody typed an `@`.
    people: Option<Vec<UserDto>>,
    asked: bool,
    offered: Vec<UserDto>,
    lit: usize,
    /// Closed with Escape: not offered again for this name.
    hushed: bool,
    images: ProfileImages,
}

impl Names {
    /// `typed` of a name is there, or no name is being typed.
    pub fn typed(&mut self, typed: Option<&str>) {
        self.hushed &= typed.is_some();
        let offered = match typed {
            Some(typed) if !self.hushed => {
                matching(self.people.as_deref().unwrap_or_default(), typed)
            }
            _ => Vec::new(),
        };
        if self.offered != offered {
            (self.offered, self.lit) = (offered, 0);
        }
    }

    pub fn are_offered(&self) -> bool {
        !self.offered.is_empty()
    }

    /// Offer nobody for this name any more. Whether somebody was.
    pub fn close(&mut self) -> bool {
        let was_open = self.are_offered();
        self.offered.clear();
        self.hushed = was_open;
        was_open
    }

    /// A key for the list. Gives which one was taken with it.
    pub fn key(&mut self, key: ListKey) -> Option<usize> {
        let last = self.offered.len().checked_sub(1)?;
        let lit = self.lit.min(last);
        self.lit = match key {
            ListKey::Up => lit.checked_sub(1).unwrap_or(last),
            ListKey::Down if lit == last => 0,
            ListKey::Down => lit + 1,
            ListKey::Home => 0,
            ListKey::End => last,
            ListKey::Enter | ListKey::Tab => return Some(lit),
            ListKey::Escape => lit,
        };
        None
    }

    /// The username of the one offered at `ix`.
    pub fn at(&self, ix: usize) -> Option<&str> {
        self.offered.get(ix).map(|user| user.username.as_str())
    }

    /// Ask who's in `workspace`, once; if that fails, again at the next letter. `came` hears
    /// that they're there.
    pub fn ask<V: 'static>(
        &mut self,
        workspace: Option<WorkspaceId>,
        client: &ClientHandle,
        rt: &Jobs,
        cx: &mut Context<V>,
        slot: fn(&mut V) -> &mut Names,
        came: fn(&mut V, &mut Context<V>),
    ) {
        let Some(workspace) = workspace.filter(|_| !self.asked) else {
            return;
        };
        self.asked = true;
        let (client, me, whose) = (client.clone(), client.user_id(), client.account_key());
        let job = rt.spawn(async move { client.members(workspace).await });
        cx.spawn(async move |this, cx| {
            let members = job.await;
            let _ = this.update(cx, |this, cx| {
                let Ok(Ok(members)) = members else {
                    slot(this).asked = false;
                    return;
                };
                nameable::learn(whose, workspace, &members, cx);
                let people = members.into_iter().map(|m| m.user);
                let mut people: Vec<_> = people.filter(|u| !u.bot && u.id != me).collect();
                people.sort_by(by_name);
                slot(this).people = Some(people);
                came(this, cx);
            });
        })
        .detach();
    }

    /// Have the pictures of who's offered made. They're drawn once they're ready.
    pub fn ask_for_pictures<V: 'static>(
        &mut self,
        client: &ClientHandle,
        rt: &Jobs,
        window: &Window,
        cx: &mut Context<V>,
        slot: fn(&mut V) -> &mut ProfileImages,
    ) {
        self.images.set_scale(window.scale_factor());
        for picture in self.offered.iter().filter_map(|user| user.avatar) {
            self.images.picture(picture, FACE, client, rt, cx, slot);
        }
    }

    pub fn images(&mut self) -> &mut ProfileImages {
        &mut self.images
    }

    /// How high the list is.
    pub fn height(&self) -> f32 {
        // Its border and what's between that and the rows, above and below.
        self.offered.len() as f32 * ROW + 6.0
    }

    /// The list. A press on one of it goes to `take`, and the keys stay where they are.
    pub fn list<V: 'static>(
        &self,
        id: &'static str,
        t: &Theme,
        cx: &mut Context<V>,
        take: fn(&mut V, usize, &mut Context<V>),
    ) -> Stateful<gpui::Div> {
        let c = t.colors;
        let rows = self.offered.iter().enumerate().map(|(ix, user)| {
            let name = name_of(Some(user));
            let is_lit = ix == self.lit;
            div()
                .id((id, ix))
                .debug_selector(move || format!("{id}-{ix}"))
                .role(Role::ListBoxOption)
                .aria_label(SharedString::from(format!("{name}, @{}", user.username)))
                .aria_selected(is_lit)
                .h(px(ROW))
                .px(Theme::space(2))
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .rounded(px(t.radius.sm))
                .cursor_pointer()
                .when(is_lit, |d| d.bg(c.selected))
                .hover(|s| s.bg(c.hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                        take(this, ix, cx);
                    }),
                )
                .child(face(Some(user), FACE, &self.images, t))
                .child(div().min_w_0().truncate().child(name))
                .child(
                    div()
                        .flex_none()
                        .text_color(c.muted)
                        .child(format!("@{}", user.username)),
                )
        });
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .role(Role::ListBox)
            .aria_label("People to mention")
            .p(px(2.0))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .text_size(px(t.size.small))
            .children(rows)
    }
}

/// Those of `people` whose username, or a word of whose name, starts with `typed`.
fn matching(people: &[UserDto], typed: &str) -> Vec<UserDto> {
    let typed = typed.to_lowercase();
    let is_meant = |user: &&UserDto| {
        let name = shown_name(user).to_lowercase();
        user.username.to_lowercase().starts_with(&typed)
            || name.split_whitespace().any(|word| word.starts_with(&typed))
    };
    let found = people.iter().filter(is_meant).take(AT_MOST);
    found.cloned().collect()
}

/// "Jonas can't see this page, so they aren't told."
pub(super) fn not_told(people: &[UserDto]) -> Option<String> {
    let (last, others) = people.split_last()?;
    let who = match others {
        [] => shown_name(last).to_owned(),
        others => {
            let others: Vec<&str> = others.iter().map(shown_name).collect();
            format!("{} and {}", others.join(", "), shown_name(last))
        }
    };
    Some(format!("{who} can’t see this page, so they aren’t told."))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::shell_fixture::person;

    #[test]
    fn people_are_offered_by_either_name() {
        let mut ada = person("Ada");
        ada.display_name = "Ada Lovelace".into();
        let people = [ada, person("Mira")];
        let names = |typed| -> Vec<String> {
            let found = matching(&people, typed).into_iter();
            found.map(|user| user.username).collect()
        };
        assert_eq!(names("").len(), 2);
        assert_eq!(names("LOVE").len(), 1);
        assert_eq!(names("mi").len(), 1);
        assert_eq!(names("ovel").len(), 0);
    }

    #[test]
    fn who_isnt_told_is_named() {
        assert_eq!(not_told(&[]), None);
        assert_eq!(
            not_told(&[person("Jonas")]).unwrap(),
            "Jonas can’t see this page, so they aren’t told."
        );
        let three = [person("Ada"), person("Mira"), person("Tom")];
        let says = not_told(&three).unwrap();
        assert!(says.starts_with("Ada, Mira and Tom can’t"), "{says}");
    }
}
