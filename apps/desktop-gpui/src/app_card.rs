//! An app's card (M3): what an app at work in the workspace is, and honestly what it can
//! see and do. It shows the app's name with its Bot tag, its description, every scope
//! it was approved for in plain words, its commands, and who added it and when. Owners
//! and admins also get Manage app. It floats where a person's profile card
//! would (`profile_card::opening` opens and closes both), and members open it from an
//! app in the Details panel.
//!
//! [`card`] draws it from an [`AppCardContent`] and reports its buttons through a
//! callback, so it can be drawn and tested without the shell.

mod model;

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, Div, FocusHandle, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, RenderImage, Role, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_protocol::apps::WorkspaceAppDto;

pub(crate) use model::{AppCardAction, added_line, usable_here};

use crate::app_scopes::scope_meaning;
use crate::avatar;
use crate::form::{self, FocusNextField, FocusPrevField};
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::button::secondary_button;
use crate::ui::focus::reachable;
use crate::ui::note::note;
use crate::ui::pill::{bot_tag, official_meaning, tag};
use crate::ui::section_label::section_label;

/// The picture's size on the card.
pub const PICTURE: f32 = 48.0;

/// Everything an app card shows.
pub struct AppCardContent {
    pub app: WorkspaceAppDto,
    /// The server it runs on, as people know it.
    pub server: String,
    /// Its bot's picture made at [`PICTURE`], once it's here.
    pub picture: Option<Arc<RenderImage>>,
    /// Who added it and when ([`added_line`]).
    pub added: String,
    /// Its commands that can be used in the open channel ([`usable_here`]): those are
    /// buttons, the rest only listed.
    pub usable: Vec<String>,
    /// May you manage it (the workspace's owner and admins)?
    pub can_manage: bool,
}

type OnAction = Rc<dyn Fn(AppCardAction, &mut Window, &mut App)>;

/// The card, its buttons reporting to `on`. It tracks `focus`, and Tab and Shift+Tab
/// go round its buttons without leaving it.
pub fn card(
    content: AppCardContent,
    focus: &FocusHandle,
    on: OnAction,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let (ahead, back) = (focus.clone(), focus.clone());
    div()
        .id("app-card")
        .key_context(form::KEY_CONTEXT)
        .track_focus(focus)
        .on_action(move |_: &FocusNextField, window, cx| {
            form::step_focus_within(&ahead, true, window, cx)
        })
        .on_action(move |_: &FocusPrevField, window, cx| {
            form::step_focus_within(&back, false, window, cx)
        })
        .role(Role::Dialog)
        .aria_label(SharedString::from(format!("App {}", content.app.name)))
        .w(px(crate::profile_card::WIDTH))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(c.line)
        .bg(c.panel)
        .text_color(c.text)
        .text_size(px(t.size.body))
        .shadow_lg()
        .p(Theme::space(4))
        .flex()
        .flex_col()
        .gap(Theme::space(4))
        .child(identity(&content, t))
        .child(abilities(&content.app.scopes, t))
        .children(commands(&content, on.clone(), t))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .pt(Theme::space(3))
                .border_t_1()
                .border_color(c.line)
                .child(note(content.added.clone(), t).text_size(px(t.size.small)))
                .when(content.can_manage, |d| {
                    d.child(
                        secondary_button("app-card-manage", "Manage app", t)
                            .debug_selector(|| "Manage".to_owned())
                            .on_click(move |_, window, cx| on(AppCardAction::Manage, window, cx)),
                    )
                }),
        )
}

/// Picture, name with its Bot tag, @username, then its description.
fn identity(content: &AppCardContent, t: &Theme) -> Div {
    let c = t.colors;
    let app = &content.app;
    div()
        .flex()
        .flex_col()
        .gap(Theme::space(3))
        .child(
            div()
                .flex()
                .items_center()
                .gap(Theme::space(3))
                .child(avatar::avatar(&app.bot, content.picture.clone(), PICTURE))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(Theme::space(2))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(t.size.title))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(app.name.clone()),
                                )
                                .child(bot_tag(app.official, t)),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(t.size.small))
                                .text_color(c.muted)
                                .child(format!("@{}", app.bot.username)),
                        ),
                ),
        )
        .when_some(app.description.clone(), |d, text| {
            d.child(
                note(text, t)
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .text_color(c.soft),
            )
        })
        .when(app.official, |d| {
            let meaning = SharedString::from(official_meaning(&content.server));
            d.child(
                div()
                    .id("app-card-official")
                    .role(Role::Label)
                    .aria_value(meaning.clone())
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(meaning),
            )
        })
}

