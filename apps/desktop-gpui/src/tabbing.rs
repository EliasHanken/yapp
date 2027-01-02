//! Tab and ⇧Tab in the main window: from control to control, as they do in a dialog
//! (`form::trap_focus`, which keeps them to itself). A message box takes them first: Tab
//! for its suggestions, ⇧Tab to go to the messages.

use gpui::{App, ClickEvent, Context, Focusable as _, Window, actions};

use crate::composer::ComposeTarget;
use crate::escape::Layer;
use crate::form::step_focus_round;
use crate::shell::Shell;

actions!(yapp_shell_tabs, [NextControl, PreviousControl]);

impl Shell {
    /// Move the keys to the next control, or the one before, but never to what's covered:
    /// under a dialog they stay (it takes Tab itself), under the image viewer they go
    /// back into it, and with the sidebar over the page they go round that and the rail.
    pub(crate) fn step_control(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.confirming.is_some() {
            return;
        }
        if self.has_modal() {
            // On a card over a large one: on from there, and back into it.
            if let Some(round) = self.round_of_the_large(cx) {
                step_focus_round(&round.iter().collect::<Vec<_>>(), forward, window, cx);
            }
            return;
        }
        if self.step_in_image_viewer(forward, window, cx) || self.tab_brings_bar(window, cx) {
            return;
        }
        self.let_boxes_rest();
        if self
            .open_beside_the_box(cx)
            .iter()
            .all(|l| !l.is_over_the_page())
        {
            self.game_inside.you_went_on();
        }
        if self.sidebar.is_over() {
            return self.step_beside_the_page(forward, window, cx);
        }
        match forward {
            true => window.focus_next(cx),
            false => window.focus_prev(cx),
        }
    }

    /// Go somewhere with `open`. When that puts a page or a panel away,
    /// the keys go to the message box, where they stay going from channel to channel.
    pub(crate) fn go_and_write(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        open: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let put_away = self.chat_put_away();
        self.leave_settings_then(window, cx, move |this, window, cx| {
            open(this, cx);
            if put_away && !this.chat_put_away() && !this.sidebar.stays_over() {
                this.focus_composer(window, cx);
            }
        });
    }

    /// Go somewhere from a row that was pressed. A click puts the caret in the message box
    /// there, wherever the keys were: on a button in a message, say. Not when something
    /// covers the messages, or while an edit or a thread's reply box that's still open has
    /// it. Not with Enter either: the keys stay on the row, as a second Enter in the
    /// message box would send what's already written there.
    pub(crate) fn go_and_write_unless_keyed(
        &mut self,
        pressed: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
        open: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        match pressed.is_keyboard() {
            true => self.leave_settings_then(window, cx, |this, _, cx| open(this, cx)),
            false => self.go_by_click(window, cx, open),
        }
    }

    /// Go somewhere as a click on its row does ([`Self::go_and_write_unless_keyed`]).
    pub(crate) fn go_by_click(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        open: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        self.leave_settings_then(window, cx, |this, window, cx| {
            open(this, cx);
            let covered = this.channel_covered() || this.sidebar.stays_over();
            if !covered && !this.writing_beside(window, cx) {
                this.focus_composer(window, cx);
            }
        });
    }

    /// Whether the caret is in an edit or a thread's reply box.
    pub(crate) fn writing_beside(&self, window: &Window, cx: &App) -> bool {
        let edit = self.editing.as_ref().map(|edit| &edit.input);
        let reply = self.composer(ComposeTarget::Thread).map(|c| &c.input);
        (edit.into_iter().chain(reply)).any(|input| input.focus_handle(cx).is_focused(window))
    }

