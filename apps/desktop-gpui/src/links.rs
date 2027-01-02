//! Opening a link pressed in a message (#165 step d). Only `http`, `https` and `mailto`
//! addresses ever open, through the system. A link whose text doesn't show where it
//! goes (`[bank.example](https://evil.example)`, or a host in letters that may only look
//! like others) asks first, naming the real host; once you've said yes to a host, its links
//! open at once until you quit. Nothing about a link is fetched: no previews.

use std::collections::HashSet;

use gpui::{App, ClipboardItem, Context, MouseDownEvent, SharedString, Window};
use yapp_client_core::cache::MessageView;
use yapp_client_core::format::{self, Destination};

use crate::confirm::{Confirmation, asks};
use crate::custom_emoji::in_text::{Words, as_read};
use crate::message_row::RowMenu;
use crate::selectable_text::links_in;
use crate::shell::Shell;

/// What pressing a link does.
#[derive(Debug, PartialEq, Eq)]
enum Press {
    /// Open the address (as parsed: the one whose host was checked) now.
    Open(String),
    /// Ask first, naming where it really goes, then open the address.
    Ask(Destination),
    /// Nothing: it isn't an address that opens.
    Refuse,
}

/// What pressing a link showing `text` and going to `address` does, given the hosts
/// already said yes to.
fn press(text: &str, address: &str, trusted: &HashSet<String>) -> Press {
    let Some(goes) = format::destination(address) else {
        return Press::Refuse;
    };
    if format::shows_its_target(text, address) || trusted.contains(&goes.host) {
        Press::Open(goes.address)
    } else {
        Press::Ask(goes)
    }
}

/// What the menu of a link to `address` is called: where it really goes.
pub(crate) fn menu_name(address: &str) -> String {
    match format::destination(address) {
        Some(goes) => format!("Link to {}", goes.host),
        None => "Link".to_owned(),
    }
}

/// Where a link showing `words` goes, for a list of several: nothing if its words say so.
pub(crate) fn goes_to(words: &str, address: &str) -> Option<String> {
    let goes = format::destination(address)?;
    (!format::shows_its_target(words, address)).then_some(goes.host)
}

