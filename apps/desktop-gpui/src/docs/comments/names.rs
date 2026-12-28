//! The people offered while a name is typed after an `@` in a comment.

use gpui::{Context, Entity, Focusable as _};
use yapp_client_core::composer::ListKey;
use yapp_domain::mention_at;
use yapp_protocol::http::UserDto;

use super::{Comments, Place};
use crate::blocking::shown_name;
use crate::friends::by_name;
use crate::text_input::TextInput;

/// So many are offered before the name is typed further.
const AT_MOST: usize = 6;

/// Who's offered, and where.
#[derive(Default)]
pub(super) struct Names {
    /// Everyone in the workspace but bots and you, once somebody typed an `@`.
    people: Option<Vec<UserDto>>,
    asked: bool,
    pub(super) offered: Vec<UserDto>,
    pub(super) place: Option<Place>,
    pub(super) lit: usize,
    /// Closed with Escape: not offered again for this name.
    hushed: bool,
}

impl Names {
    /// Offer nobody. Whether somebody was.
    pub(super) fn close(&mut self) -> bool {
        let was_open = !self.offered.is_empty();
        self.offered.clear();
        self.hushed = was_open;
        was_open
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

impl Comments {
    /// What's in the box at `place`, or where the caret is in it, is another.
    pub(super) fn typed(&mut self, place: Place, cx: &mut Context<Self>) {
        let Some(input) = self.input(place).cloned() else {
            return;
        };
        let typed = {
            let input = input.read(cx);
            let at = mention_at(input.text(), input.cursor());
            at.map(|(_, typed)| typed.to_owned())
        };
        self.names.hushed &= typed.is_some();
        let offered = match &typed {
            Some(typed) if !self.names.hushed => {
                self.ask_who_there_is(cx);
                matching(self.names.people.as_deref().unwrap_or_default(), typed)
            }
            _ => Vec::new(),
        };
        if self.names.offered != offered {
            self.names.lit = 0;
        }
        input.update(cx, |input, _| input.set_list_open(!offered.is_empty()));
        self.names.offered = offered;
        self.names.place = Some(place);
        cx.notify();
    }

    /// The people of the workspace, asked for once. If that fails, it's asked at the next letter.
    fn ask_who_there_is(&mut self, cx: &mut Context<Self>) {
        if self.names.asked {
            return;
        }
        let Some(workspace) = self.live.now().doc.map(|doc| doc.workspace_id) else {
            return;
        };
        self.names.asked = true;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.members(workspace).await });
        cx.spawn(async move |this, cx| {
            let members = job.await;
            let _ = this.update(cx, |this, cx| {
                let Ok(Ok(members)) = members else {
                    this.names.asked = false;
                    return;
                };
                let me = this.client.user_id();
                let people = members.into_iter().map(|m| m.user);
                let mut people: Vec<_> = people.filter(|u| !u.bot && u.id != me).collect();
                people.sort_by(by_name);
                this.names.people = Some(people);
                if let Some(place) = this.names.place {
                    this.typed(place, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn name_key(&mut self, key: ListKey, cx: &mut Context<Self>) {
        let Some(last) = self.names.offered.len().checked_sub(1) else {
            return;
        };
        let lit = self.names.lit.min(last);
        self.names.lit = match key {
            ListKey::Up => lit.checked_sub(1).unwrap_or(last),
            ListKey::Down if lit == last => 0,
            ListKey::Down => lit + 1,
            ListKey::Home => 0,
            ListKey::End => last,
            ListKey::Enter | ListKey::Tab => return self.take_name(lit, cx),
            ListKey::Escape => return,
        };
        cx.notify();
    }

    /// Write the name of the one offered at `ix`.
    pub(super) fn take_name(&mut self, ix: usize, cx: &mut Context<Self>) {
        let place = self.names.place;
        let input: Option<Entity<TextInput>> = place.and_then(|p| self.input(p).cloned());
        let (Some(input), Some(user)) = (input, self.names.offered.get(ix)) else {
            return;
        };
        let name = format!("@{} ", user.username);
        input.update(cx, |input, cx| {
            let at = mention_at(input.text(), input.cursor()).map(|(range, _)| range);
            if let Some(range) = at {
                input.replace(range, &name, cx);
            }
        });
    }

    /// The box the names are offered under has the keys.
    pub(super) fn offers_names(&self, place: Place, window: &gpui::Window, cx: &gpui::App) -> bool {
        let input = self
            .input(place)
            .filter(|_| self.names.place == Some(place));
        !self.names.offered.is_empty()
            && input.is_some_and(|input| input.focus_handle(cx).is_focused(window))
    }
}

#[cfg(test)]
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
}
