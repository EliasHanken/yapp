//! The line that starts `yapp-term`, for the shell that a person has. Whatever is in a path,
//! the shell takes it as one word and does nothing it says.

use std::path::Path;

/// Runs `program` in `sh` and its like, for an app with the data folder `data`.
pub(super) fn for_sh(program: &Path, data: Option<&Path>) -> String {
    let data = data.map(|data| format!("YAPP_DATA_DIR={} ", quoted(&data.to_string_lossy())));
    data.unwrap_or_default() + &quoted(&program.to_string_lossy())
}

/// The same in PowerShell, which Windows Terminal opens too. Without anything to quote it
/// also runs in `cmd`.
pub(super) fn for_powershell(program: &Path, data: Option<&Path>) -> String {
    let data = data.map(|data| {
        let data = powershell_quoted(&data.to_string_lossy());
        format!("$env:YAPP_DATA_DIR = {data}; ")
    });
    let program = program.to_string_lossy();
    let plain = |c: char| c.is_ascii_alphanumeric() || r"\:._-".contains(c);
    data.unwrap_or_default()
        + &match !program.is_empty() && program.chars().all(plain) {
            true => program.into_owned(),
            false => format!("& {}", powershell_quoted(&program)),
        }
}

/// `word` as one word for `sh`.
fn quoted(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+".contains(c);
    match !word.is_empty() && word.chars().all(plain) {
        true => word.to_owned(),
        false => format!("'{}'", word.replace('\'', r"'\''")),
    }
}

/// `word` as one word for PowerShell, to which typographic quotes are quotes as well.
fn powershell_quoted(word: &str) -> String {
    let mut quoted = String::from("'");
    for c in word.chars() {
        if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
            quoted.push(c);
        }
        quoted.push(c);
    }
    quoted + "'"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(program: &str) -> String {
        for_sh(Path::new(program), None)
    }

    fn powershell(program: &str) -> String {
        for_powershell(Path::new(program), None)
    }

    #[test]
    fn a_plain_path_stays_as_it_is_and_another_is_quoted() {
        let plain = "/home/ola/yapp-0.0.4/yapp-term";
        assert_eq!(sh(plain), plain);
        assert_eq!(
            sh("/home/ola/My apps/it's $HOME/yapp-term"),
            r"'/home/ola/My apps/it'\''s $HOME/yapp-term'"
        );
        let plain = r"C:\Users\ola\AppData\Local\Programs\YAPP\yapp-term.exe";
        assert_eq!(powershell(plain), plain);
        assert_eq!(
            powershell(r"C:\Users\Ola N\it's $HOME\yapp-term.exe"),
            r"& 'C:\Users\Ola N\it''s $HOME\yapp-term.exe'"
        );
    }

    #[test]
    fn an_app_with_a_data_folder_of_its_own_is_named_too() {
        assert_eq!(
            for_sh(
                Path::new("/opt/yapp-term"),
                Some(Path::new("/tmp/two words"))
            ),
            "YAPP_DATA_DIR='/tmp/two words' /opt/yapp-term"
        );
        assert_eq!(
            for_powershell(
                Path::new(r"C:\yapp-term.exe"),
                Some(Path::new(r"C:\two words"))
            ),
            r"$env:YAPP_DATA_DIR = 'C:\two words'; C:\yapp-term.exe"
        );
    }

    /// The shell itself reads what is quoted back as one word.
    #[test]
    fn a_shell_takes_whats_quoted_as_it_was() {
        #[cfg(unix)]
        let said = |word: &str| {
            std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(format!("printf %s {}", quoted(word)))
                .output()
        };
        #[cfg(windows)]
        let said = |word: &str| {
            let word = powershell_quoted(word);
            // As text it would come in the console's own characters.
            let bytes = format!("[Text.Encoding]::UTF8.GetBytes({word})");
            let write =
                format!("$b = {bytes}; [Console]::OpenStandardOutput().Write($b, 0, $b.Length)");
            std::process::Command::new("powershell")
                .args(["-NoProfile", "-Command", &write])
                .output()
        };
        for word in [
            "a b",
            "it's",
            "\u{2018}a\u{2019}b\u{201a}c\u{201b}",
            "$(id)`id`\\\"",
            "~/x",
            "-n;&|*?",
            "ü\nü",
        ] {
            let said = said(word).expect("a shell");
            assert_eq!(String::from_utf8_lossy(&said.stdout), word);
        }
    }
}
