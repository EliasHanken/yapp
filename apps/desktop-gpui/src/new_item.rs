//! "New workspace", "Join a workspace" and "New channel" dialogs: a name (for channels,
//! public or private, text or voice) or an invite link. A new workspace may start from a
//! template (beta slice 6), where the server has them. On success the shell opens the
//! result.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{
    ChannelId, ChannelKind, ChannelMedium, ChannelName, WorkspaceId, WorkspaceTemplate,
};

use crate::errors;
use crate::form;
use crate::icons::{Icon, icon};
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::focus::reachable;
use crate::ui::icon_button::icon_button;
use crate::ui::in_view::in_view;
use crate::ui::over_buttons::{self, over_buttons};
use crate::ui::problem::{not_yet, problem};

mod icons;

use icons::Icons;

/// A name for a workspace, as an example.
const EXAMPLE: &str = "Board game club";

/// What the dialog creates.
#[derive(Clone)]
pub enum NewItem {
    Workspace,
    /// Join an existing workspace with an invite link.
    Join,
    Channel {
        workspace: WorkspaceId,
        workspace_name: String,
    },
}

pub enum NewItemEvent {
    Dismiss,
    /// Created or joined: open it, in `landing` if the link named a channel.
    OpenWorkspace {
        workspace: WorkspaceId,
        landing: Option<ChannelId>,
    },
    CreatedChannel(ChannelId),
    /// Show this dialog instead (e.g. from New workspace to Join).
    SwitchTo(NewItem),
}

impl EventEmitter<NewItemEvent> for NewItemDialog {}

pub struct NewItemDialog {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    item: NewItem,
    name: Entity<TextInput>,
    private: bool,
    /// Text, voice (it also has a text chat) or a forum.
    medium: ChannelMedium,
    /// What a new workspace starts with.
    template: WorkspaceTemplate,
    /// The icon it starts with.
    icons: Icons,
    error: Option<String>,
    busy: bool,
    /// How far what's over its buttons is scrolled.
    scroll: ScrollHandle,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
}

