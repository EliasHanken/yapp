//! Opening a link pressed in a message (#165 step d). Only `http`, `https` and `mailto`
//! addresses ever open, through the system. A link whose text doesn't show where it
//! goes (`[bank.example](https://evil.example)`, or a host in letters that may only look
//! like others) asks first, naming the real host; once you've said yes to a host, its links
//! open at once until you quit. Nothing about a link is fetched: no previews.

use std::collections::HashSet;

use gpui::{App, Context, SharedString, Window};
use yapp_client_core::format::{self, Destination};

use crate::confirm::{Confirmation, asks};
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
    use gpui::{Modifiers, TestAppContext, point, px};
    use yapp_domain::Role;

    use super::*;
    use crate::a11y_tree;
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
