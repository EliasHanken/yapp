//! Settings › Privacy › **Games that know you**: every program of a game that may know you by a
//! number, in which community and since when, and "Forget me here" for each. Communities you've
//! left are among them: that's the only place where you'd still find those.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Role, StatefulInteractiveElement as _, Styled as _, div, px,
};
use time::OffsetDateTime;
use yapp_client_core::{ClientError, ClientHandle, ProgramThere};

use super::ai_tools::day;
use super::find::available;
use super::{SettingsEvent, SettingsPanel, SettingsTab, helper_text, section};
use crate::confirm::Confirmation;
use crate::form;
use crate::games::knowing::{FORGET, forget_ask, forgotten, not_forgotten};
use crate::icons::{Icon, icon};
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::in_view::in_view;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::note::note;
use crate::ui::problem::problem;
use crate::ui::waiting::loading;

/// What the card is called, on the page and in the search.
pub(crate) const NAME: &str = "Games that know you";

/// One of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Knows {
    pub there: ProgramThere,
    pub name: String,
    /// `None`: you've left it.
    pub community: Option<String>,
    /// It comes with YAPP, as far as the server says it.
    pub official: bool,
    pub since: OffsetDateTime,
}

impl Knows {
    fn place(&self) -> String {
        match &self.community {
            Some(community) => format!("in {community}"),
            None => "in a community you've left".to_owned(),
        }
    }
}

/// Everything that knows you, and whose it is.
async fn all(client: &ClientHandle) -> Result<Vec<Knows>, ClientError> {
    let known_to = client.who_knows_me().await?;
    let communities = client.workspaces()?;
    let mut all: Vec<Knows> = (known_to.into_iter())
        .map(|to| Knows {
            there: ProgramThere {
                workspace: to.workspace_id,
                app: to.app_id,
            },
            name: to.name,
            community: (communities.iter().find(|w| w.id == to.workspace_id))
                .map(|w| w.name.clone()),
            official: false,
            since: to.since,
        })
        .collect();
    let mut asked = HashMap::new();
    for one in all.iter_mut().filter(|one| one.community.is_some()) {
        let ProgramThere { workspace, app } = one.there;
        let apps = match asked.entry(workspace) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(new) => {
                // Unsaid, a program isn't taken for one of YAPP's.
                let apps = client.workspace_apps(workspace).await;
                new.insert(apps.map(|r| r.apps).unwrap_or_default())
            }
        };
        one.official = (apps.iter()).any(|a| a.official && a.app_id == Some(app));
    }
    Ok(all)
}

impl SettingsPanel {
    /// Fetch what knows you, where games can have a program.
    pub(super) fn load_games_that_know(&mut self, cx: &mut Context<Self>) {
        if !self.client.server_has_game_programs() {
            self.privacy.games = None;
            return;
        }
        // What's there stays until the new answer.
        if !matches!(self.privacy.games, Some(Remote::Loaded(_))) {
            self.privacy.games = Some(Remote::Loading);
        }
        let client = self.client.clone();
        let job = self.rt.spawn(async move { all(&client).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let games = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.privacy.games = Some(games);
                cx.notify();
            });
        }));
    }

    fn ask_to_be_forgotten(&mut self, by: &Knows, cx: &mut Context<Self>) {
        let ask = forget_ask(&by.name, by.community.as_deref(), by.official);
        let (there, name) = (by.there, by.name.clone());
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            this.be_forgotten(there, name.clone(), cx)
        });
        cx.emit(SettingsEvent::Confirm(confirmation));
    }

    fn be_forgotten(&mut self, there: ProgramThere, name: String, cx: &mut Context<Self>) {
        self.privacy.games_said = None;
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.forget_me(there).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.privacy.games_said = Some(match done {
                    Ok(Ok(())) => Ok(forgotten(&name)),
                    Ok(Err(e)) => Err(not_forgotten(&e)),
                    Err(e) => Err(e.to_string()),
                });
                this.load_games_that_know(cx);
                cx.notify();
            });
        }));
    }

    /// The card, where games can have a program.
    pub(super) fn render_games_that_know(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !available(&self.client, SettingsTab::Privacy, NAME) {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let card = section(&t, NAME);
        let card = match self.privacy.games.as_ref()? {
            Remote::Loading => card.child(loading("Loading…", &t)),
            Remote::Failed(why) => card.child(load_failed(
                why.clone(),
                retry_button("games-that-know-retry", &t).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.privacy.games = None;
                        this.load_games_that_know(cx);
                        cx.notify();
                    },
                )),
                &t,
            )),
            Remote::Loaded(all) if all.is_empty() => card.child(helper_text(
                "None does. A game that wants to know you again asks you first.",
                &t,
            )),
            Remote::Loaded(all) => {
                let rows = (all.iter().enumerate()).map(|(i, one)| {
                    let row = self.render_knows(i, one, cx);
                    in_view(("games-that-know", i), row).into_any_element()
                });
                card.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(Theme::space(2))
                        .children(form::with_dividers(rows, &t)),
                )
                .child(helper_text(
                    "By a number, another one in each community, and never by your name.",
                    &t,
                ))
            }
        };
        let said = self.privacy.games_said.as_ref().map(|said| match said {
            Ok(done) => (div().id("games-that-know-said").role(Role::Status))
                .aria_label(done.clone())
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(done.clone())
                .into_any_element(),
            Err(why) => (problem(why.clone(), &t).text_size(px(t.size.small))).into_any_element(),
        });
        Some(card.children(said).into_any_element())
    }

    fn render_knows(&self, i: usize, one: &Knows, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let (place, by) = (one.place(), one.clone());
        let title = format!("{} {place}", one.name);
        div()
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .py(px(2.0))
            .child(icon(Icon::Game, 16.0, c.muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(title.clone()),
                    )
                    .child(
                        note(format!("Since {}", day(&self.tz, one.since)), &t)
                            .id(("games-that-know-since", i))
                            .text_size(px(t.size.caption)),
                    ),
            )
            .child(
                div()
                    .id(("games-that-know-forget", i))
                    .role(Role::Button)
                    .aria_label(format!("{FORGET}: {title}"))
                    .focusable()
                    .tab_stop(true)
                    .flex_none()
                    .text_size(px(t.size.small))
                    .text_color(c.danger)
                    .cursor_pointer()
                    .focus_visible(|s| s.underline())
                    .on_click(cx.listener(move |this, _, _, cx| this.ask_to_be_forgotten(&by, cx)))
                    .child(FORGET),
            )
            .into_any_element()
    }
}