impl NewItemDialog {
    #[cfg(test)]
    pub(crate) fn item(&self) -> &NewItem {
        &self.item
    }

    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        item: NewItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = match item {
            NewItem::Workspace => EXAMPLE,
            NewItem::Join => "https://chat.example.org/i/yapp_i_…",
            NewItem::Channel { .. } => "game-night",
        };
        let name = cx.new(|cx| TextInput::new(placeholder, input_colors(&theme), cx));
        let subs = vec![
            cx.subscribe_in(&name, window, |this, _, _: &Submit, window, cx| {
                this.submit(window, cx)
            }),
            cx.subscribe(&name, |_, _, _: &Cancel, cx| cx.emit(NewItemEvent::Dismiss)),
            // Re-render the channel name preview as it is typed.
            cx.subscribe(&name, |this, _, _: &Changed, cx| {
                this.error = None;
                if matches!(this.item, NewItem::Workspace) {
                    this.icons.named(&this.icon_name(cx));
                }
                cx.notify();
            }),
        ];
        window.focus(&name.focus_handle(cx), cx);
        NewItemDialog {
            theme,
            rt,
            client,
            item,
            name,
            private: false,
            medium: ChannelMedium::Text,
            template: WorkspaceTemplate::Blank,
            icons: Icons::new(EXAMPLE),
            error: None,
            busy: false,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            _subs: subs,
            _task: None,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let name = self.name.read(cx).text().to_owned();
        if matches!(self.item, NewItem::Join)
            && let Err(problem) = form::check_invite(&name)
        {
            self.error = Some(problem);
            cx.notify();
            return;
        }
        let client = self.client.clone();
        let kind = if self.private {
            ChannelKind::Private
        } else {
            ChannelKind::Public
        };
        let medium = self.medium;
        let template = self.template;
        let look = self.has_icons().then(|| self.icons.chosen());
        let job = match self.item.clone() {
            NewItem::Workspace => self.rt.spawn(async move {
                let made = match client.server_has_welcome() {
                    true => client.create_workspace_from(&name, template, look).await,
                    false => client.create_workspace(&name).await,
                };
                made.map(|workspace| NewItemEvent::OpenWorkspace {
                    workspace,
                    landing: None,
                })
            }),
            NewItem::Join => self.rt.spawn(async move {
                client
                    .join_workspace(&name)
                    .await
                    .map(|joined| NewItemEvent::OpenWorkspace {
                        workspace: joined.workspace,
                        landing: joined.landing,
                    })
            }),
            NewItem::Channel { workspace, .. } => self.rt.spawn(async move {
                client
                    .create_channel(workspace, &name, kind, medium)
                    .await
                    .map(NewItemEvent::CreatedChannel)
            }),
        };
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = match job.await {
                Ok(r) => r.map_err(|e| errors::user_message(&e, "the server")),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(created) => cx.emit(created),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Whether it gets an icon here: a new workspace, on a server that has looks.
    fn has_icons(&self) -> bool {
        matches!(self.item, NewItem::Workspace) && self.client.server_has_looks()
    }

    /// For channels: the name as it will be saved, or why it can't be.
    fn channel_preview(&self, cx: &App) -> Option<Result<String, String>> {
        let NewItem::Channel { .. } = self.item else {
            return None;
        };
        let text = self.name.read(cx).text();
        if text.trim().is_empty() {
            return None;
        }
        Some(
            ChannelName::parse(text)
                .map(|n| format!("#{}", n.as_str()))
                .map_err(|e| errors::sentence(&e.to_string())),
        )
    }
}

/// A template's icon in the picker.
fn template_icon(template: WorkspaceTemplate) -> Icon {
    match template {
        WorkspaceTemplate::Blank => Icon::Channel,
        WorkspaceTemplate::Friends => Icon::Members,
        WorkspaceTemplate::Gaming => Icon::Voice,
        WorkspaceTemplate::Study => Icon::File,
        WorkspaceTemplate::OpenSource => Icon::Code,
    }
}

/// The element id of a template's card.
fn template_id(template: WorkspaceTemplate) -> &'static str {
    match template {
        WorkspaceTemplate::Blank => "template-blank",
        WorkspaceTemplate::Friends => "template-friends",
        WorkspaceTemplate::Gaming => "template-gaming",
        WorkspaceTemplate::Study => "template-study",
        WorkspaceTemplate::OpenSource => "template-open-source",
    }
}

impl NewItemDialog {
    /// For a new workspace on a server with templates: one card per template, Blank
    /// first and chosen until another is.
    fn render_templates(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !matches!(self.item, NewItem::Workspace) || !self.client.server_has_welcome() {
            return None;
        }
        let t = self.theme;
        let cards = WorkspaceTemplate::ALL.into_iter().map(|kind| {
            let template = kind.template();
            form::choice_card(
                template_id(kind),
                template_icon(kind),
                template.title,
                template.summary.into(),
                self.template == kind,
                &t,
            )
            .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                this.template = kind;
                cx.notify();
            }))
        });
        let cards = cards.enumerate();
        let cards = cards.map(|(at, card)| in_view(("new-item-template", at), card));
        Some(
            div()
                .id("workspace-template")
                .role(Role::RadioGroup)
                .aria_label("Start from")
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .child(div().font_weight(FontWeight::MEDIUM).child("Start from"))
                .children(cards),
        )
    }
}