/// "What it can do": every scope it was approved for, in plain words.
fn abilities(scopes: &[String], t: &Theme) -> Div {
    let c = t.colors;
    let line = |(ix, scope): (usize, &String)| {
        let text = SharedString::from(scope_meaning(scope).to_owned());
        div()
            .id(("app-card-ability", ix))
            .role(Role::ListItem)
            .aria_label(text.clone())
            .flex()
            .items_start()
            .gap(Theme::space(2))
            .child(
                div()
                    .flex_none()
                    .pt(px(3.0))
                    .child(icon(Icon::Check, 12.0, c.muted)),
            )
            // `flex_1` and `min_w_0` let a long line wrap inside the card instead of
            // keeping its full width and running past the edge.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .text_color(c.soft)
                    .child(text),
            )
    };
    let lines: Vec<Stateful<Div>> = match scopes.is_empty() {
        true => {
            vec![note("Nothing: it can't read or post anything here.", t).text_color(c.soft)]
        }
        false => scopes.iter().enumerate().map(line).collect(),
    };
    div()
        .flex()
        .flex_col()
        .gap(Theme::space(2))
        .child(section_label("What it can do", t))
        .child(
            div()
                .id("app-card-abilities")
                .role(Role::List)
                .aria_label("What it can do")
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .text_size(px(t.size.small))
                .children(lines),
        )
}

