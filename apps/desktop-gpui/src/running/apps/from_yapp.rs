//! From YAPP: the bots that come with the server's program and run beside it, on top of
//! the Apps page. Each says what it may do, what it reads and what it can't, beside its
//! Add button, so that one click is the approval; no token appears. Only people who may
//! add apps get this page, and the server lists the bots to nobody else.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_app_manifest::Manifest;
use yapp_domain::AppId;
use yapp_protocol::apps::{AppDto, Approval, InstallationDto};
use yapp_protocol::official::OfficialAppsResponse;

use super::AppsPage;
use super::review::{Review, where_panels_go};
use super::view::card;
use crate::app_scopes::{cannot, reads, scope_meaning};
use crate::errors;
use crate::icons::{Icon, icon};
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::button::{danger_button, primary_button, secondary_button};
use crate::ui::note::note;
use crate::ui::pill;
use crate::ui::problem::problem;
use crate::ui::property_row::{property_list, property_row};
use crate::ui::section_label::section_label;

/// How whoever runs the server starts the bots.
const GUIDE: &str =
    "https://github.com/EliasHanken/yapp/blob/main/docs/self-hosting.md#yapps-own-bots-optional";
/// Shown in place of the Add buttons while nothing would answer.
const NOT_RUNNING: &str = "This server isn't running YAPP's bots right now, so there's nothing to \
                           add. Whoever runs the server can start them.";

/// One of YAPP's bots as its row shows it.
pub(super) struct Offer {
    name: String,
    description: String,
    /// "Post messages, and … · Add slash commands, …".
    pub(super) may: String,
    /// What it reads, and what it can't do.
    pub(super) reads: String,
    pub(super) cannot: String,
    /// What it asks people a yes for, if anything.
    pub(super) asks: Option<String>,
    /// How to start using it: its first command.
    command: Option<String>,
    /// Its panels, by name.
    panels: Vec<String>,
    app: AppId,
    pub(super) approval: Approval,
}

impl Offer {
    /// `app` to offer, or why it can't be.
    pub(super) fn of(app: &AppDto) -> Result<Offer, String> {
        let review = Review::install(app, None)?;
        let manifest = Manifest::from_json(&app.manifest.to_string());
        // What it may read is said on its own line.
        let does = review.scopes.iter().filter(|s| !s.ends_with(":read"));
        let asks = (review.asks.iter()).map(|a| format!("{} ({})", a.action.title, a.action.id));
        let asks = asks.collect::<Vec<_>>().join(" · ");
        Ok(Offer {
            asks: (!asks.is_empty()).then(|| format!("For a yes to: {asks}")),
            may: does
                .map(|s| scope_meaning(s))
                .collect::<Vec<_>>()
                .join(" · "),
            reads: sentence(&reads(&review.scopes)),
            cannot: sentence(&cannot(&review.scopes)),
            command: (manifest.ok()).and_then(|m| m.commands().first().map(|c| c.name.clone())),
            panels: review.panels.clone(),
            app: app.id,
            approval: review.approval(),
            description: review.description.unwrap_or_default(),
            name: review.name,
        })
    }

    /// What to do next, once it's added, for someone who manages channels or not.
    pub(super) fn added(&self, manages_channels: bool) -> String {
        let line = match &self.command {
            Some(command) => format!(
                "{} is added. Type /{command} in a channel to use it. To use it in a private \
                 channel, add it there first.",
                self.name
            ),
            None => format!("{} is added.", self.name),
        };
        [Some(line), where_panels_go(&self.panels, manages_channels)]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// "Read your messages, listen in on calls", or "Nothing".
fn sentence(parts: &[&str]) -> String {
    let all = parts.join("; ");
    let mut chars = all.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "Nothing".to_owned(),
    }
}

impl AppsPage {
    /// The section, or nothing where the server has none of YAPP's bots to offer.
    pub(super) fn render_from_yapp(&self, cx: &mut Context<Self>) -> Option<Div> {
        let t = self.theme;
        let c = t.colors;
        let muted = |text: &'static str| div().text_color(c.muted).child(text).into_any_element();
        let body = match self.from_yapp.as_ref()? {
            Remote::Loading => muted("Loading…"),
            Remote::Failed(why) => div()
                .flex()
                .items_center()
                .gap(Theme::space(3))
                .child(problem(why.clone(), &t))
                .child(
                    secondary_button("from-yapp-again", "Try again", &t)
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                )
                .into_any_element(),
            Remote::Loaded(ours) if ours.running && ours.apps.is_empty() => return None,
            Remote::Loaded(ours) => self.render_offers(ours, cx).into_any_element(),
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .child(section_label("From YAPP", &t))
                .child(body),
        )
    }

