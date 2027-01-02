//! How the Apps page looks: Install, the review of what an app may do, the token to
//! copy, and a card per installed app with its status, scopes, last delivery and
//! actions. Built from the kit (`crate::ui`) in the Workbench look.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use yapp_protocol::apps::{AppGameDto, InstallationDto};

use super::handover::Handover;
use super::making::WRITES;
use super::review::{Asked, Change, Review, Target};
use super::status::{State, delivery_line};
use super::{AppsEvent, AppsPage, Kind, kind_of, runs_its_games, writes};
use crate::app_scopes::scope_meaning;
use crate::dm_requests::and_list;
use crate::icons::Icon;
use crate::remote::Remote;
use crate::settings::drawn_helper_text;
use crate::theme::Theme;
use crate::ui::button::{danger_button, ghost_button, primary_button, secondary_button};
use crate::ui::check_box::check_row;
use crate::ui::empty_state::empty_state;
use crate::ui::note::note;
use crate::ui::pill;
use crate::ui::problem::{outcome, problem};
use crate::ui::property_row::{property_list, property_row};
use crate::ui::section_label::section_label;
use crate::ui::waiting::loading;
use crate::voice_rooms;

/// The box that makes an app the program of `games`, which name it as that: what it may do then,
/// and what it hears.
pub(super) fn runs(games: &[AppGameDto]) -> String {
    let there = if games.len() == 1 { "it" } else { "them" };
    format!("Run {}, and hear what people do in {there}", named(games))
}

/// All of `games`, by name: none of them is only counted, since it's a yes to each.
pub(super) fn named(games: &[AppGameDto]) -> String {
    and_list(games.iter().map(|game| game.name.as_str()).collect())
}

/// Under that box: the yes is to the app, so it holds for these too.
pub(super) const LATER_TOO: &str = "Also games that name it later.";

/// What making your own is, wherever it's offered.
pub(crate) const MAKE_YOUR_OWN: &str =
    "A page beside a channel's chat. You say what it shows, and an AI you use writes it.";
/// The same where there are bots that answer to make too.
const PANEL_OR_BOT: &str = "A page beside a channel's chat, or a bot that answers what people write \
                            to it. You say what it does, and an AI you use writes it.";

/// Above what an app asks people a yes for, as its manifest names it.
const ASKS: &str = "It will ask for a yes to";
/// In place of the button that approves.
const NEEDS_NEWER_SERVER: &str = "This server can't read all of this version, so it can't be \
                                  approved yet. Whoever runs the server has to update it first.";

impl Render for AppsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.hand_keys(window, cx);
        let t = self.theme;
        let page = div()
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .gap(Theme::space(5))
            .text_size(px(t.size.small));
        if let Some((making, _)) = &self.making {
            return page.child(making.clone());
        }
        if let Some((rooms, _)) = &self.voice_rooms {
            return page.child(rooms.clone());
        }
        let notice = self.notice.clone().map(|n| outcome(n, &t));
        page.child(note(
            format!(
                "Apps add commands, buttons and panels to {}. Each runs as a bot that may \
                 only do what you approve here.",
                self.workspace_name
            ),
            &t,
        ))
        .children((self.client.server_agents_stop()).then(|| self.render_agents(cx)))
        .children(self.render_from_yapp(cx))
        .children(self.may_make().then(|| self.render_make(cx)))
        .child(match &self.review {
            Some(review) => self.render_review(review, cx).into_any_element(),
            None => self.render_install(cx).into_any_element(),
        })
        .children(notice)
        .children(self.render_handover(cx))
        .child(self.render_installed(cx))
    }
}

impl AppsPage {
    /// Whether there are voice rooms to choose for it.
    fn plays(&self, installation: &InstallationDto) -> bool {
        self.client.server_has_bot_voice() && voice_rooms::speaks(&installation.scopes)
    }

