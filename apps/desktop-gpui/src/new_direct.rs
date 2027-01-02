//! "New message": pick one or more people you share a workspace with, and open your
//! conversation with them (created if needed).

use std::collections::BTreeSet;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, ParentElement, Render, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{ChannelId, MAX_DIRECT_MEMBERS, UserId};
use yapp_protocol::http::UserDto;

use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::people::matches_query;
use crate::remote::Remote;
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::check_box::check_box;
use crate::ui::empty_state::{empty_state, moves_row};
use crate::ui::focus::reachable;
use crate::ui::in_view::{follow_within, in_view};
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::waiting::loading;

pub enum NewDirectEvent {
    Dismiss,
    Opened(ChannelId),
    /// Nobody to message: look for them by username.
    AddFriend,
    /// Nobody to message: invite them to the open workspace.
    InvitePeople,
}

/// How whoever opened the dialog may find someone, when there's nobody to message.
#[derive(Clone, Copy, Debug, Default)]
pub struct MayFind {
    /// The server has friends.
    pub add_friends: bool,
    /// They may invite people to the open workspace.
    pub invite: bool,
}

impl EventEmitter<NewDirectEvent> for NewDirectDialog {}

pub struct NewDirectDialog {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    may: MayFind,
    filter: Entity<TextInput>,
    people: Remote<Vec<UserDto>>,
    chosen: BTreeSet<UserId>,
    error: Option<String>,
    busy: bool,
    focus: FocusHandle,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl NewDirectDialog {
    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| TextInput::new("Find people", input_colors(&theme), cx));
        let subs = vec![
            cx.subscribe_in(&filter, window, |this, _, _: &Submit, window, cx| {
                this.submit(window, cx)
            }),
            cx.subscribe(&filter, |_, _, _: &Cancel, cx| {
                cx.emit(NewDirectEvent::Dismiss)
            }),
            cx.subscribe(&filter, |_, _, _: &Changed, cx| cx.notify()),
        ];
        window.focus(&filter.focus_handle(cx), cx);
        let job = {
            let client = client.clone();
            rt.spawn(async move { client.people().await })
        };
        let load = cx.spawn(async move |this, cx| {
            let people = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.people = people;
                cx.notify();
            });
        });
        NewDirectDialog {
            theme,
            rt,
            client,
            may: MayFind::default(),
            filter,
            people: Remote::Loading,
            chosen: BTreeSet::new(),
            error: None,
            busy: false,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::default(),
            _subs: subs,
            _tasks: vec![load],
        }
    }

    /// With what whoever opened it `may` do when there's nobody to message.
    pub fn offering(mut self, may: MayFind) -> Self {
        self.may = may;
        self
    }

    /// People shown for the current filter.
    fn visible(&self, cx: &App) -> Vec<UserDto> {
        let Remote::Loaded(people) = &self.people else {
            return Vec::new();
        };
        let query = self.filter.read(cx).text();
        people
            .iter()
            .filter(|p| matches_query(p, query))
            .cloned()
            .collect()
    }

    fn toggle(&mut self, user: UserId, cx: &mut Context<Self>) {
        if !self.chosen.remove(&user) {
            if self.chosen.len() + 1 >= MAX_DIRECT_MEMBERS {
                self.error = Some(format!(
                    "A conversation has at most {MAX_DIRECT_MEMBERS} people, you included."
                ));
                cx.notify();
                return;
            }
            self.chosen.insert(user);
        }
        self.error = None;
        cx.notify();
    }

    /// Enter in the filter: with nobody chosen yet, pick the only match.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chosen.is_empty() {
            if let [only] = self.visible(cx).as_slice() {
                self.chosen.insert(only.id);
            } else {
                return;
            }
        }
        self.start(window, cx);
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.chosen.is_empty() {
            return;
        }
        let users: Vec<UserId> = self.chosen.iter().copied().collect();
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.open_direct(&users).await });
        self.busy = true;
        self.error = None;
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = match job.await {
                Ok(r) => r.map_err(|e| errors::user_message(&e, "the server")),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(channel) => cx.emit(NewDirectEvent::Opened(channel)),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_person(
        &self,
        ix: usize,
        person: &UserDto,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let chosen = self.chosen.contains(&person.id);
        let id = person.id;
        div()
            .id(("person", ix))
            .debug_selector(|| format!("person-{ix}"))
            .role(Role::CheckBox)
            .aria_label(SharedString::from(person.display_name.clone()))
            .aria_toggled(if chosen {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .map(reachable)
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .px(Theme::space(3))
            .py(px(6.0))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(c.bg)
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(id, cx)))
            .child(check_box(&t, chosen))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(person.display_name.clone()),
            )
            .child(
                div()
                    .text_color(c.muted)
                    .child(format!("@{}", person.username)),
            )
    }
}

