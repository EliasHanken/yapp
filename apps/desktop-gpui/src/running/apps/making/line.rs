//! The line that starts a program on someone's computer, made here and nowhere else. They paste
//! it into a terminal, and what's in it came from the server, so nothing goes in that a terminal
//! could take for more than words.

use std::path::Path;

use yapp_client_core::server_address;
use yapp_helper_program::line;

/// Which kind of computer it's for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum System {
    Windows,
    Mac,
    Linux,
}

impl System {
    pub(super) const ALL: [System; 3] = [System::Windows, System::Mac, System::Linux];

    pub(super) fn this_one() -> System {
        match std::env::consts::OS {
            "windows" => System::Windows,
            "macos" => System::Mac,
            _ => System::Linux,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            System::Windows => "Windows",
            System::Mac => "Mac",
            System::Linux => "Linux",
        }
    }

    /// The easiest way to a terminal that's in a folder.
    pub(super) fn terminal_in_folder(self) -> &'static str {
        match self {
            System::Windows => {
                "Open the folder in File Explorer, click the address bar at the top, type \
                 powershell and press Enter."
            }
            System::Mac => {
                "Open Terminal, type cd and a space, drag the folder into the window and press \
                 Enter."
            }
            System::Linux => {
                "Open the folder in your file manager, right-click in it and choose to open a \
                 terminal there."
            }
        }
    }
}

/// Why no computer can be linked to the server at `server`, if none can: a code sent there
/// could be read on its way.
pub(super) fn refused(server: &str) -> Option<&'static str> {
    if address(server).is_some() {
        return None;
    }
    Some(
        "A computer can only be linked to a server with an https address. Ask whoever runs this \
         server.",
    )
}

/// The line that links this computer with `code` and has `helper` start the program.
pub(super) fn start(helper: &Path, server: &str, code: &str) -> Option<String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    let address = address(server)?;
    (!code.is_empty() && code.chars().all(plain))
        .then(|| format!("{} --server {address} --link {code}", again(helper)))
}

/// The line that starts it once this computer is linked.
pub(super) fn again(helper: &Path) -> String {
    format!("{} run", word(helper))
}

/// The line that tries the program in this folder, without a server.
pub(super) fn check(helper: &Path) -> String {
    format!("{} check", word(helper))
}

/// `helper` for the terminal that [`System::terminal_in_folder`] opens on this computer.
fn word(helper: &Path) -> String {
    match System::this_one() {
        System::Windows => line::for_powershell(helper, None),
        System::Mac | System::Linux => line::for_sh(helper, None),
    }
}

/// `server` as it goes in a line.
fn address(server: &str) -> Option<String> {
    let url = server_address::read(server).ok()?;
    if url.scheme() != "https" && !server_address::is_this_computer(&url) {
        return None;
    }
    let address = url.origin().ascii_serialization();
    // The web allows a ; or a $ in a name, and to a terminal those are more than words.
    let plain = |c: char| c.is_ascii_alphanumeric() || ".-:/[]".contains(c);
    if !address.chars().all(plain) {
        return None;
    }
    // To some terminals brackets mean files with such a name.
    Some(match address.contains('[') {
        true => format!("\"{address}\""),
        false => address,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn helper() -> &'static Path {
        Path::new("/opt/yapp-panel")
    }

    #[test]
    fn it_has_the_servers_address_and_the_code() {
        for (server, inside) in [
            ("https://chat.example.org", "https://chat.example.org"),
            (
                "https://chat.example.org:8443",
                "https://chat.example.org:8443",
            ),
            ("http://127.0.0.1:7171", "http://127.0.0.1:7171"),
            (
                "https://[2001:db8::1]:7171",
                "\"https://[2001:db8::1]:7171\"",
            ),
        ] {
            assert_eq!(
                start(helper(), server, "K7QM-4M2B"),
                Some(format!(
                    "/opt/yapp-panel run --server {inside} --link K7QM-4M2B"
                ))
            );
            assert_eq!(refused(server), None);
        }
    }

    /// Where a Mac keeps an app's data has a space in it.
    #[test]
    fn the_helpers_path_is_one_word() {
        let helper = Path::new("/Users/ola/Library/Application Support/yapp/yapp-panel");
        let quoted = "'/Users/ola/Library/Application Support/yapp/yapp-panel'";
        let quoted = match System::this_one() {
            System::Windows => format!("& {quoted}"),
            System::Mac | System::Linux => quoted.to_owned(),
        };
        assert_eq!(again(helper), format!("{quoted} run"));
        assert_eq!(check(helper), format!("{quoted} check"));
        let start = start(helper, "https://chat.example.org", "K7QM-4M2B").unwrap();
        assert!(
            start.starts_with(&format!("{quoted} run --server")),
            "{start}"
        );
    }

    #[test]
    fn nothing_a_terminal_would_do_goes_in() {
        for server in [
            "https://a;reboot",
            "https://$(reboot)",
            "https://a&reboot",
            "https://`reboot`",
            "https://a'b",
        ] {
            assert_eq!(start(helper(), server, "K7QM-4M2B"), None, "{server}");
        }
        for code in ["", "K7QM;reboot", "K7QM 4M2B", "$(reboot)", "K7QM\n4M2B"] {
            assert_eq!(
                start(helper(), "https://chat.example.org", code),
                None,
                "{code}"
            );
        }
    }

    #[test]
    fn a_code_isnt_sent_where_it_can_be_read() {
        assert_eq!(
            start(helper(), "http://chat.example.org", "K7QM-4M2B"),
            None
        );
        assert!(refused("http://chat.example.org").is_some());
    }
}