    fn render_agents(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let says = "How they stand, and a button that stops them all, whoever's they are.";
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(Theme::space(2))
            .child(section_label("Agents", &t))
            .child(
                secondary_button("apps-agents", "Stop all agents here…", &t)
                    .debug_selector(|| "apps-agents".into())
                    .on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.emit(AppsEvent::AgentsHere(this.workspace))
                        }),
                    ),
            )
            .child(note(says, &t).text_size(px(t.size.caption)))
    }

    fn render_make(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let (title, says) = match self.client.server_makes_bots() {
            true => ("A panel or a bot of your own", PANEL_OR_BOT),
            false => ("A panel of your own", MAKE_YOUR_OWN),
        };
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(Theme::space(2))
            .child(section_label(title, &t))
            .child(
                secondary_button("apps-make", "Make your own", &t)
                    .debug_selector(|| "apps-make".into())
                    .track_focus(&self.make_button)
                    .on_click(cx.listener(|this, _, _, cx| this.make(None, cx))),
            )
            .child(note(says, &t).text_size(px(t.size.caption)))
    }

    fn render_install(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(section_label("Install an app", &t))
            .child(
                div()
                    .flex()
                    .gap(Theme::space(2))
                    .child(
                        secondary_button("apps-choose", "Choose a manifest…", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.pick_manifest(cx))),
                    )
                    .child(
                        secondary_button("apps-paste", "Paste a manifest", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.paste_manifest(cx))),
                    ),
            )
            .child(
                note(
                    if self.busy {
                        "Looking it up…"
                    } else {
                        "Its yapp-app.toml, from whoever made it. You'll see what it may do \
                         before anything is installed."
                    },
                    &t,
                )
                .text_size(px(t.size.caption)),
            )
    }

    fn render_review(&self, review: &Review, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        review_card(
            review,
            self.busy,
            "apps",
            &self.theme,
            cx,
            |this, cx| this.approve(cx),
            |this, cx| this.cancel_review(cx),
        )
    }

    fn render_handover(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let h = self.handover.as_ref()?;
        Some(handover_box(
            h,
            "apps",
            &self.theme,
            cx,
            |this, cx| this.copy_token(cx),
            |this, cx| this.copy_webhook_secret(cx),
            |this, cx| this.forget_handover(cx),
        ))
    }

    fn render_installed(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let body: AnyElement = match &self.installations {
            Remote::Loading => loading("Loading…", &t).into_any_element(),
            Remote::Failed(why) => problem(why.clone(), &t).into_any_element(),
            Remote::Loaded(list) if list.is_empty() => empty_state(
                Icon::Apps,
                "No apps yet",
                Some("Install one from its manifest above.".into()),
                &t,
            )
            .id("apps-empty")
            .role(Role::Status)
            .aria_label("No apps yet")
            .into_any_element(),
            Remote::Loaded(list) => div()
                .id("apps-installed")
                .role(Role::List)
                .aria_label("Installed apps")
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .children(
                    list.iter()
                        .enumerate()
                        .map(|(ix, i)| self.render_installation(ix, i, cx)),
                )
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(section_label("Installed", &t))
            .child(body)
            .into_any_element()
    }

    fn render_installation(
        &self,
        ix: usize,
        i: &InstallationDto,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let state = State::of(i);
        let (delivery, failed) = delivery_line(i.last_delivery.as_ref(), |s| self.local_time(s));
        let scopes = if i.scopes.is_empty() {
            "Nothing beyond being a member".to_owned()
        } else {
            i.scopes
                .iter()
                .map(|s| scope_meaning(s))
                .collect::<Vec<_>>()
                .join(" · ")
        };
        let is_game = self.is_a_game(i);
        let (enable_label, of_it) = match (i.enabled, is_game) {
            (true, false) => ("Disable", "Disable"),
            (false, false) => ("Enable", "Enable"),
            (true, true) => ("Pause", "Pause"),
            (false, true) => ("Go on", "Go on with"),
        };
        let enable = !i.enabled;
        let doing = match state {
            State::Off if is_game => "Paused",
            state => state.label(),
        };
        let remove = if i.official { "Remove" } else { "Uninstall" };
        let id = i.id;
        let (upgrade, token, uninstall) = (i.clone(), i.clone(), i.clone());
        let yours = self.made_by_you(i);
        let (written, run) = (i.clone(), i.clone());
        // The app an app card asked about stands out.
        let pointed = self.pointed == Some(i.bot.id);
        card(&t)
            .when(pointed, |d| d.border_color(c.accent_text))
            .id(("apps-installation", ix))
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!(
                "{} {}, version {}, {}{}",
                i.bot.display_name,
                pill::spoken(i.official),
                i.version,
                doing,
                match (i.needs_token, i.made_by) {
                    (true, Some(_)) => ", no computer linked",
                    (true, None) => ", needs a new token",
                    _ => "",
                }
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(
                        div()
                            .text_size(px(t.size.body))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(i.bot.display_name.clone()),
                    )
                    .child(pill::bot_tag(i.official, &t))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(c.muted)
                            .child(format!("@{} · {}", i.bot.username, i.version)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(match state {
                                State::On => c.success,
                                State::Off => c.muted,
                                State::SwitchedOff => c.danger,
                                State::NeedsNewerServer => c.warning,
                            })
                            .child(doing),
                    ),
            )
            .children(i.pending_upgrade.as_ref().map(|p| {
                let waits = match p.needs_newer_server {
                    true => format!("Version {} needs a newer server.", p.version),
                    false => format!("Version {} is waiting for your approval.", p.version),
                };
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(note(waits, &t).text_color(c.warning))
                    .child(
                        crate::form::link(("apps-upgrade", ix), "Review", c.accent_text, &t)
                            .aria_label(format!(
                                "Review version {} of {}",
                                p.version, i.bot.display_name
                            ))
                            .on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.review_upgrade(&upgrade, cx)
                                }),
                            ),
                    )
            }))
            .children(i.needs_token.then(|| {
                let line = match i.made_by {
                    Some(_) => "No computer is linked to it: its bot is offline until one is.",
                    None => "Needs a new token: its bot is offline until it has one.",
                };
                div().text_color(c.warning).child(line)
            }))
            .child(
                property_list(&t)
                    .text_size(px(t.size.small))
                    .children(
                        (i.sends_to.clone()).map(|host| property_row("Sends events to", host, &t)),
                    )
                    .child(property_row("May", scopes, &t))
                    .child(property_row(
                        "Events",
                        div()
                            .when(failed, |d| d.text_color(c.danger))
                            .child(delivery),
                        &t,
                    ))
                    .child(property_row(
                        "Installed",
                        self.local_time(i.installed_at.unix_timestamp()),
                        &t,
                    )),
            )
            .children(
                (i.made_by.is_some() && self.client.server_makes_apps()).then(|| {
                    check_row(("apps-writes", ix), WRITES, writes(i), &t)
                        .on_click(cx.listener(move |this, _, _, cx| this.let_write(&written, cx)))
                }),
            )
            .children((!i.games.is_empty()).then(|| {
                let row = check_row(("apps-games", ix), runs(&i.games), runs_its_games(i), &t)
                    .aria_description(LATER_TOO)
                    .on_click(cx.listener(move |this, _, _, cx| this.let_run_its_games(&run, cx)));
                let later = drawn_helper_text(LATER_TOO, &t).pl(Theme::space(7));
                div().flex().flex_col().child(row).child(later)
            }))
            .children((is_game && i.enabled).then(|| {
                let does = format!(
                    "Pause: everyone who plays {} here gets up, and nobody can play it here \
                     until you press Go on.",
                    i.bot.display_name
                );
                note(does, &t)
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(Theme::space(2))
                    .child(
                        secondary_button(("apps-enable", ix), enable_label, &t)
                            // Each card has these: they say whose they are.
                            .aria_label(format!("{of_it} {}", i.bot.display_name))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.set_enabled(id, enable, cx)),
                            ),
                    )
                    .children(yours.then(|| {
                        let (name, kind) = (i.bot.display_name.clone(), kind_of(i));
                        let label = match kind {
                            Kind::Panel => "How to start it",
                            Kind::Bot => "Open its page",
                        };
                        secondary_button(("apps-start", ix), label, &t)
                            // Each card has one.
                            .aria_label(format!("{label}: {name}"))
                            .when_some(self.start_buttons.get(&id), |d, keys| d.track_focus(keys))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.start(id, name.clone(), kind, cx)
                            }))
                    }))
                    .children(self.plays(i).then(|| {
                        let (bot, name) = (i.bot.id, i.bot.display_name.clone());
                        secondary_button(("apps-voice-rooms", ix), "Voice rooms", &t)
                            .aria_label(SharedString::from(voice_rooms::title(&name)))
                            .when_some(self.voice_buttons.get(&bot), |d, keys| d.track_focus(keys))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.show_voice_rooms(bot, name.clone(), cx)
                            }))
                    }))
                    // The server gives YAPP's own bots theirs, and a code gives yours its own.
                    .when(!i.official && !yours, |d| {
                        d.child(
                            secondary_button(("apps-token", ix), "New token", &t)
                                .aria_label(format!("New token for {}", i.bot.display_name))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.ask_for_new_token(&token, cx)
                                })),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        danger_button(("apps-uninstall", ix), remove, &t)
                            .aria_label(format!("{remove} {}", i.bot.display_name))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ask_to_uninstall(&uninstall, cx)
                            })),
                    ),
            )
    }
}