/// Its commands, each with what it does; those usable here start it in the composer.
fn commands(content: &AppCardContent, on: OnAction, t: &Theme) -> Option<Div> {
    let c = t.colors;
    let app = &content.app;
    if app.commands.is_empty() {
        return None;
    }
    let rows = app.commands.iter().enumerate().map(|(ix, command)| {
        let typed = format!("/{}", command.name);
        let usable = content.usable.contains(&command.name);
        // A button says it too.
        let said = (!usable).then(|| format!("{typed}: {}", command.description));
        let chip = match usable {
            true => {
                let on = on.clone();
                let name = command.name.clone();
                div()
                    .id(("app-card-command", ix))
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!(
                        "Use {typed}: {}",
                        command.description
                    )))
                    .map(reachable)
                    .debug_selector({
                        let typed = typed.clone();
                        move || typed.clone()
                    })
                    .flex_none()
                    .px(px(6.0))
                    .rounded(px(t.radius.xs))
                    .border_1()
                    .border_color(c.line)
                    .bg(c.hover)
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .hover(|s| s.border_color(c.accent_text))
                    .focus_visible(|s| s.border_color(c.focus_ring))
                    .on_click(move |_, window, cx| {
                        on(AppCardAction::UseCommand(name.clone()), window, cx)
                    })
                    .child(typed)
                    .into_any_element()
            }
            false => tag(typed, t).into_any_element(),
        };
        div()
            .id(("app-card-command-line", ix))
            .when_some(said, |d, said| {
                d.role(Role::Note).aria_label(SharedString::from(said))
            })
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .child(chip)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(command.description.clone()),
            )
    });
    Some(
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(section_label("Commands", t))
            .children(rows),
    )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Context, IntoElement, Render, TestAppContext};
    use time::macros::datetime;
    use yapp_domain::UserId;
    use yapp_protocol::apps::AppCommandDto;
    use yapp_protocol::http::UserDto;

    use super::*;
    use crate::a11y_tree;

    fn dice() -> WorkspaceAppDto {
        WorkspaceAppDto {
            app_id: None,
            bot: UserDto {
                id: UserId::new(),
                username: "dice-bot".into(),
                display_name: "Dice".into(),
                avatar: None,
                bot: true,
            },
            name: "Dice".into(),
            description: Some("Rolls dice for everyone to see".into()),
            added_by: None,
            added_at: datetime!(2026-12-16 10:00 UTC),
            commands: ["roll", "flip"]
                .iter()
                .map(|n| AppCommandDto {
                    name: (*n).into(),
                    description: format!("Does {n}"),
                    options: vec![],
                })
                .collect(),
            scopes: vec!["commands".into(), "messages:write".into()],
            official: false,
            made_by_you: false,
        }
    }

    type Heard = Rc<RefCell<Vec<AppCardAction>>>;

    struct Card {
        can_manage: bool,
        official: bool,
        heard: Heard,
        focus: FocusHandle,
    }

    impl Render for Card {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let heard = self.heard.clone();
            let content = AppCardContent {
                app: WorkspaceAppDto {
                    app_id: None,
                    official: self.official,
                    ..dice()
                },
                server: "chat.example.org".into(),
                picture: None,
                added: "Added by Alice · 16 December 2026".into(),
                usable: vec!["roll".into()],
                can_manage: self.can_manage,
            };
            div().size_full().child(card(
                content,
                &self.focus,
                Rc::new(move |a, _, _| heard.borrow_mut().push(a)),
                &Theme::load(true),
            ))
        }
    }

    fn draw(
        cx: &mut TestAppContext,
        can_manage: bool,
        official: bool,
    ) -> (&mut gpui::VisualTestContext, Heard) {
        cx.update(crate::keys::bind_keys);
        let heard = Heard::default();
        let log = heard.clone();
        let (_, cx) = cx.add_window_view(move |_, cx| Card {
            can_manage,
            official,
            heard: log,
            focus: cx.focus_handle(),
        });
        cx.run_until_parked();
        (cx, heard)
    }

    fn buttons(cx: &mut gpui::VisualTestContext) -> Vec<String> {
        a11y_tree::tree(cx)
            .with_role("Button")
            .iter()
            .map(|b| b.label.clone().unwrap_or_default())
            .collect()
    }

    #[gpui::test]
    fn a_member_sees_what_the_app_can_do_and_uses_its_commands(cx: &mut TestAppContext) {
        let (cx, heard) = draw(cx, false, false);
        let tree = a11y_tree::tree(cx);
        assert!(tree.with_role("Label").is_empty(), "not one of YAPP's own");
        assert_eq!(tree.one("Dialog").label.as_deref(), Some("App Dice"));
        assert_eq!(
            tree.one("List").label.as_deref(),
            Some("What it can do"),
            "the scopes, in words"
        );
        for may in [
            "Add slash commands, and answer them and its buttons",
            "Post messages, and edit and delete its own",
        ] {
            assert!(tree.has("ListItem", may), "{may}");
        }
        tree.explains(&[
            "Rolls dice for everyone to see",
            "/flip: Does flip",
            "Added by Alice · 16 December 2026",
        ]);
        // Only the command that reaches the bot here is a button; no Manage for members.
        assert_eq!(buttons(cx), ["Use /roll: Does roll"]);

        let bounds = cx.debug_bounds("/roll").expect("drawn");
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        assert_eq!(
            heard.borrow().last(),
            Some(&AppCardAction::UseCommand("roll".into()))
        );
    }

    #[gpui::test]
    fn one_of_yapps_own_says_what_official_means_and_on_which_server(cx: &mut TestAppContext) {
        let (cx, _) = draw(cx, false, true);
        a11y_tree::tree(cx)
            .labelled("Official: comes with YAPP and runs on this server, chat.example.org.");
    }

    #[gpui::test]
    fn owners_and_admins_can_manage_it_in_settings(cx: &mut TestAppContext) {
        let (cx, heard) = draw(cx, true, false);
        assert_eq!(buttons(cx), ["Use /roll: Does roll", "Manage app"]);
        let bounds = cx.debug_bounds("Manage").expect("drawn");
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        assert_eq!(heard.borrow().last(), Some(&AppCardAction::Manage));
    }
}