impl NewDirectDialog {
    /// As if the server had said that you can message `people`.
    #[cfg(test)]
    pub(crate) fn pretend_people(&mut self, people: Vec<UserDto>, cx: &mut Context<Self>) {
        self._tasks.clear();
        self.people = Remote::Loaded(people);
        cx.notify();
    }

    /// Nobody to message: the ways to find someone.
    fn render_nobody(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let title = "No one to message yet";
        let hint = match (self.may.add_friends, self.may.invite) {
            (false, false) => "People you share a workspace with show up here.",
            _ => "Friends and people you share a workspace with show up here.",
        };
        let friend = self.may.add_friends.then(|| {
            button::secondary_button("new-direct-add-friend", "Add a friend", &t)
                .debug_selector(|| "new-direct-add-friend".to_owned())
                .on_click(cx.listener(|_, _, _, cx| cx.emit(NewDirectEvent::AddFriend)))
        });
        let invite = self.may.invite.then(|| {
            button::secondary_button("new-direct-invite", "Invite people", &t)
                .debug_selector(|| "new-direct-invite".to_owned())
                .on_click(cx.listener(|_, _, _, cx| cx.emit(NewDirectEvent::InvitePeople)))
        });
        empty_state(Icon::Members, title, Some(hint.into()), &t)
            .children(moves_row(friend.into_iter().chain(invite)))
            .id("new-direct-nobody")
            .role(Role::Status)
            .aria_label(title)
    }
}

impl Focusable for NewDirectDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.filter.focus_handle(cx)
    }
}