    fn render_offers(&self, ours: &OfficialAppsResponse, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let rows: Vec<AnyElement> = (ours.apps.iter().enumerate())
            .map(|(ix, app)| match Offer::of(app) {
                Ok(offer) => self.render_offer(ix, offer, ours.running, cx),
                Err(why) => (problem(why, &t).id(("from-yapp-unread", ix)))
                    .text_color(t.colors.muted)
                    .into_any_element(),
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .children((!ours.running).then(|| not_running(&t)))
            .child(
                div()
                    .id("from-yapp")
                    .role(Role::List)
                    .aria_label("From YAPP")
                    .flex()
                    .flex_col()
                    .gap(Theme::space(3))
                    .children(rows),
            )
    }

    fn render_offer(
        &self,
        ix: usize,
        offer: Offer,
        running: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let installed = match &self.installations {
            Remote::Loaded(all) => all.iter().find(|i| i.app_id == offer.app).cloned(),
            _ => None,
        };
        let known = matches!(self.installations, Remote::Loaded(_));
        let button = match installed {
            Some(installed) => Some(self.render_added(ix, installed, cx)),
            // Until it's known whether it's here already, there's nothing to press.
            None if running && known => Some(self.render_add(ix, &offer, cx)),
            None => None,
        };
        card(&t)
            .id(("from-yapp-app", ix))
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!(
                "{} {}. {}",
                offer.name,
                pill::spoken(true),
                offer.description
            )))
            .child(
                // In a small window the button goes under the name.
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(
                        div()
                            .text_size(px(t.size.body))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(offer.name.clone()),
                    )
                    .child(pill::bot_tag(true, &t).flex_none())
                    .children(button.map(|button| div().ml_auto().child(button))),
            )
            .child(
                div()
                    .debug_selector(|| "from-yapp-says".to_owned())
                    .text_color(c.muted)
                    .child(offer.description.clone()),
            )
            .child(
                property_list(&t)
                    .text_size(px(t.size.small))
                    .child(property_row("May", offer.may.clone(), &t))
                    .children((offer.asks.clone()).map(|asks| property_row("Asks", asks, &t)))
                    .child(property_row("Reads", offer.reads.clone(), &t))
                    .child(property_row("Can't", offer.cannot.clone(), &t)),
            )
            .into_any_element()
    }

    fn render_add(&self, ix: usize, offer: &Offer, cx: &mut Context<Self>) -> AnyElement {
        let label = if self.busy { "Adding…" } else { "Add" };
        let (app, approval) = (offer.app, offer.approval.clone());
        let (name, added) = (offer.name.clone(), offer.added(self.manages_channels));
        primary_button(("from-yapp-add", ix), label, !self.busy, &self.theme)
            .aria_label(SharedString::from(format!("{label} {name}")))
            .on_click(
                cx.listener(move |this, _, _, cx| {
                    this.add(app, approval.clone(), added.clone(), cx)
                }),
            )
            .into_any_element()
    }

    /// It's here: a tick that says so, and Remove.
    fn render_added(
        &self,
        ix: usize,
        installed: InstallationDto,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let remove = format!("Remove {}", installed.bot.display_name);
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(1))
                    .text_color(c.success)
                    .child(icon(Icon::Check, 12.0, c.success))
                    .child("Added"),
            )
            .child(
                danger_button(("from-yapp-remove", ix), "Remove", &t)
                    .debug_selector(|| "from-yapp-remove".to_owned())
                    .aria_label(SharedString::from(remove))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.ask_to_uninstall(&installed, cx)),
                    ),
            )
            .into_any_element()
    }

    /// Add `app` to the workspace, approving exactly what its row showed; `added` says it
    /// worked.
    pub(super) fn add(
        &mut self,
        app: AppId,
        approval: Approval,
        added: String,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.notice = None;
        let (client, workspace) = (self.client.clone(), self.workspace);
        let job = (self.rt).spawn(async move {
            client
                .install_app(workspace, app, approval, None)
                .await
                .map(drop)
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.notice = Some(match done {
                    Ok(Ok(())) => Ok(added),
                    Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                    Err(e) => Err(e.to_string()),
                });
                this.changed(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// The line in place of buttons that would do nothing.
fn not_running(t: &Theme) -> Div {
    let c = t.colors;
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(Theme::space(1))
        .child(note(NOT_RUNNING, t))
        .child(
            crate::form::link("from-yapp-guide", "How to start them", c.accent_text, t)
                .on_click(|_, _, cx| cx.open_url(GUIDE)),
        )
}