/// What an admin approves, as a card: the app's name, version and id, everything it
/// will be able to do and ask people a yes for (what an upgrade adds marked New), a note, and
/// the approve and Cancel buttons, which call `approve` and `cancel` on the page `V`. `prefix`
/// keeps its controls' ids apart from another page's. Nobody approves here what the server
/// can't read.
pub(crate) fn review_card<V: 'static>(
    review: &Review,
    busy: bool,
    prefix: &'static str,
    t: &Theme,
    cx: &mut Context<V>,
    approve: fn(&mut V, &mut Context<V>),
    cancel: fn(&mut V, &mut Context<V>),
) -> Stateful<Div> {
    let title = match review.target {
        Target::Upgrade(_) => format!("Upgrade {} to {}?", review.name, review.version),
        _ => format!("Install {} {}?", review.name, review.version),
    };
    let label = if busy { "Working…" } else { review.action() };
    card(t)
        .id(SharedString::from(format!("{prefix}-review")))
        .role(Role::Group)
        .aria_label(SharedString::from(title.clone()))
        .child(
            div()
                .text_size(px(t.size.body))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(match &review.description {
            Some(d) => note(format!("{} · {d}", review.manifest_id), t),
            None => note(review.manifest_id.clone(), t),
        })
        .child(section_label("It will be able to", t))
        .child(scope_list(&review.scopes, &review.new_scopes, t))
        .when(!review.asks.is_empty(), |d| {
            d.child(section_label(ASKS, t))
                .child(ask_list(&review.asks, t))
        })
        .when(!review.no_longer.is_empty(), |d| {
            let gone = review.no_longer.join(" · ");
            d.child(note(format!("No longer asks for a yes to: {gone}"), t))
        })
        .when(review.needs_newer_server, |d| {
            d.child(problem(NEEDS_NEWER_SERVER, t))
        })
        .children(review.note.clone().map(|n| note(n, t)))
        .child(
            div()
                .flex()
                .gap(Theme::space(2))
                .children((!review.needs_newer_server).then(|| {
                    primary_button(
                        SharedString::from(format!("{prefix}-approve")),
                        label,
                        !busy,
                        t,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| approve(this, cx)))
                }))
                .child(
                    secondary_button(SharedString::from(format!("{prefix}-cancel")), "Cancel", t)
                        .on_click(cx.listener(move |this, _, _, cx| cancel(this, cx))),
                ),
        )
}

