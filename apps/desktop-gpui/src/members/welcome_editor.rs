//! The members panel's welcome page editor (beta slice 6), for owners and admins: what
//! the workspace is, its rules and the channels it suggests. Changed rules are a new
//! version that everyone else agrees to again, so saving them asks first, in place:
//! "Save and ask again".

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{
    ChannelId, ChannelKind, Description, MAX_DESCRIPTION_CHARS, MAX_RULES_CHARS,
    MAX_SUGGESTED_CHANNELS, Rules, WorkspaceId,
};

use crate::errors;
use crate::remote::Remote;
use crate::text_input::{Changed, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::check_box::check_row;

pub(crate) struct WelcomeEditor {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    workspace: WorkspaceId,
    description: Entity<TextInput>,
    rules: Entity<TextInput>,
    /// The public channels that may be suggested, in sidebar order.
    channels: Vec<(ChannelId, String)>,
    /// The ones suggested, in order.
    chosen: Vec<ChannelId>,
    /// The rules as saved, to tell a change from a stray space.
    saved_rules: Rules,
    loaded: Remote<()>,
    /// Changed rules wait for a second press: everyone will be asked again.
    confirming: bool,
    busy: bool,
    note: Option<Result<String, String>>,
    _tasks: Vec<Task<()>>,
}

impl WelcomeEditor {
    pub(crate) fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        workspace: WorkspaceId,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = crate::shell::input_colors(&theme);
        let description =
            cx.new(|cx| TextInput::new("What this workspace is about", colors, cx).multiline(4));
        let rules = cx.new(|cx| {
            TextInput::new("One rule per line, like: Be kind.", colors, cx).multiline(10)
        });
        for input in [&description, &rules] {
            cx.subscribe(input, |this: &mut Self, _, _: &Changed, cx| {
                this.confirming = false;
                this.note = None;
                cx.notify();
            })
            .detach();
        }
        let channels = client
            .workspaces()
            .ok()
            .and_then(|all| all.into_iter().find(|w| w.id == workspace))
            .map(|w| {
                w.channels
                    .into_iter()
                    .filter(|c| c.kind == ChannelKind::Public)
                    .map(|c| (c.id, c.name))
                    .collect()
            })
            .unwrap_or_default();
        let mut editor = WelcomeEditor {
            theme,
            rt,
            client,
            workspace,
            description,
            rules,
            channels,
            chosen: Vec::new(),
            saved_rules: Rules::default(),
            loaded: Remote::Loading,
            confirming: false,
            busy: false,
            note: None,
            _tasks: Vec::new(),
        };
        editor.load(cx);
        editor
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (client, ws) = (self.client.clone(), self.workspace);
        let job = self.rt.spawn(async move { client.welcome(ws).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match Remote::from_result(result) {
                    Remote::Loaded(page) => {
                        this.description
                            .update(cx, |i, cx| i.set_text(page.description.clone(), cx));
                        this.rules
                            .update(cx, |i, cx| i.set_text(page.rules.clone(), cx));
                        this.saved_rules = Rules::parse(&page.rules).unwrap_or_default();
                        this.chosen = page.suggested.iter().map(|s| s.channel_id).collect();
                        this.loaded = Remote::Loaded(());
                    }
                    Remote::Failed(why) => this.loaded = Remote::Failed(why),
                    Remote::Loading => {}
                }
                this.confirming = false;
                this.note = None;
                cx.notify();
            });
        }));
    }

    fn toggle(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if let Some(i) = self.chosen.iter().position(|c| *c == channel) {
            self.chosen.remove(i);
            self.note = None;
        } else if self.chosen.len() < MAX_SUGGESTED_CHANNELS {
            self.chosen.push(channel);
            self.note = None;
        } else {
            self.note = Some(Err(format!(
                "Suggest at most {MAX_SUGGESTED_CHANNELS} channels."
            )));
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let description = self.description.read(cx).text().to_owned();
        let rules_text = self.rules.read(cx).text().to_owned();
        let checked = Description::parse(&description)
            .and_then(|_| Rules::parse(&rules_text))
            .map_err(|e| errors::sentence(&e.to_string()));
        let rules = match checked {
            Ok(rules) => rules,
            Err(why) => {
                self.note = Some(Err(why));
                return cx.notify();
            }
        };
        // New or changed rules ask everyone again; rules taken away ask nobody.
        let asks_again = rules != self.saved_rules && !rules.is_empty();
        if asks_again && !self.confirming {
            self.confirming = true;
            return cx.notify();
        }
        let (client, ws, suggested) = (self.client.clone(), self.workspace, self.chosen.clone());
        let job = self.rt.spawn(async move {
            client
                .set_welcome(ws, &description, &rules_text, suggested)
                .await
        });
        self.busy = true;
        self.note = None;
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.confirming = false;
                this.note = Some(match Remote::from_result(result) {
                    Remote::Loaded(()) => {
                        this.saved_rules = rules;
                        Ok(match asks_again {
                            true => "Saved. Everyone else will be asked to agree.".to_owned(),
                            false => "Saved.".to_owned(),
                        })
                    }
                    Remote::Failed(why) => Err(why),
                    Remote::Loading => Err("It couldn't be saved.".to_owned()),
                });
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// "312 of 4,000" under a field.
fn count(text: &str, max: usize) -> String {
    let n = text.chars().count();
    let with_comma = |n: usize| match n {
        0..=999 => n.to_string(),
        _ => format!("{},{:03}", n / 1000, n % 1000),
    };
    format!("{} of {}", with_comma(n), with_comma(max))
}

impl Render for WelcomeEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let body = match &self.loaded {
            Remote::Loading => div()
                .text_color(c.muted)
                .child("Loading…")
                .into_any_element(),
            Remote::Failed(e) => div()
                .text_color(c.danger)
                .child(e.clone())
                .into_any_element(),
            Remote::Loaded(()) => {
                let description = self.description.read(cx).text().to_owned();
                let rules = self.rules.read(cx).text().to_owned();
                let counter = |text: &str, max| {
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(count(text, max))
                };
                let suggestions = self.channels.iter().enumerate().map(|(i, (id, name))| {
                    let id = *id;
                    let place = self.chosen.iter().position(|c| *c == id);
                    let label = match place {
                        Some(n) => format!("#{name} ({})", n + 1),
                        None => format!("#{name}"),
                    };
                    check_row(("welcome-suggest", i), label, place.is_some(), &t)
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle(id, cx)))
                });
                let suggestions: Vec<_> = suggestions.collect();
                let save_label = match (self.busy, self.confirming) {
                    (true, _) => "Saving…",
                    (false, true) => "Save and ask again",
                    (false, false) => "Save",
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .child(crate::form::field(
                        "About",
                        &self.description,
                        &t,
                        window,
                        cx,
                    ))
                    .child(counter(&description, MAX_DESCRIPTION_CHARS))
                    .child(crate::form::field("Rules", &self.rules, &t, window, cx))
                    .child(counter(&rules, MAX_RULES_CHARS))
                    .child(div().text_color(c.muted).child(format!(
                        "Where to start: up to {MAX_SUGGESTED_CHANNELS} channels"
                    )))
                    .children(suggestions)
                    .when(self.confirming, |d| {
                        d.child(div().text_color(c.text).child(
                            "The rules changed: everyone else will be asked to agree to them \
                             before they post again.",
                        ))
                    })
                    .when_some(self.note.clone(), |d, note| {
                        d.child(match note {
                            Ok(said) => div().text_color(c.muted).child(said).into_any_element(),
                            Err(why) => div()
                                .id("welcome-editor-error")
                                .role(gpui::Role::Alert)
                                .text_color(c.danger)
                                .child(why)
                                .into_any_element(),
                        })
                    })
                    .child(
                        div().flex().child(
                            button::primary_button("welcome-save", save_label, !self.busy, &t)
                                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        ),
                    )
                    .into_any_element()
            }
        };
        div().child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_counter_says_how_much_is_left_room_for() {
        assert_eq!(count("Be kind.", 4000), "8 of 4,000");
        assert_eq!(count(&"é".repeat(1200), 4000), "1,200 of 4,000");
    }
}
