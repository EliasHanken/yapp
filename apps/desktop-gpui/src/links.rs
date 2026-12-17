//! Opening a link pressed in a message (#165 step d). Only `http`, `https` and `mailto`
//! addresses ever open, through the system. A link whose text doesn't show where it
//! goes (`[bank.example](https://evil.example)`) asks first, naming the real host; once
//! you've said yes to a host, its links open at once until you quit. Nothing about a
//! link is fetched: no previews.

use std::collections::HashSet;

use gpui::{App, Context, SharedString, Window};
use yapp_client_core::format;

use crate::confirm::{Confirmation, asks};
use crate::shell::Shell;

/// What pressing a link does.
#[derive(Debug, PartialEq, Eq)]
enum Press<'a> {
    /// Open it now.
    Open,
    /// Ask first, naming where it really goes.
    Ask { host: &'a str },
    /// Nothing: it isn't an address that opens.
    Refuse,
}

/// What pressing a link showing `text` and going to `address` does, given the hosts
/// already said yes to.
fn press<'a>(text: &str, address: &'a str, trusted: &HashSet<String>) -> Press<'a> {
    let Some(host) = format::destination(address) else {
        return Press::Refuse;
    };
    if format::shows_its_target(text, address) || trusted.contains(&host.to_ascii_lowercase()) {
        Press::Open
    } else {
        Press::Ask { host }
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
    fn open_link(
        &mut self,
        text: &str,
        address: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match press(text, address, &self.trusted_hosts) {
            Press::Refuse => {}
            Press::Open => cx.open_url(address),
            Press::Ask { host } => {
                let ask = asks::open_link(text, host, address);
                let (host, address) = (host.to_ascii_lowercase(), address.to_owned());
                let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
                    this.trusted_hosts.insert(host.clone());
                    cx.open_url(&address);
                });
                self.ask(confirmation, window, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_opens_at_once_only_when_it_shows_where_it_goes() {
        let none = HashSet::new();
        assert_eq!(
            press("https://a.example", "https://a.example", &none),
            Press::Open
        );
        assert_eq!(press("a.example", "https://a.example", &none), Press::Open);
        assert_eq!(
            press("bank.example", "https://evil.example/login", &none),
            Press::Ask {
                host: "evil.example"
            }
        );
        assert_eq!(
            press(
                "https://bank.example",
                "https://bank.example@evil.example",
                &none
            ),
            Press::Ask {
                host: "evil.example"
            }
        );
    }

    #[test]
    fn a_host_said_yes_to_opens_at_once_after() {
        let trusted = HashSet::from(["docs.example".to_owned()]);
        assert_eq!(
            press("the docs", "https://Docs.example/a", &trusted),
            Press::Open
        );
        assert_eq!(
            press("the docs", "https://other.example", &trusted),
            Press::Ask {
                host: "other.example"
            }
        );
    }

    #[test]
    fn nothing_but_web_and_mail_addresses_ever_opens() {
        let trusted = HashSet::from(["evil.example".to_owned()]);
        for address in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,x",
            "yapp://x",
            "evil.example",
        ] {
            assert_eq!(
                press(address, address, &trusted),
                Press::Refuse,
                "{address}"
            );
        }
    }
}