    /// What had the keys is gone from the window: a button that did its job, a row whose
    /// people left. They go to what held it, or to the window itself, so Tab, ⌘K and
    /// push-to-talk still work. Not to the message box, where a second Enter would send
    /// what's written there.
    pub(crate) fn keep_the_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.over_picture.had_the_keys() {
            // What lay on a picture went: they were only there meanwhile.
            return window.focus(&self.focus, cx);
        }
        let had_them = window.focused(cx);
        if self.card_is_gone(had_them.as_ref()) {
            return self.focus_composer(window, cx);
        }
        if self.back_from_settings.take().is_some() {
            // It went while the settings were open, or as they opened.
            return self.focus_where_you_were(window, cx);
        }
        let held_it = window.focus_lost_restore_target(cx);
        // A card over a large dialog went, answered or not: back in that.
        if self.confirming.is_none()
            && let Some(round) = self.round_of_the_large(cx)
            && !(held_it.as_ref()).is_some_and(|held| round[0].contains(held, window))
        {
            return window.focus(&round[0], cx);
        }
        let on_a_tile = |keys| self.stage_look.tile_with(keys).is_some();
        let tile = self.watching_large() && had_them.as_ref().is_some_and(on_a_tile);
        let chat = |keys| self.chat_unseen() && self.is_in_chat(keys, cx);
        let chat = had_them.as_ref().is_some_and(chat);
        if tile || chat || self.is_open(Layer::EnlargedShare, cx) {
            // Something enlarged covers it, or was that tile: given back when that closes
            // (`return_keys`).
            self.keep_for_later(had_them, cx);
            window.focus(&self.focus, cx);
            return;
        }
        // A button of an edit that went once pressed: you're still in the edit.
        if let Some(edit) = &self.editing
            && held_it
                .as_ref()
                .is_some_and(|held| edit.around.contains(held))
        {
            // Once this draw is over: it wouldn't draw the text again to take letters.
            let text = edit.input.focus_handle(cx);
            return cx.defer_in(window, move |_, window, cx| window.focus(&text, cx));
        }
        window.focus(&held_it.unwrap_or_else(|| self.focus.clone()), cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Context, FocusHandle, Focusable as _, Modifiers, TestAppContext, Window};
    use yapp_domain::Role;
    use yapp_protocol::interactions::{ButtonDto, ButtonStyle, ComponentDto};

    use crate::a11y_tree;
    use crate::composer::ComposeTarget;
    use crate::gallery::testing::image;
    use crate::shell::Shell;
    use crate::shell_fixture::{COVERS, Opened, message, open, person, workspace};

    fn focused(o: &mut Opened<'_>) -> Option<String> {
        let tree = a11y_tree::tree(o.cx);
        let on = tree.focus?;
        let node = tree.nodes.into_iter().find(|n| n.key == on)?;
        node.label
    }

    #[gpui::test]
    fn tab_walks_from_the_message_box_round_the_window(cx: &mut TestAppContext) {
        let mut o = open(
            cx,
            vec![workspace("Home", Role::Owner, &["general"])],
            vec![],
        );
        o.shell(|s, window, cx| s.focus_composer(window, cx));
        let mut walked = Vec::new();
        for _ in 0..60 {
            o.cx.simulate_keystrokes("tab");
            walked.extend(focused(&mut o));
            if o.shell(|s, window, cx| s.composer.input.focus_handle(cx).is_focused(window)) {
                break;
            }
        }
        for control in ["New channel", "Details panel"] {
            assert!(walked.iter().any(|l| l == control), "{control}: {walked:?}");
        }
        assert!(walked.len() < 60, "and back to the message box");
    }

    #[gpui::test]
    fn tab_under_a_dialog_goes_nowhere(cx: &mut TestAppContext) {
        let mut o = open(
            cx,
            vec![workspace("Home", Role::Owner, &["general"])],
            vec![],
        );
        o.shell(|s, window, cx| s.new_channel(window, cx));
        let before = focused(&mut o);
        o.shell(|s, window, cx| s.step_control(true, window, cx));
        assert_eq!(focused(&mut o), before);
    }

    /// Home's #general with "half a thought" unsent in it, under each page in turn.
    fn under_each_page(cx: &mut TestAppContext, mut then: impl FnMut(&mut Opened<'_>, &str)) {
        let home = workspace("Home", Role::Member, &["general", "plans"]);
        let mut o = open(cx, vec![home], vec![]);
        let client = o.shell(|s, _, _| s.client.clone());
        client.pretend_server_has(true, true);
        o.rt.block_on(client.pretend_inbox(Some(Vec::new())))
            .expect("an empty list kept");
        o.shell(|s, window, cx| {
            s.show_friends(true, crate::friends::no_lists(), cx);
            s.focus_composer(window, cx);
        });
        o.cx.simulate_input("half a thought");
        type Page = fn(&mut Shell, &mut Window, &mut Context<Shell>);
        client.pretend_events(Some(Vec::new()), &[]);
        client.pretend_docs(true);
        let pages: [(&str, Page); 5] = [
            ("For you", |s, window, cx| s.open_activity(window, cx)),
            ("Requests", |s, window, cx| s.open_requests(window, cx)),
            ("Friends", |s, window, cx| s.open_friends(window, cx)),
            ("Events", |s, window, cx| s.open_events(window, cx)),
            ("Docs", |s, window, cx| s.open_docs(window, cx)),
        ];
        for (page, open) in pages {
            o.shell(open);
            assert!(o.shell(|s, _, _| s.page_open()), "{page}");
            then(&mut o, page);
            assert!(!o.shell(|s, _, _| s.page_open()), "{page} gave way");
        }
    }

    /// A page stands where the messages do: it's no dialog, so Tab goes on out of it to
    /// the sidebar, and round to it again, either way.
    #[gpui::test]
    fn tab_goes_from_a_page_round_the_window_and_back(cx: &mut TestAppContext) {
        under_each_page(cx, |o, page| {
            let written = draft(o);
            let on_page = o.cx.update(|window, cx| window.focused(cx)).expect(page);
            let first = walk(o, "tab", 1);
            for key in ["tab", "shift-tab"] {
                let mut labels = Vec::new();
                for _ in 0..60 {
                    o.cx.simulate_keystrokes(key);
                    labels.extend(focused(o));
                }
                let beside = match page {
                    // It's in your place.
                    "For you" => "Settings",
                    _ => "Channel general",
                };
                let there = labels.iter().any(|l| l == beside);
                assert!(there, "{key} on {page}: {labels:?}");
            }
            o.cx.update(|window, cx| window.focus(&on_page, cx));
            assert_eq!(walk(o, "tab", 1), first, "{page}: its own first");
            assert_eq!(draft(o), written, "nothing typed under {page}");
            to_the_channel(o, page);
        });
    }

    /// ⌥↓ goes to a channel, or from your place, which has none here, ⌘1 to Home's.
    fn to_the_channel(o: &mut Opened<'_>, page: &str) {
        o.cx.simulate_keystrokes(match page {
            "For you" => "cmd-1",
            _ => "alt-down",
        });
    }

    fn draft(o: &mut Opened<'_>) -> String {
        o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned())
    }

