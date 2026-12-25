//! A server's address as people type it: `chat.example.org`, `localhost:7171`, or a link
//! copied from the browser.
//!
//! Without a scheme it's `https://`, and `http://` only for this computer itself. That's
//! decided here, by the address alone: nothing tries one and then the other, so nobody on
//! the way can have the app sign in without encryption.

use url::{Host, Url};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("“{0}” is not a server address.")]
pub struct NotAnAddress(String);

/// The server `typed` names: its scheme, host and port. A path isn't part of it, and a name
/// or password before the host never is.
pub fn read(typed: &str) -> Result<Url, NotAnAddress> {
    let whole = read_with_path(typed)?;
    let origin = whole.origin().ascii_serialization();
    let bare = whole.username().is_empty() && whole.password().is_none();
    let origin = Url::parse(&origin).ok().filter(|_| bare);
    origin.ok_or_else(|| NotAnAddress(typed.trim().to_owned()))
}

/// The same with all that was typed after the host, for a server under a path.
pub fn read_with_path(typed: &str) -> Result<Url, NotAnAddress> {
    let typed = typed.trim();
    let url = match has_scheme(typed) {
        true => Url::parse(typed).ok(),
        false => (Url::parse(&format!("https://{typed}")).ok())
            .filter(|url| !is_this_computer(url))
            .or_else(|| Url::parse(&format!("http://{typed}")).ok()),
    };
    url.filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        .ok_or_else(|| NotAnAddress(typed.to_owned()))
}

/// The server `typed` names if it reads as whole, for asking it something before the
/// person says they're done: a name with an ending (`chat.example.org`, not `chat.e`), all
/// four numbers of an address (`192.168.1` would be read as another computer's), or this
/// computer.
pub fn read_whole(typed: &str) -> Option<Url> {
    let url = read(typed).ok()?;
    let ends = match url.host()? {
        Host::Domain(name) => (name.rsplit_once('.')).is_some_and(|(_, end)| end.len() > 1),
        Host::Ipv4(_) | Host::Ipv6(_) => true,
    };
    let as_typed = typed.to_lowercase().contains(url.host_str()?);
    (as_typed && (ends || is_this_computer(&url))).then_some(url)
}

/// Whether `url` names the computer it's used on, where nothing crosses a network.
pub fn is_this_computer(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// In `localhost:7171` and `chat.example.org:8443` the colon comes before a port.
fn has_scheme(typed: &str) -> bool {
    let name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.');
    (typed.split_once(':'))
        .is_some_and(|(scheme, rest)| rest.starts_with('/') && scheme.chars().all(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_people_type_and_the_server_they_mean() {
        for (typed, meant) in [
            ("chat.example.org", "https://chat.example.org/"),
            ("chat.example.org:8443", "https://chat.example.org:8443/"),
            ("  chat.example.org \n", "https://chat.example.org/"),
            ("Chat.Example.org/", "https://chat.example.org/"),
            ("chat.example.org/i/yapp_i_abc", "https://chat.example.org/"),
            (
                "chat.example.org/a?b=https://c.example",
                "https://chat.example.org/",
            ),
            ("192.168.1.5:7171", "https://192.168.1.5:7171/"),
            ("localhost.example.org", "https://localhost.example.org/"),
            // This computer.
            ("localhost", "http://localhost/"),
            ("localhost:7171", "http://localhost:7171/"),
            ("LOCALHOST:7171/", "http://localhost:7171/"),
            ("localhost:443", "http://localhost:443/"),
            ("127.0.0.1", "http://127.0.0.1/"),
            ("127.0.0.1:7171", "http://127.0.0.1:7171/"),
            ("[::1]", "http://[::1]/"),
            ("[::1]:7171", "http://[::1]:7171/"),
            // A scheme stays as typed.
            ("https://chat.example.org", "https://chat.example.org/"),
            (
                "https://chat.example.org/a/b#c",
                "https://chat.example.org/",
            ),
            ("HTTPS://chat.example.org", "https://chat.example.org/"),
            ("http://chat.example.org", "http://chat.example.org/"),
            ("https://localhost:7171", "https://localhost:7171/"),
            ("http://127.0.0.1:7171", "http://127.0.0.1:7171/"),
        ] {
            let read = read(typed).map(String::from);
            assert_eq!(read.as_deref(), Ok(meant), "{typed}");
        }
    }

    #[test]
    fn what_is_no_server_address() {
        for typed in [
            "",
            "   ",
            "my server",
            "https://",
            "http:///",
            "ftp://chat.example.org",
            "yapp://invite/chat.example.org/yapp_i_abc",
            "file:///etc/hosts",
            "mailto:mira@example.org",
            "mira@example.org",
            "https://chat.example.org@example.com",
            "chat.example.org:port",
            "chat.example.org:99999",
            "::1",
        ] {
            assert_eq!(read(typed), Err(NotAnAddress(typed.trim().into())));
        }
        let why = read(" my server ").unwrap_err().to_string();
        assert_eq!(why, "“my server” is not a server address.");
    }

    #[test]
    fn half_an_address_isnt_whole() {
        for typed in [
            "chat.example.org",
            "Chat.Example.org:8443",
            "https://chat.example.org/",
            "localhost:7171",
            "127.0.0.1",
            "192.168.1.5:7171",
            "[::1]:7171",
        ] {
            assert_eq!(read_whole(typed), read(typed).ok(), "{typed}");
        }
        for typed in [
            "",
            "https://",
            "chat",
            "chat.",
            "chat.e",
            "localhos",
            "10",
            "192.168",
            "192.168.1",
            "my server",
        ] {
            assert_eq!(read_whole(typed), None, "{typed}");
        }
    }

    #[test]
    fn a_server_under_a_path_keeps_it_where_thats_asked_for() {
        let read = |typed| read_with_path(typed).map(String::from);
        let under = Ok("https://example.org/yapp/".to_owned());
        assert_eq!(read("example.org/yapp/"), under);
        assert_eq!(read("https://example.org/yapp/"), under);
    }
}