/// What `scopes` let an app do, a line each in plain words, those in `new` marked New;
/// a line saying so when there are none.
pub(crate) fn scope_list(scopes: &[String], new: &[String], t: &Theme) -> Stateful<Div> {
    let c = t.colors;
    div()
        .id("scope-list")
        .when(!scopes.is_empty(), |d| d.role(Role::List))
        .flex()
        .flex_col()
        .gap(Theme::space(1))
        .when(scopes.is_empty(), |d| {
            d.child(note("Nothing beyond being a member.", t))
        })
        .children(scopes.iter().map(|scope| {
            let may = scope_meaning(scope);
            let said = match new.contains(scope) {
                true => format!("{may}, new"),
                false => may.to_owned(),
            };
            div()
                .id(SharedString::from(format!("scope-{scope}")))
                .role(Role::ListItem)
                .aria_label(SharedString::from(said))
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .child(div().text_color(c.muted).child("•"))
                .child(div().min_w_0().child(may.to_owned()))
                .when(new.contains(scope), |d| d.child(pill::tag("New", t)))
        }))
}

/// What an app asks people a yes for, a line each: its title, its id as the card in the chat
/// has it, and a mark where an upgrade changes it.
fn ask_list(asks: &[Asked], t: &Theme) -> Stateful<Div> {
    let c = t.colors;
    div()
        .id("ask-list")
        .role(Role::List)
        .aria_label(ASKS)
        .flex()
        .flex_col()
        .gap(Theme::space(1))
        .children(asks.iter().map(|asked| {
            let (mark, before) = match &asked.change {
                Change::Nothing => (None, None),
                Change::New => (Some("New"), None),
                Change::Changed(before) => (Some("Changed"), Some(format!("Before: {before}"))),
            };
            let quiet = |words: String| {
                div()
                    .min_w_0()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(words)
            };
            div()
                .id(SharedString::from(format!("ask-{}", asked.action.id)))
                .role(Role::ListItem)
                .aria_label(SharedString::from(asked.said()))
                .flex()
                .gap(Theme::space(2))
                .child(div().text_color(c.muted).child("•"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_x(Theme::space(2))
                                .child(div().min_w_0().child(asked.action.title.clone()))
                                .child(quiet(asked.action.id.clone()))
                                .children(mark.map(|mark| pill::tag(mark, t))),
                        )
                        .children(before.map(quiet)),
                )
        }))
}