    /// Going from channel to channel leaves the keys in the message box, and so does
    /// coming from a page.
    #[gpui::test]
    fn a_click_on_a_channel_after_a_page_lets_you_type(cx: &mut TestAppContext) {
        under_each_page(cx, |o, page| {
            match o.cx.debug_bounds("row-general") {
                Some(row) => o.cx.simulate_click(row.center(), Modifiers::none()),
                None => to_the_channel(o, page),
            }
            let before = draft(o);
            o.cx.simulate_input("!");
            assert_eq!(draft(o), before + "!", "after {page}");
        });
    }

    #[gpui::test]
    fn so_does_stepping_to_a_channel(cx: &mut TestAppContext) {
        under_each_page(cx, |o, page| {
            to_the_channel(o, page);
            let before = draft(o);
            o.cx.simulate_input("!");
            assert_eq!(draft(o), before + "!", "after {page}");
        });
    }

    /// A bot's message with a button, in Home's #general, and the caret in the message box.
    fn with_a_button(cx: &mut TestAppContext) -> Opened<'_> {
        let home = workspace("Home", Role::Member, &["general", "plans"]);
        let mut sent = message(home.channels[0].id, 1, &person("Mira"), "Lunch?");
        sent.author.bot = true;
        sent.components = vec![ComponentDto::Button(ButtonDto {
            custom_id: "in".into(),
            label: "In".into(),
            style: ButtonStyle::Primary,
        })];
        let mut o = open(cx, vec![home], vec![sent]);
        o.shell(|s, window, cx| s.focus_composer(window, cx));
        o
    }

    fn click(o: &mut Opened<'_>, what: &'static str) {
        let at = o.cx.debug_bounds(what).expect(what).center();
        o.cx.simulate_click(at, Modifiers::none());
        o.cx.run_until_parked();
    }

    #[gpui::test]
    fn a_click_on_a_messages_button_leaves_the_caret_where_it_was(cx: &mut TestAppContext) {
        let mut o = with_a_button(cx);
        click(&mut o, "component-in");
        o.cx.simulate_input("yes");
        assert_eq!(draft(&mut o), "yes");
    }

    /// Tab and screen readers do put the keys on a button. A click on a channel, this one
    /// too, brings them back.
    #[gpui::test]
    fn a_click_on_a_channel_brings_the_caret_back_from_a_button(cx: &mut TestAppContext) {
        let mut o = with_a_button(cx);
        for row in ["row-general", "row-plans"] {
            o.shell(|s, _, cx| s.select_channel(s.workspaces[0].channels[0].id, cx));
            o.tab_to("In");
            o.press("enter");
            // Its label may say by now what became of the press.
            let on = focused(&mut o).expect("the button");
            assert!(on.starts_with("In"), "it keeps its place, not {on}");
            click(&mut o, row);
            let before = draft(&mut o);
            o.cx.simulate_input("!");
            assert_eq!(draft(&mut o), before + "!", "after {row}");
        }
    }

    /// The channel that's open already is clicked: nothing you write in goes.
    #[gpui::test]
    fn a_click_on_the_open_channel_leaves_an_edit_and_a_reply_be(cx: &mut TestAppContext) {
        let mut o = with_a_button(cx);
        type Write = fn(&mut Shell, &mut Window, &mut Context<Shell>);
        let writing: [(&str, Write); 2] = [
            ("the edit", |s, window, cx| {
                let row = s.list.as_mut().unwrap().row(0).unwrap().clone();
                s.start_edit(ComposeTarget::Channel, &row, window, cx);
            }),
            ("the reply", |s, window, cx| {
                s.client.pretend_server_has_threads(true);
                let row = s.list.as_mut().unwrap().row(0).unwrap().clone();
                s.open_thread(&row, window, cx);
                s.focus_composer_of(ComposeTarget::Thread, window, cx);
            }),
        ];
        for (what, write) in writing {
            o.shell(write);
            let had = o.cx.update(|window, cx| window.focused(cx));
            click(&mut o, "row-general");
            let has = o.cx.update(|window, cx| window.focused(cx));
            assert_eq!(had, has, "{what} keeps the caret");
            o.shell(|s, _, _| s.editing = None);
        }
        // Another channel puts both away.
        click(&mut o, "row-plans");
        o.cx.simulate_input("hi");
        assert_eq!(draft(&mut o), "hi");
    }

    /// Enter pressed twice on a row opens the channel, and sends nothing written there.
    #[gpui::test]
    fn a_channel_opened_with_enter_keeps_the_keys_on_its_row(cx: &mut TestAppContext) {
        under_each_page(cx, |o, page| {
            if page == "For you" {
                // The channels aren't beside it.
                return to_the_channel(o, page);
            }
            o.tab_to("Channel general");
            o.press("enter");
            assert_eq!(
                focused(o).as_deref(),
                Some("Channel general, open"),
                "{page}"
            );
            o.press("enter");
            assert_eq!(draft(o), "half a thought", "after {page}");
        });
    }

    /// Where Tab (or `key`) goes in `presses`, from where the keys are now.
    fn walk(o: &mut Opened<'_>, key: &'static str, presses: usize) -> Vec<FocusHandle> {
        (0..presses)
            .filter_map(|_| {
                o.cx.simulate_keystrokes(key);
                o.cx.update(|window, cx| window.focused(cx))
            })
            .collect()
    }

    #[gpui::test]
    fn tab_never_leaves_what_covers_the_window(cx: &mut TestAppContext) {
        let mut o = open(
            cx,
            vec![workspace("Home", Role::Owner, &["general"])],
            vec![],
        );
        o.shell(|s, window, cx| s.focus_composer(window, cx));
        let behind = walk(&mut o, "tab", 60);
        for (name, cover) in COVERS {
            o.shell(cover);
            for key in ["tab", "shift-tab"] {
                let stops = walk(&mut o, key, 60);
                assert!(!stops.iter().any(|f| behind.contains(f)), "{key} in {name}");
            }
            o.shell(|s, window, cx| s.escape(window, cx));
        }
    }

    /// As after the control that had the keys went away.
    #[gpui::test]
    fn tab_goes_back_into_the_image_viewer(cx: &mut TestAppContext) {
        let mut o = open(
            cx,
            vec![workspace("Home", Role::Owner, &["general"])],
            vec![],
        );
        o.shell(|s, window, cx| {
            s.open_image_viewer(image("cat.png"), window, cx);
            s.focus_composer(window, cx);
        });
        o.cx.simulate_keystrokes("tab");
        assert_eq!(focused(&mut o).as_deref(), Some("Zoom out"));
    }

    #[gpui::test]
    fn the_viewer_keeps_the_keys_when_its_button_goes(cx: &mut TestAppContext) {
        let home = workspace("Home", Role::Member, &["general"]);
        let mut sent = message(home.channels[0].id, 1, &person("Mira"), "two");
        sent.attachments = vec![image("cat.png"), image("dog.png")];
        let first = sent.attachments[0].clone();
        let mut o = open(cx, vec![home], vec![sent]);
        o.shell(|s, window, cx| s.open_image_viewer(first, window, cx));
        while focused(&mut o).as_deref() != Some("Next image") {
            o.cx.simulate_keystrokes("tab");
        }
        o.press("enter");
        a11y_tree::tree(o.cx).labelled("Image: dog.png");
        o.cx.simulate_keystrokes("left");
        a11y_tree::tree(o.cx).labelled("Image: cat.png");
    }

    #[gpui::test]
    fn tab_goes_on_from_the_edit_box(cx: &mut TestAppContext) {
        let home = workspace("Home", Role::Member, &["general"]);
        let sent = message(home.channels[0].id, 1, &person("Mira"), "helo");
        let mut o = open(cx, vec![home], vec![sent]);
        o.shell(|s, window, cx| {
            let row = s.list.as_mut().unwrap().row(0).unwrap().clone();
            s.start_edit(ComposeTarget::Channel, &row, window, cx);
        });
        o.cx.simulate_keystrokes("tab");
        assert_eq!(focused(&mut o).as_deref(), Some("Add or swap the GIF"));
        o.cx.simulate_keystrokes("shift-tab");
        assert_eq!(focused(&mut o).as_deref(), Some("Edit message"));
    }
}