impl Focusable for NewItemDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl Render for NewItemDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let title: SharedString = match &self.item {
            NewItem::Workspace => "New workspace".into(),
            NewItem::Join => "Join a workspace".into(),
            NewItem::Channel { workspace_name, .. } => {
                format!("New channel in {workspace_name}").into()
            }
        };
        let audience = match &self.item {
            NewItem::Channel { workspace_name, .. } => Some(workspace_name.clone()),
            _ => None,
        };
        let joining = matches!(self.item, NewItem::Join);
        let button: SharedString = match (joining, self.busy) {
            (true, true) => "Joining…",
            (true, false) => "Join",
            (false, true) => "Creating…",
            (false, false) => "Create",
        }
        .into();
        let field_label = if joining { "Invite link" } else { "Name" };
        let subtitle = match self.item {
            NewItem::Workspace => "A home for your group, with its own channels and members.",
            NewItem::Join => "Paste the link someone in the workspace sent you.",
            NewItem::Channel { .. } => "A place to talk about one thing.",
        };
        let private = self.private;
        let medium = self.medium;
        let forums = self.client.server_has_forums();
        let preview = self.channel_preview(cx).map(|p| match p {
            Ok(name) => div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .text_color(c.muted)
                .child(icon(
                    match (medium, private) {
                        (ChannelMedium::Voice, _) => Icon::Voice,
                        (ChannelMedium::Forum, _) => Icon::Thread,
                        (_, true) => Icon::PrivateChannel,
                        (_, false) => Icon::Channel,
                    },
                    12.0,
                    c.muted,
                ))
                .child(name.trim_start_matches('#').to_owned()),
            Err(why) => div().child(not_yet(why, &t)),
        });
        let parts = div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(in_view(
                "new-item-top",
                form::dialog_header(
                    title.clone(),
                    Some(subtitle.into()),
                    icon_button("new-item-close", Icon::Close, "Close (Esc)", &t)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(NewItemEvent::Dismiss))),
                    &t,
                ),
            ))
            .child(in_view(
                "new-item-name",
                div()
                    .flex()
                    .items_end()
                    .gap(Theme::space(3))
                    .children(self.has_icons().then(|| self.render_chosen_icon(cx)))
                    .child(div().flex_1().min_w_0().child(form::field(
                        field_label,
                        &self.name,
                        &t,
                        window,
                        cx,
                    ))),
            ))
            .children(preview)
            .children((self.has_icons()).then(|| in_view("new-item-icons", self.render_icons(cx))))
            .children(self.render_templates(cx))
            .when_some(audience, |d, workspace_name| {
                let choose = |private: bool| {
                    cx.listener(move |this: &mut Self, _, _, cx| {
                        this.private = private;
                        cx.notify();
                    })
                };
                let choose_medium = |medium: ChannelMedium| {
                    cx.listener(move |this: &mut Self, _, _, cx| {
                        this.medium = medium;
                        cx.notify();
                    })
                };
                d.child(in_view(
                    "new-item-medium",
                    div()
                        .id("channel-medium")
                        .role(Role::RadioGroup)
                        .aria_label("What it's for")
                        .flex()
                        .gap(Theme::space(2))
                        .child(
                            form::choice_card(
                                "medium-text",
                                Icon::Channel,
                                "Text",
                                "Messages and files".into(),
                                medium == ChannelMedium::Text,
                                &t,
                            )
                            .on_click(choose_medium(ChannelMedium::Text)),
                        )
                        .child(
                            form::choice_card(
                                "medium-voice",
                                Icon::Voice,
                                "Voice",
                                "Talk, with a text chat".into(),
                                medium == ChannelMedium::Voice,
                                &t,
                            )
                            .on_click(choose_medium(ChannelMedium::Voice)),
                        )
                        // Only on a server that has forums.
                        .when(forums, |d| {
                            d.child(
                                form::choice_card(
                                    "medium-forum",
                                    Icon::Thread,
                                    "Forum",
                                    "Posts with titles, and replies".into(),
                                    medium == ChannelMedium::Forum,
                                    &t,
                                )
                                .on_click(choose_medium(ChannelMedium::Forum)),
                            )
                        }),
                ))
                .child(in_view(
                    "new-item-access",
                    div()
                        .id("channel-access")
                        .role(Role::RadioGroup)
                        .aria_label("Who can see it")
                        .flex()
                        .gap(Theme::space(2))
                        .child(
                            form::choice_card(
                                "access-public",
                                Icon::Channel,
                                "Public",
                                format!("Everyone in {workspace_name}").into(),
                                !private,
                                &t,
                            )
                            .on_click(choose(false)),
                        )
                        .child(
                            form::choice_card(
                                "access-private",
                                Icon::PrivateChannel,
                                "Private",
                                "Only people you add".into(),
                                private,
                                &t,
                            )
                            .on_click(choose(true)),
                        ),
                ))
            });
        let buttons =
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(Theme::space(2))
                .when(matches!(self.item, NewItem::Workspace), |d| {
                    d.child(
                        div()
                            .id("switch-to-join")
                            .role(Role::Button)
                            .aria_label("Have an invite link? Join instead")
                            .map(reachable)
                            .flex_1()
                            .text_color(c.accent_text)
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .focus_visible(|s| s.underline())
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(NewItemEvent::SwitchTo(NewItem::Join))
                            }))
                            .child("Have an invite link? Join instead"),
                    )
                })
                .child(
                    button::secondary_button("new-item-cancel", "Cancel", &t)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(NewItemEvent::Dismiss))),
                )
                .child(
                    button::primary_button("new-item-create", button, !self.busy, &t)
                        .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                );
        // Why it didn't work stays in sight with them.
        let bottom = div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .when_some(self.error.clone(), |d, e| {
                d.child(problem(e, &t).font_weight(FontWeight::MEDIUM))
            })
            .child(in_view("new-item-buttons", buttons));
        form::trap_focus(div().id("new-item"), &self.focus)
            .debug_selector(|| "new-item".to_owned())
            .role(Role::Dialog)
            .aria_label(title)
            .w(px(400.0))
            .max_h(over_buttons::room(window))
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
            .children(over_buttons(
                "new-item-parts",
                &self.scroll,
                parts,
                bottom,
                &t,
            ))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};
    use yapp_domain::{Role, WorkspaceId};
    use yapp_protocol::look::{IconDto, LookDto};

    use super::*;
    use crate::a11y_tree;
    use crate::form::testing::{distinct, offline_client, tab_stops};
    use crate::shell::ModalKind;
    use crate::shell_fixture::{self, Opened, workspace};
    use crate::ui::in_view::place_of_focused;

    fn open(
        item: NewItem,
        cx: &mut TestAppContext,
    ) -> (Entity<NewItemDialog>, &mut VisualTestContext, impl Sized) {
        cx.update(crate::keys::bind_keys);
        let (rt, client, dir) = offline_client();
        let handle = crate::job::Jobs::on(rt.handle());
        let (view, cx) = cx.add_window_view(|window, cx| {
            NewItemDialog::new(handle, client, Theme::load(true), item, window, cx)
        });
        cx.run_until_parked();
        (view, cx, (rt, dir))
    }

    fn walk(
        view: &Entity<NewItemDialog>,
        cx: &mut VisualTestContext,
        presses: usize,
    ) -> Vec<FocusHandle> {
        let (dialog, name) = view.read_with(cx, |d, cx| (d.focus.clone(), d.name.focus_handle(cx)));
        assert!(
            cx.update(|window, _| name.is_focused(window)),
            "opens in the name"
        );
        let stops = tab_stops(cx, &dialog, presses);
        assert_eq!(stops.last(), Some(&name), "and Tab wraps back to it");
        stops
    }

    /// "New workspace" with all it can have, in a window this big.
    fn in_a_window(cx: &mut TestAppContext, width: f32, height: f32) -> Opened<'_> {
        let ours = vec![workspace("Gamers", Role::Owner, &["general"])];
        let mut o = shell_fixture::open(cx, ours, Vec::new());
        o.cx.simulate_resize(gpui::size(px(width), px(height)));
        o.shell(|s, window, cx| {
            let (id, me) = (s.workspaces[0].id, s.workspaces[0].standing);
            s.client.pretend_all_to_run(id, me);
            s.open_new_item(NewItem::Workspace, window, cx);
        });
        o
    }

    fn create_is_in_sight(o: &mut Opened<'_>, height: f32) {
        o.cx.run_until_parked();
        let buttons = o.cx.debug_bounds("dialog-buttons").expect("drawn");
        assert!(buttons.size.height > px(20.0), "{buttons:?}");
        assert!(buttons.bottom() < px(height), "{buttons:?}");
    }

    /// Before anything is scrolled, in a usual window and in a low one.
    #[gpui::test]
    fn create_is_in_sight_from_the_start(cx: &mut TestAppContext) {
        for (width, height) in [(1200.0, 800.0), (560.0, 400.0)] {
            let mut o = in_a_window(cx, width, height);
            create_is_in_sight(&mut o, height);
            let scroll = o.shell(|s, _, cx| {
                let dialog = s.modal_view::<NewItemDialog>(ModalKind::NewItem);
                dialog.expect("open").read(cx).scroll.clone()
            });
            assert!(scroll.max_offset().y > px(0.0), "the rest scrolls");
        }
    }

    /// In a low window the room over the dialog goes to what's in it.
    #[gpui::test]
    fn in_the_smallest_window_it_has_most_of_the_height(cx: &mut TestAppContext) {
        let mut top = |height| {
            let o = in_a_window(cx, crate::NARROWEST_WINDOW, height);
            o.cx.run_until_parked();
            o.cx.debug_bounds("new-item").expect("drawn").top()
        };
        assert!(top(400.0) <= px(40.0));
        assert_eq!(top(800.0), px(crate::shell::MODAL_TOP));
    }

    /// Where there's room for all of it nothing scrolls, and the dialog is no higher.
    #[gpui::test]
    fn with_room_enough_nothing_scrolls(cx: &mut TestAppContext) {
        let mut o = in_a_window(cx, 1200.0, 1400.0);
        create_is_in_sight(&mut o, 1000.0);
        let scroll = o.shell(|s, _, cx| {
            let dialog = s.modal_view::<NewItemDialog>(ModalKind::NewItem);
            dialog.expect("open").read(cx).scroll.clone()
        });
        assert_eq!(scroll.max_offset().y, px(0.0));
    }

    /// In a low window each stop of Tab is scrolled to, and none is behind the buttons.
    #[gpui::test]
    fn the_keys_stay_in_sight_in_a_low_window(cx: &mut TestAppContext) {
        let o = in_a_window(cx, crate::NARROWEST_WINDOW, 400.0);
        let mut names = Vec::new();
        for _ in 0..20 {
            o.cx.simulate_keystrokes("tab");
            o.cx.run_until_parked();
            let tree = a11y_tree::tree(o.cx);
            let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
            let name = on.and_then(|n| n.label.clone()).unwrap_or_default();
            let at = o.cx.update(|window, cx| place_of_focused(window, cx));
            let at = at.unwrap_or_else(|| panic!("where {name} is isn't known"));
            assert!(
                at.top() >= px(0.0) && at.bottom() <= px(400.0),
                "{name}: {at:?}"
            );
            let buttons = o.cx.debug_bounds("dialog-buttons").expect("drawn");
            let is_one = ["Have an invite link? Join instead", "Cancel", "Create"];
            let in_front = is_one.contains(&name.as_str()) || at.bottom() <= buttons.top();
            assert!(in_front, "{name}: {at:?} behind {buttons:?}");
            names.push(name);
        }
        for name in ["Shuffle", "Create", "Close (Esc)", "Name"] {
            assert!(names.iter().any(|n| n == name), "{name}: {names:?}");
        }
    }

    #[gpui::test]
    fn tab_walks_the_new_channel_dialog_and_wraps_inside_it(cx: &mut TestAppContext) {
        let item = NewItem::Channel {
            workspace: WorkspaceId::new(),
            workspace_name: "Gamers".into(),
        };
        let (view, cx, _keep) = open(item, cx);
        // Text, Voice, Public, Private, Cancel, Create, Close, then the name again.
        let stops = walk(&view, cx, 8);
        assert_eq!(distinct(&stops), 8);
    }

    #[gpui::test]
    fn tab_walks_the_new_workspace_dialog_and_wraps_inside_it(cx: &mut TestAppContext) {
        let (view, cx, _keep) = open(NewItem::Workspace, cx);
        // Join instead, Cancel, Create, Close, then the name again.
        let stops = walk(&view, cx, 5);
        assert_eq!(distinct(&stops), 5);
        let tree = a11y_tree::tree(cx);
        assert!(
            tree.with_role("RadioButton").is_empty(),
            "no icon to choose on a server without looks"
        );
    }

    #[gpui::test]
    fn an_icon_is_chosen_with_the_keys_and_stays_while_you_type(cx: &mut TestAppContext) {
        let (view, cx, _keep) = open(NewItem::Workspace, cx);
        view.update_in(cx, |dialog, _, cx| {
            (dialog.client).pretend_look(WorkspaceId::new(), LookDto::default());
            cx.notify();
        });
        cx.simulate_input("Night Owls");
        let chosen = |cx: &mut VisualTestContext| -> Vec<String> {
            let tree = a11y_tree::tree(cx);
            let icons = tree.with_role("Image").into_iter();
            icons.filter_map(|n| n.label.clone()).collect()
        };
        assert!(!chosen(cx)[0].contains("owl"));
        // Past the three made-up ones and any emoji before it.
        let owl = |cx: &mut VisualTestContext| {
            let tree = a11y_tree::tree(cx);
            let on = tree
                .nodes
                .iter()
                .find(|n| Some(&n.key) == tree.focus.as_ref());
            on.and_then(|n| n.label.clone())
                .is_some_and(|label| label.starts_with("owl on"))
        };
        for _ in 0..8 {
            if owl(cx) {
                break;
            }
            cx.simulate_keystrokes("tab");
        }
        assert!(owl(cx), "Tab comes to the owl");
        cx.simulate_keystrokes("enter");
        let keystroke = gpui::Keystroke::parse("enter").expect("a key");
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
        assert!(
            chosen(cx)[0].starts_with("Its icon: owl on"),
            "{:?}",
            chosen(cx)
        );
        let name = view.read_with(cx, |d, _| d.name.clone());
        name.update(cx, |name, cx| name.set_text("Night", cx));
        cx.run_until_parked();
        assert!(chosen(cx)[0].starts_with("Its icon: owl on"));
        let look = view.read_with(cx, |d, _| d.icons.chosen());
        assert_eq!(
            look.icon,
            IconDto::Emoji {
                emoji: "🦉".into()
            }
        );
    }
}
