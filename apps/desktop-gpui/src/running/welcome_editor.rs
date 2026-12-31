//! The Welcome page's editor (beta slice 6), for those who manage the workspace: what
//! the workspace is, its rules and the channels it suggests, each with what to do there
//! first. Changed rules are a new
//! version that everyone else agrees to again, so saving them asks first, in place:
//! "Save and ask again".

use std::collections::{BTreeMap, HashMap};

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, prelude::FluentBuilder as _,
    px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{
    ChannelId, ChannelKind, Description, MAX_DESCRIPTION_CHARS, MAX_RULES_CHARS,
    MAX_SUGGESTED_CHANNELS, MAX_TO_DO_CHARS, Rules, ToDo, WelcomeTextError, WorkspaceId,
};
use yapp_protocol::welcome::WelcomeDto;

use crate::errors;
use crate::remote::Remote;
use crate::text_input::{Changed, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::check_box::check_row;
use crate::ui::note::note;
use crate::ui::problem::{outcome, problem};

pub(crate) struct WelcomeEditor {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    workspace: WorkspaceId,
    description: Entity<TextInput>,
    rules: Entity<TextInput>,
    /// The public channels that may be suggested, in sidebar order.
    channels: Vec<(ChannelId, String)>,
    /// The ones suggested, in order.
    chosen: Vec<ChannelId>,
    /// What to do in each that was ever chosen here: a tick taken off and put back keeps it.
    to_do: HashMap<ChannelId, Entity<TextInput>>,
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
        rt: crate::job::Jobs,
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
            to_do: HashMap::new(),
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

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        let colors = crate::shell::input_colors(&theme);
        let to_do = self.to_do.values();
        for input in [&self.description, &self.rules].into_iter().chain(to_do) {
            input.update(cx, |i, cx| i.set_colors(colors, cx));
        }
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (client, ws) = (self.client.clone(), self.workspace);
        let job = self.rt.spawn(async move { client.welcome(ws).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match Remote::from_result(result) {
                    Remote::Loaded(page) => this.show(page, cx),
                    Remote::Failed(why) => this.loaded = Remote::Failed(why),
                    Remote::Loading => {}
                }
                this.confirming = false;
                this.note = None;
                cx.notify();
            });
        }));
    }

    /// Rules that were changed wait for the second press.
    #[cfg(test)]
    pub(super) fn pretend_rules_changed(&mut self, cx: &mut Context<Self>) {
        self.show(WelcomeDto::default(), cx);
        self.confirming = true;
        cx.notify();
    }

    /// Show `page`, as the server has it.
    fn show(&mut self, page: WelcomeDto, cx: &mut Context<Self>) {
        self.description
            .update(cx, |i, cx| i.set_text(page.description, cx));
        self.saved_rules = Rules::parse(&page.rules).unwrap_or_default();
        self.rules.update(cx, |i, cx| i.set_text(page.rules, cx));
        self.chosen = page.suggested.iter().map(|s| s.channel_id).collect();
        for channel in page.suggested {
            let input = self.line_of(channel.channel_id, cx);
            input.update(cx, |i, cx| i.set_text(channel.to_do, cx));
        }
        self.loaded = Remote::Loaded(());
    }

    /// Where what to do in `channel` is written.
    fn line_of(&mut self, channel: ChannelId, cx: &mut Context<Self>) -> Entity<TextInput> {
        if let Some(input) = self.to_do.get(&channel) {
            return input.clone();
        }
        let colors = crate::shell::input_colors(&self.theme);
        let input = cx.new(|cx| TextInput::new("Like: Tell us your favourite game", colors, cx));
        cx.subscribe(&input, |this: &mut Self, _, _: &Changed, cx| {
            this.note = None;
            cx.notify();
        })
        .detach();
        self.to_do.insert(channel, input.clone());
        input
    }

    /// What's written for each of the chosen channels, or what's wrong with it.
    fn lines(&self, cx: &App) -> Result<BTreeMap<ChannelId, String>, WelcomeTextError> {
        let chosen = self.chosen.iter();
        let written = chosen.filter_map(|id| Some((*id, self.to_do.get(id)?.read(cx).text())));
        written
            .map(|(id, text)| Ok((id, ToDo::parse(text)?.as_str().to_owned())))
            .collect()
    }

    fn toggle(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if let Some(i) = self.chosen.iter().position(|c| *c == channel) {
            self.chosen.remove(i);
            self.note = None;
        } else if self.chosen.len() < MAX_SUGGESTED_CHANNELS {
            self.chosen.push(channel);
            self.line_of(channel, cx);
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
            .and_then(|_| Ok((Rules::parse(&rules_text)?, self.lines(cx)?)))
            .map_err(|e| errors::sentence(&e.to_string()));
        let (rules, to_do) = match checked {
            Ok(checked) => checked,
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
                .set_welcome(ws, &description, &rules_text, suggested, to_do)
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

/// What to do in `channel`, under its tick.
fn to_do_field(
    channel: &str,
    input: &Entity<TextInput>,
    t: &Theme,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let label = format!("What to do in #{channel}, at most {MAX_TO_DO_CHARS} characters");
    input.update(cx, |input, cx| input.set_label(label, cx));
    let focused = input.focus_handle(cx).is_focused(window);
    div()
        .ml(Theme::space(5))
        .px(Theme::space(3))
        .py(Theme::space(1))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(if focused {
            t.colors.focus_ring
        } else {
            t.colors.line
        })
        .child(input.clone())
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
            Remote::Failed(e) => problem(e.clone(), &t).into_any_element(),
            Remote::Loaded(()) => {
                let description = self.description.read(cx).text().to_owned();
                let rules = self.rules.read(cx).text().to_owned();
                let counter = |text: &str, max| {
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(count(text, max))
                };
                let says_what = self.client.server_has_to_do();
                let mut suggestions = Vec::new();
                for (i, (id, name)) in self.channels.iter().enumerate() {
                    let id = *id;
                    let place = self.chosen.iter().position(|c| *c == id);
                    let label = match place {
                        Some(n) => format!("#{name} ({})", n + 1),
                        None => format!("#{name}"),
                    };
                    let row = check_row(("welcome-suggest", i), label, place.is_some(), &t)
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle(id, cx)));
                    suggestions.push(row.into_any_element());
                    let line = self.to_do.get(&id).filter(|_| place.is_some() && says_what);
                    if let Some(input) = line {
                        let field = to_do_field(name, input, &t, window, cx);
                        suggestions.push(field.into_any_element());
                    }
                }
                let where_to_start = match says_what {
                    true => format!(
                        "What to do first: up to {MAX_SUGGESTED_CHANNELS} channels, each \
                         with a line about what to do there. Someone new sees them once, \
                         ticked when they've written there."
                    ),
                    false => {
                        format!("Where to start: up to {MAX_SUGGESTED_CHANNELS} channels")
                    }
                };
                let changed = note(
                    "The rules changed: everyone else will be asked to agree to them before they \
                     post again.",
                    &t,
                );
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
                    .child(note(where_to_start, &t))
                    .children(suggestions)
                    .when(self.confirming, |d| d.child(changed.text_color(c.text)))
                    .when_some(self.note.clone(), |d, note| d.child(outcome(note, &t)))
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
    use gpui::TestAppContext;
    use yapp_domain::Role;
    use yapp_protocol::welcome::SuggestedChannelDto;

    use super::*;
    use crate::shell_fixture::{Opened, open, workspace};

    /// A line for each tick, kept while the tick is off.
    #[gpui::test]
    fn each_suggested_channel_says_what_to_do_there(cx: &mut TestAppContext) {
        let home = workspace("Home", Role::Owner, &["general", "plans"]);
        let (ws, general) = (home.id, home.channels[0].id);
        let mut o = open(cx, vec![home], vec![]);
        let client = o.shell(|s, _, _| s.client.clone());
        let rt = crate::job::Jobs::on(o.rt.handle());
        let theme = Theme::load(true);
        let editor = o.cx.new(|cx| WelcomeEditor::new(rt, client, theme, ws, cx));
        let page = WelcomeDto {
            suggested: vec![SuggestedChannelDto {
                channel_id: general,
                name: "general".into(),
                topic: String::new(),
                to_do: "Say hello".into(),
                done: false,
            }],
            ..WelcomeDto::default()
        };
        (o.cx).update(|_, cx| editor.update(cx, |e, cx| e.show(page, cx)));
        let written = |o: &mut Opened| {
            let lines = o.cx.read(|cx| editor.read(cx).lines(cx));
            lines.map(|l| l.into_values().collect::<Vec<_>>())
        };
        assert_eq!(written(&mut o), Ok(vec!["Say hello".to_owned()]));
        for expected in [vec![], vec!["Say hello".to_owned()]] {
            (o.cx).update(|_, cx| editor.update(cx, |e, cx| e.toggle(general, cx)));
            assert_eq!(written(&mut o), Ok(expected));
        }
        (o.cx).update(|_, cx| {
            let line = editor.read(cx).to_do[&general].clone();
            line.update(cx, |i, cx| i.set_text("a".repeat(MAX_TO_DO_CHARS + 1), cx));
        });
        assert!(written(&mut o).is_err());
    }

    #[test]
    fn the_counter_says_how_much_is_left_room_for() {
        assert_eq!(count("Be kind.", 4000), "8 of 4,000");
        assert_eq!(count(&"é".repeat(1200), 4000), "1,200 of 4,000");
    }
}