impl Render for NewDirectDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let body: Vec<AnyElement> = match &self.people {
            Remote::Loading => {
                let loading = loading("Loading people…", &t);
                vec![loading.into_any_element()]
            }
            Remote::Failed(e) => vec![problem(e.clone(), &t).into_any_element()],
            Remote::Loaded(all) if all.is_empty() => {
                vec![self.render_nobody(cx).into_any_element()]
            }
            Remote::Loaded(_) => {
                let visible = self.visible(cx);
                if visible.is_empty() {
                    let none = div().text_color(c.muted).child("No one matches.");
                    vec![none.into_any_element()]
                } else {
                    let rows = visible.iter().enumerate();
                    rows.map(|(i, p)| {
                        in_view(("person", i), self.render_person(i, p, cx)).into_any_element()
                    })
                    .collect()
                }
            }
        };
        let label: SharedString = match (self.busy, self.chosen.len()) {
            (true, _) => "Opening…".into(),
            (false, 0 | 1) => "Message".into(),
            (false, n) => format!("Message {n} people").into(),
        };
        form::trap_focus(div().id("new-direct"), &self.focus)
            .role(Role::Dialog)
            .aria_label("New message")
            .w(px(400.0))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .child(
                div()
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("New message"),
            )
            .child(form::field("To", &self.filter, &t, window, cx))
            .child(
                div()
                    .on_children_prepainted(follow_within(&self.scroll))
                    .id("people")
                    .debug_selector(|| "people".into())
                    .role(Role::List)
                    .aria_label("People")
                    .max_h(px(280.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(body)
                    .scrolls_with(&self.scroll, &t),
            )
            .when_some(self.error.clone(), |d, e| {
                d.child(problem(e, &t).font_weight(FontWeight::MEDIUM))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(
                        button::secondary_button("new-direct-cancel", "Cancel", &t)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(NewDirectEvent::Dismiss))),
                    )
                    .child(
                        button::primary_button(
                            "new-direct-start",
                            label,
                            !self.busy && !self.chosen.is_empty(),
                            &t,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{KeyDownEvent, KeyUpEvent, Keystroke, TestAppContext};

    use super::*;
    use crate::form::testing::{distinct, offline_client, tab_stops};

    fn person(name: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: name.to_lowercase(),
            display_name: name.into(),
            avatar: None,
            bot: false,
        }
    }

    /// The dialog once it knows there's nobody, opened by someone who `may`, and what it
    /// asked for.
    fn alone(
        cx: &mut TestAppContext,
        may: MayFind,
        press: &'static str,
    ) -> (Vec<String>, Vec<&'static str>) {
        let (rt, client, _dir) = offline_client();
        let handle = crate::job::Jobs::on(rt.handle());
        let (view, cx) = cx.add_window_view(|window, cx| {
            NewDirectDialog::new(handle, client, Theme::load(true), window, cx).offering(may)
        });
        let heard: std::rc::Rc<std::cell::RefCell<Vec<&'static str>>> = Default::default();
        let log = heard.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &NewDirectEvent, _| {
                log.borrow_mut().push(match event {
                    NewDirectEvent::Dismiss => "dismiss",
                    NewDirectEvent::Opened(_) => "opened",
                    NewDirectEvent::AddFriend => "add",
                    NewDirectEvent::InvitePeople => "invite",
                });
            })
            .detach();
        });
        view.update(cx, |d, cx| {
            d._tasks.clear();
            d.people = Remote::Loaded(Vec::new());
            cx.notify();
        });
        cx.run_until_parked();
        let offered = crate::a11y_tree::tree(cx).buttons_in("No one to message yet");
        if let Some(at) = cx.debug_bounds(press) {
            cx.simulate_click(at.center(), gpui::Modifiers::none());
        }
        let heard = heard.borrow().clone();
        (offered, heard)
    }

    #[gpui::test]
    fn with_nobody_to_message_it_offers_the_ways_to_find_someone(cx: &mut TestAppContext) {
        let may = MayFind {
            add_friends: true,
            invite: true,
        };
        let (offered, heard) = alone(cx, may, "new-direct-invite");
        assert_eq!(offered, ["Add a friend", "Invite people"]);
        assert_eq!(heard, ["invite"]);
        let may = MayFind {
            add_friends: true,
            invite: false,
        };
        let (offered, heard) = alone(cx, may, "new-direct-add-friend");
        assert_eq!(offered, ["Add a friend"]);
        assert_eq!(heard, ["add"]);
        let (offered, _) = alone(cx, MayFind::default(), "new-direct-invite");
        assert!(offered.is_empty(), "neither is theirs to do");
    }

    #[gpui::test]
    fn tab_walks_the_people_and_the_buttons_and_space_chooses_someone(cx: &mut TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let (rt, client, _dir) = offline_client();
        let handle = crate::job::Jobs::on(rt.handle());
        let (view, cx) = cx.add_window_view(|window, cx| {
            NewDirectDialog::new(handle, client, Theme::load(true), window, cx)
        });
        // Two people, without asking the (absent) server.
        let markus = person("Markus");
        view.update(cx, |d, cx| {
            d._tasks.clear();
            d.people = Remote::Loaded(vec![markus.clone(), person("Ida")]);
            cx.notify();
        });
        cx.run_until_parked();
        let (dialog, filter) =
            view.read_with(cx, |d, cx| (d.focus.clone(), d.filter.focus_handle(cx)));

        // Markus, Ida, Cancel, Message, then the filter again.
        let stops = tab_stops(cx, &dialog, 5);
        assert_eq!(stops[4], filter, "Tab wraps back to the filter");
        assert_eq!(distinct(&stops), 5);

        cx.simulate_keystrokes("tab");
        let space = Keystroke::parse("space").expect("a key");
        cx.simulate_event(KeyDownEvent {
            keystroke: space.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(KeyUpEvent { keystroke: space });
        assert!(
            view.read_with(cx, |d, _| d.chosen.contains(&markus.id)),
            "Space on Markus chooses Markus"
        );
    }
}