impl Shell {
    /// What a message's links do when pressed: [`Shell::open_link`].
    pub(crate) fn link_opener(
        &self,
        cx: &Context<Self>,
    ) -> impl Fn(SharedString, SharedString, &mut Window, &mut App) + 'static {
        let shell = cx.entity().downgrade();
        move |text, address, window, cx| {
            let _ = shell.update(cx, |s, cx| s.open_link(&text, &address, window, cx));
        }
    }

    /// What a right-click on a link of the message with `menu` does: it opens that, with the
    /// link's rows first.
    pub(crate) fn link_menu_opener(
        &self,
        menu: &RowMenu,
        cx: &Context<Self>,
    ) -> impl Fn(SharedString, SharedString, &MouseDownEvent, &mut Window, &mut App) + 'static {
        let (shell, menu) = (cx.entity().downgrade(), menu.clone());
        move |words, address, press, window, cx| {
            let menu = menu.clone().with_link(words, address);
            let _ = shell.update(cx, |s, cx| {
                s.row_menu.right_clicked(menu, press, window, cx);
                cx.notify();
            });
        }
    }

    /// The words and the address of each link in `row`, in order. One that's there twice, the
    /// same both times, is listed once.
    pub(crate) fn links_of(&self, row: &MessageView) -> Vec<(SharedString, SharedString)> {
        if self.is_collapsed(row) {
            return Vec::new();
        }
        let mut shown = format::rendered(&row.body);
        if let Some(numbers) = self.numbers_in(row) {
            shown.link_numbers(&numbers.repository);
        }
        // As it's drawn, so that its words are those a right-click on it gives.
        let own = self.emoji_here();
        let image = |name: &str| own.and_then(|set| set.image(name));
        let words = Words::new(&shown.text, shown.segments, image);
        let mut links = Vec::new();
        for link in links_in(&words.segments) {
            let said = link.said(as_read(&words.text, &words.emoji, link.range.clone()));
            if !links.contains(&said) {
                links.push(said);
            }
        }
        links
    }

    /// Put the address of the link showing `words` on the clipboard, as it was written.
    pub(crate) fn copy_address(&mut self, words: &str, address: &str, cx: &mut Context<Self>) {
        let written = format::as_written(words, address).to_owned();
        cx.write_to_clipboard(ClipboardItem::new_string(written));
        self.say_in_sight(Ok("Copied the address"), cx);
    }

    /// Open the link showing `text` that goes to `address`, or ask first.
    pub(crate) fn open_link(
        &mut self,
        text: &str,
        address: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match press(text, address, &self.trusted_hosts) {
            Press::Refuse => {}
            Press::Open(address) => cx.open_url(&address),
            Press::Ask(goes) => {
                let ask = asks::open_link(text, &goes.host, &goes.address);
                let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
                    this.trusted_hosts.insert(goes.host.clone());
                    cx.open_url(&goes.address);
                });
                self.ask(confirmation, window, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, MouseButton, Pixels, Point, TestAppContext, point, px};
    use yapp_domain::Role;

    use super::*;
    use crate::a11y_tree;
    use crate::composer::ComposeTarget;
    use crate::shell_fixture::{Opened, message, open, person, workspace};

    /// #general with `body` in it.
    fn general<'a>(cx: &'a mut TestAppContext, body: &str) -> Opened<'a> {
        let home = workspace("Home", Role::Member, &["general"]);
        let said = message(home.channels[0].id, 1, &person("Mira"), body);
        open(cx, vec![home], vec![said])
    }

    /// Press the beginning of the message.
    fn press_it(o: &mut Opened<'_>) {
        let text = o.cx.debug_bounds("text-0").expect("drawn");
        let at = text.origin + point(px(12.), px(10.));
        o.cx.simulate_click(at, Modifiers::none());
        o.cx.run_until_parked();
    }

    #[gpui::test]
    fn an_address_in_a_message_opens(cx: &mut TestAppContext) {
        let mut o = general(cx, "www.a.example/@bob, see?");
        press_it(&mut o);
        assert_eq!(
            o.cx.opened_url().as_deref(),
            Some("https://www.a.example/@bob")
        );
    }

    #[gpui::test]
    fn an_address_that_reads_as_another_says_where_it_goes_first(cx: &mut TestAppContext) {
        let mut o = general(cx, "https://аpple.example/id");
        press_it(&mut o);
        let tree = a11y_tree::tree(o.cx);
        assert!(tree.has("AlertDialog", "Open a link to xn--pple-43d.example?"));
        assert_eq!(o.cx.opened_url(), None);
    }

    /// Right-click the beginning of the message.
    fn right_click_it(o: &mut Opened<'_>) {
        let text = o.cx.debug_bounds("text-0").expect("drawn");
        right_click(o, text.origin + point(px(12.), px(10.)));
    }

    fn right_click(o: &mut Opened<'_>, at: Point<Pixels>) {
        let none = Modifiers::none();
        o.cx.simulate_mouse_down(at, MouseButton::Right, none);
        o.cx.simulate_mouse_up(at, MouseButton::Right, none);
        o.cx.run_until_parked();
    }

    /// The open menu's name, and its rows.
    fn menu(o: &mut Opened<'_>) -> (String, Vec<String>) {
        let tree = a11y_tree::tree(o.cx);
        let label = |role| {
            let nodes = tree.with_role(role).into_iter();
            nodes.filter_map(|n| n.label.clone()).collect::<Vec<_>>()
        };
        (label("Menu").join(", "), label("MenuItem"))
    }

    const MESSAGE: [&str; 1] = ["Copy text"];
    const LINK: [&str; 3] = ["Open link", "Copy address", "Copy text"];

    #[gpui::test]
    fn a_links_menu_has_its_rows_over_the_messages(cx: &mut TestAppContext) {
        let mut o = general(cx, "[the docs](https://a.example/x) are good");
        right_click_it(&mut o);
        let (name, rows) = menu(&mut o);
        assert_eq!(name, "Link to a.example", "and not the message's too");
        assert_eq!(rows, LINK);
        o.cx.simulate_keystrokes("escape");

        let text = o.cx.debug_bounds("text-0").expect("drawn");
        right_click(&mut o, text.top_right() + point(px(-20.), px(10.)));
        assert_eq!(
            menu(&mut o),
            ("Message".into(), MESSAGE.map(Into::into).into())
        );
    }

    #[gpui::test]
    fn open_link_does_what_a_press_does(cx: &mut TestAppContext) {
        let mut o = general(cx, "www.a.example/@bob, see?");
        right_click_it(&mut o);
        o.cx.simulate_keystrokes("down enter");
        o.cx.run_until_parked();
        let opened = o.cx.opened_url();
        assert_eq!(opened.as_deref(), Some("https://www.a.example/@bob"));
    }

    #[gpui::test]
    fn open_link_asks_first_where_a_press_does(cx: &mut TestAppContext) {
        let mut o = general(cx, "[good.example](https://evil.example/x)");
        right_click_it(&mut o);
        assert_eq!(menu(&mut o).0, "Link to evil.example");
        o.cx.simulate_keystrokes("down enter");
        o.cx.run_until_parked();
        let tree = a11y_tree::tree(o.cx);
        assert!(tree.has("AlertDialog", "Open a link to evil.example?"));
        assert_eq!(o.cx.opened_url(), None);
    }

    #[gpui::test]
    fn copy_address_copies_what_was_written(cx: &mut TestAppContext) {
        let home = workspace("Home", Role::Member, &["general"]);
        let written = [
            (
                "[it](https://A.example/x_%28y%29)",
                "https://A.example/x_%28y%29",
            ),
            (
                "https://youtu.be/dQw4w9WgXc_",
                "https://youtu.be/dQw4w9WgXc_",
            ),
            ("www.a.example/x, see?", "www.a.example/x"),
            ("me@a.example", "me@a.example"),
            ("[me and you](mailto:me@a.example)", "mailto:me@a.example"),
        ];
        let mira = person("Mira");
        let said = |(n, (body, _)): (usize, &(&str, &str))| {
            message(home.channels[0].id, n as i64 + 1, &mira, body)
        };
        let said = written.iter().enumerate().map(said).collect();
        let mut o = open(cx, vec![home], said);
        let names = ["text-0", "text-1", "text-2", "text-3", "text-4"];
        for ((_, address), name) in written.iter().zip(names) {
            let text = o.cx.debug_bounds(name).expect("drawn");
            right_click(&mut o, text.origin + point(px(12.), px(10.)));
            o.cx.simulate_keystrokes("down down enter");
            o.cx.run_until_parked();
            let copied = o.cx.read_from_clipboard().and_then(|c| c.text());
            assert_eq!(copied.as_deref(), Some(*address));
        }
    }

    /// The keys can't go to a link in a message.
    #[gpui::test]
    fn a_messages_own_key_has_the_rows_of_its_only_link_last(cx: &mut TestAppContext) {
        let home = workspace("Home", Role::Member, &["general"]);
        let said = [
            "https://a.example or www.b.example",
            "see **[the](https://a.example)** it",
        ];
        let mira = person("Mira");
        let said = (said.iter().enumerate())
            .map(|(n, body)| message(home.channels[0].id, n as i64 + 1, &mira, body));
        let said = said.collect();
        let mut o = open(cx, vec![home], said);
        o.shell(|s, window, cx| s.go_to_rows(ComposeTarget::Channel, window, cx));
        let last = ["Copy text", "Open link", "Copy address"];
        for key in ["m", "shift-f10"] {
            o.cx.simulate_keystrokes(key);
            assert_eq!(
                menu(&mut o),
                ("Message".into(), last.map(Into::into).into()),
                "{key}"
            );
            o.cx.simulate_keystrokes("escape");
        }
        o.cx.simulate_keystrokes("m down enter");
        o.cx.run_until_parked();
        assert_eq!(o.cx.opened_url(), None, "a habit opens no site");
        let copied = o.cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(
            copied.as_deref(),
            Some("see **[the](https://a.example)** it")
        );
    }

    /// With more than one they're listed beside the message's menu, each as it reads, and with
    /// where it goes if its words don't say.
    #[gpui::test]
    fn by_key_each_link_of_a_message_can_be_opened_or_copied(cx: &mut TestAppContext) {
        let links = "https://a.example, [the docs](https://b.example/x) or www.c.example";
        let mut o = general(cx, &format!("{links}, and again https://a.example"));
        o.shell(|s, window, cx| s.go_to_rows(ComposeTarget::Channel, window, cx));
        o.cx.simulate_keystrokes("m");
        let own = ["Copy text", "Open link", "Copy address"];
        assert_eq!(menu(&mut o).1, own);

        o.cx.simulate_keystrokes("down down right");
        o.cx.run_until_parked();
        let listed = ["https://a.example", "the docs", "www.c.example"];
        assert_eq!(menu(&mut o).1, [&own[..], &listed].concat());
        let tree = a11y_tree::tree(o.cx);
        let goes = |name| tree.labelled(name).description.clone();
        assert_eq!(goes("the docs").as_deref(), Some("b.example"));
        assert_eq!(goes("www.c.example"), None, "it says so itself");

        // The third opens at once, and the second asks, as pressing them does.
        o.cx.simulate_keystrokes("down down enter");
        o.cx.run_until_parked();
        let opened = o.cx.opened_url();
        assert_eq!(opened.as_deref(), Some("https://www.c.example/"));
        o.cx.simulate_keystrokes("m down down right down enter");
        o.cx.run_until_parked();
        let asks = "Open a link to b.example?";
        assert!(a11y_tree::tree(o.cx).has("AlertDialog", asks));
        o.cx.simulate_keystrokes("escape");

        o.shell(|s, window, cx| s.go_to_rows(ComposeTarget::Channel, window, cx));
        o.cx.simulate_keystrokes("m down down down right down enter");
        o.cx.run_until_parked();
        let copied = o.cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(copied.as_deref(), Some("https://b.example/x"));
    }

    #[gpui::test]
    fn a_link_in_the_message_a_thread_is_under_has_its_rows_alone(cx: &mut TestAppContext) {
        let mut o = general(cx, "https://a.example/x");
        o.shell(|s, window, cx| {
            let root = s
                .list
                .as_mut()
                .and_then(|list| list.row(0))
                .expect("the message");
            s.open_thread(&root, window, cx);
        });
        o.cx.run_until_parked();
        let text = o.cx.debug_bounds("thread-root-text").expect("drawn");
        right_click(&mut o, text.origin + point(px(12.), px(10.)));
        assert_eq!(
            menu(&mut o),
            (
                "Link to a.example".into(),
                LINK[..2].iter().map(|r| r.to_string()).collect()
            )
        );
        o.cx.simulate_keystrokes("down enter");
        o.cx.run_until_parked();
        assert_eq!(o.cx.opened_url().as_deref(), Some("https://a.example/x"));
    }

    fn asks_about(press: Press) -> Option<String> {
        match press {
            Press::Ask(goes) => Some(goes.host),
            _ => None,
        }
    }

    #[test]
    fn a_link_opens_at_once_only_when_it_names_its_own_host() {
        let none = HashSet::new();
        assert_eq!(
            press("https://a.example", "https://A.example/x", &none),
            Press::Open("https://a.example/x".into()),
            "what opens is the address as parsed"
        );
        assert_eq!(
            press("a.example", "https://a.example", &none),
            Press::Open("https://a.example/".into())
        );
        let ask = press("good.example", "https://evil.example/login", &none);
        assert_eq!(asks_about(ask).as_deref(), Some("evil.example"));
        let ask = press("apple.example", "https://аpple.example", &none);
        assert_eq!(
            asks_about(ask).as_deref(),
            Some("xn--pple-43d.example"),
            "a lookalike is named as what it is"
        );
        let ask = press("https://аpple.example", "https://аpple.example", &none);
        assert_eq!(
            asks_about(ask).as_deref(),
            Some("xn--pple-43d.example"),
            "also when it's written so"
        );
        for (written, address) in [
            (
                "www.аpple.example/?u=https://x",
                "https://www.аpple.example/?u=https://x",
            ),
            (
                "https://www.аpple.example/://x",
                "https://www.аpple.example/://x",
            ),
        ] {
            assert_eq!(
                asks_about(press(written, address, &none)).as_deref(),
                Some("www.xn--pple-43d.example"),
                "{written}"
            );
        }
    }

    #[test]
    fn a_host_said_yes_to_opens_at_once_after() {
        let trusted = HashSet::from(["docs.example".to_owned()]);
        assert_eq!(
            press("the docs", "https://Docs.example/a", &trusted),
            Press::Open("https://docs.example/a".into())
        );
        let ask = press("the docs", "https://other.example", &trusted);
        assert_eq!(asks_about(ask).as_deref(), Some("other.example"));
    }

    #[test]
    fn nothing_but_plain_web_and_mail_addresses_ever_opens() {
        let trusted = HashSet::from(["evil.example".to_owned()]);
        for address in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,x",
            "yapp://x",
            "evil.example",
            "https://good.example@evil.example",
            "https://good.example\\@evil.example",
            "https://evil.example/\u{202e}x",
        ] {
            assert_eq!(
                press(address, address, &trusted),
                Press::Refuse,
                "{address}"
            );
        }
    }
}
