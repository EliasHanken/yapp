//! The line that starts a program on someone's computer, made here and nowhere else. They paste
//! it into a terminal, and what's in it came from the server, so nothing goes in that a terminal
//! could take for more than words.

use std::path::{Path, PathBuf};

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

/// The helper on this computer, as the terminal takes it that [`System::terminal_in_folder`]
/// opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Helper {
    word: String,
    /// The folder it names in full, if it does. That may say who someone is.
    pub says_folder: Option<PathBuf>,
}

impl Helper {
    pub(super) fn at(path: &Path) -> Helper {
        let own = match System::this_one() {
            System::Windows => "APPDATA",
            System::Mac | System::Linux => "HOME",
        };
        Helper::from_own(path, std::env::var_os(own).map(PathBuf::from).as_deref())
    }

    /// `own` is the folder that a terminal knows as this user's.
    fn from_own(path: &Path, own: Option<&Path>) -> Helper {
        let windows = System::this_one() == System::Windows;
        let short = own.and_then(|own| match windows {
            true => line::for_powershell_from_app_data(path, own),
            false => line::for_sh_from_home(path, own),
        });
        if let Some(word) = short {
            return Helper {
                word,
                says_folder: None,
            };
        }
        Helper {
            word: match windows {
                true => line::for_powershell(path, None),
                false => line::for_sh(path, None),
            },
            says_folder: path.parent().map(Path::to_owned),
        }
    }
}

/// The line that links this computer with `code` and has `helper` start the program.
pub(super) fn start(helper: &Helper, server: &str, code: &str) -> Option<String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    let address = address(server)?;
    (!code.is_empty() && code.chars().all(plain))
        .then(|| format!("{} --server {address} --link {code}", again(helper)))
}

/// The line that starts it once this computer is linked.
pub(super) fn again(helper: &Helper) -> String {
    format!("{} run", helper.word)
}

/// The line that tries the program in this folder, without a server.
pub(super) fn check(helper: &Helper) -> String {
    format!("{} check", helper.word)
}

/// The line that opens the web game in this folder in a browser, without a server.
pub(super) fn play(helper: &Helper) -> String {
    format!("{} play", helper.word)
}

/// Whether both are the address of one server, however they're written.
pub(super) fn same_server(a: &str, b: &str) -> bool {
    let read = |address| Some(server_address::read(address).ok()?.origin());
    read(a).is_some_and(|a| Some(a) == read(b))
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

    fn helper() -> Helper {
        Helper::from_own(Path::new("yapp-panel"), None)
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
                start(&helper(), server, "K7QM-4M2B"),
                Some(format!("yapp-panel run --server {inside} --link K7QM-4M2B"))
            );
            assert_eq!(refused(server), None);
        }
    }

    /// Where a Mac keeps an app's data has a space in it.
    #[test]
    fn the_helpers_path_is_one_word() {
        let helper = Path::new("/Users/ola/Library/Application Support/yapp/yapp-panel");
        let helper = &Helper::from_own(helper, None);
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

    /// People pass the line on, and paste it into an AI.
    #[test]
    fn whose_computer_it_is_isnt_in_the_line() {
        let home = std::env::temp_dir().join("ola");
        let path = home.join("Application Support").join("yapp-panel");
        let helper = Helper::from_own(&path, Some(&home));
        let line = start(&helper, "https://chat.example.org", "K7QM-4M2B").unwrap();
        for line in [line, again(&helper), check(&helper)] {
            assert!(!line.contains("ola"), "{line}");
            let own = line.contains("\"$HOME/") || line.contains("\"$env:APPDATA\\");
            assert!(own && line.contains("yapp-panel\" "), "{line}");
        }
        assert_eq!(helper.says_folder, None);

        // A data folder that's elsewhere has to be named, and the page says so.
        let helper = Helper::from_own(&path, Some(Path::new("/somewhere")));
        assert_eq!(helper.says_folder.as_deref(), path.parent());
        assert!(again(&helper).contains("ola"));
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
            assert_eq!(start(&helper(), server, "K7QM-4M2B"), None, "{server}");
        }
        for code in ["", "K7QM;reboot", "K7QM 4M2B", "$(reboot)", "K7QM\n4M2B"] {
            assert_eq!(
                start(&helper(), "https://chat.example.org", code),
                None,
                "{code}"
            );
        }
    }

    #[test]
    fn a_code_isnt_sent_where_it_can_be_read() {
        assert_eq!(
            start(&helper(), "http://chat.example.org", "K7QM-4M2B"),
            None
        );
        assert!(refused("http://chat.example.org").is_some());
    }
}