/// The secrets just made, to copy and never drawn: Copy token and Copy webhook secret
/// (whichever `h` holds) and Done, calling `copy_token`, `copy_secret` and `done` on the
/// page `V`. `prefix` keeps its controls' ids apart from another page's.
pub(crate) fn handover_box<V: 'static>(
    h: &Handover,
    prefix: &'static str,
    t: &Theme,
    cx: &mut Context<V>,
    copy_token: fn(&mut V, &mut Context<V>),
    copy_secret: fn(&mut V, &mut Context<V>),
    done: fn(&mut V, &mut Context<V>),
) -> Stateful<Div> {
    let secret = h.has_webhook_secret();
    let token = h.has_token();
    let title = match token {
        true => format!("Token for {}", h.bot),
        false => format!("Webhook secret for {}", h.bot),
    };
    let id = |what: &str| SharedString::from(format!("{prefix}-{what}"));
    card(t)
        .id(id("handover"))
        .role(Role::Group)
        .aria_label(SharedString::from(title.clone()))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
        .child(note(
            if !token {
                "Give it to whoever runs the bot, for checking webhooks. It's shown only now."
            } else if secret {
                "Give these to whoever runs the bot: the token as YAPP_BOT_TOKEN, and the \
                 webhook secret if it takes events by webhook. They're shown only now."
            } else {
                "Give it to whoever runs the bot, as YAPP_BOT_TOKEN or saved as \
                 .yapp/bot-token. It's shown only now; New token makes another."
            },
            t,
        ))
        .child(
            div()
                .flex()
                .gap(Theme::space(2))
                .when(token, |d| {
                    d.child(
                        primary_button(id("copy-token"), "Copy token", true, t)
                            .on_click(cx.listener(move |this, _, _, cx| copy_token(this, cx))),
                    )
                })
                .when(secret, |d| {
                    d.child(
                        secondary_button(id("copy-secret"), "Copy webhook secret", t)
                            .on_click(cx.listener(move |this, _, _, cx| copy_secret(this, cx))),
                    )
                })
                .child(
                    ghost_button(id("handover-done"), "Done", t)
                        .on_click(cx.listener(move |this, _, _, cx| done(this, cx))),
                ),
        )
}

/// A framed block for one thing: an app, a review, a token.
pub(crate) fn card(t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(Theme::space(3))
        .p(Theme::space(3))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(t.colors.line)
}
