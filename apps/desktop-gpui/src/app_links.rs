//! `yapp://` links handed to the app (beta slice 4): by the system while it runs or as it
//! starts (macOS, through GPUI's open-URL callback), or as an argument when the system
//! starts it for one (Windows and Linux register `"<app>" "%1"` / `%u`). There a start
//! while YAPP runs hands its links to the running one and ends
//! (`yapp_single_instance`), which parses them here like any other. Only
//! `yapp://invite/<host>/<code>` is taken ([`yapp_protocol::invite::parse_app_link`]);
//! anything else is dropped, and the log never carries a link, since its code lets
//! anyone in. What's taken goes to the root view, which asks before anything happens
//! (`invite_offer`).

use yapp_protocol::invite::{APP_SCHEME, AppInvite, parse_app_link};

/// What reaches the running app.
#[derive(Debug)]
pub(crate) enum Arrival {
    /// Another start of the app handed over to this one: show the window.
    Show,
    Invite(AppInvite),
}

/// What a start hands to the copy already running: its `yapp:` arguments, as given (the
/// running copy parses each).
pub(crate) fn to_hand_over(args: impl IntoIterator<Item = String>) -> Vec<String> {
    args.into_iter()
        .skip(1)
        .filter(|a| is_app_link(a))
        .collect()
}

/// The invites among `urls`; the rest are dropped.
pub(crate) fn invites(urls: impl IntoIterator<Item = String>) -> Vec<AppInvite> {
    urls.into_iter()
        .filter(|u| is_app_link(u))
        .filter_map(|u| {
            let invite = parse_app_link(&u);
            if invite.is_none() {
                log::warn!("ignored a yapp:// link that isn't an invite");
            }
            invite
        })
        .collect()
}

/// The invites in the command line: the arguments after the program that are `yapp:`
/// links (the system passes one; any other argument is the app's own).
pub(crate) fn from_args(args: impl IntoIterator<Item = String>) -> Vec<AppInvite> {
    invites(args.into_iter().skip(1))
}

fn is_app_link(arg: &str) -> bool {
    arg.get(..APP_SCHEME.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(APP_SCHEME))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_command_line_gives_only_invites() {
        let got = from_args(args(&[
            "yapp://invite/not-the-program/yapp_i_x",
            "--bench-scroll",
            "yapp://invite/chat.example.org/yapp_i_abc",
            "yapp://invite/chat.example.org/yapp_i_abc?then=more",
            "yapp://settings/delete-account",
            "https://chat.example.org/i/yapp_i_abc",
        ]));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].host, "chat.example.org");
        assert_eq!(got[0].code, "yapp_i_abc");
    }

    #[test]
    fn a_later_start_hands_over_its_links_and_nothing_else() {
        let got = to_hand_over(args(&[
            "yapp://invite/not-the-program/yapp_i_x",
            "--bench-scroll",
            "yapp://invite/chat.example.org/yapp_i_abc",
            "YAPP://settings/delete-account",
            "https://chat.example.org/i/yapp_i_abc",
        ]));
        // The running copy parses each, so an unknown `yapp:` link goes too and is
        // dropped there.
        assert_eq!(
            got,
            args(&[
                "yapp://invite/chat.example.org/yapp_i_abc",
                "YAPP://settings/delete-account"
            ])
        );
        assert_eq!(invites(got).len(), 1);
    }

    #[test]
    fn links_from_the_system_are_read_the_same_way() {
        let got = invites(args(&[
            "YAPP://invite/Chat.Example.org/yapp_i_abc/",
            "yapp://invite/user@evil.example/yapp_i_abc",
            "file:///etc/passwd",
        ]));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].origin, "https://chat.example.org");
    }
}
