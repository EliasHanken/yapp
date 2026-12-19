//! Scrubbing a crash report's text: a panic's message and its frames. Pattern-based, so
//! it errs on the side of cutting: the person sees the result before it's sent (T68).
//!
//! In order:
//! 1. control and bidi-override characters go;
//! 2. this machine's home folder, user name and host name ([`Machine`]) become `~`,
//!    `<user>` and `<host>`;
//! 3. after `Err value: `, `left: ` or `right: ` (a value's `Debug`), the line is cut;
//! 4. quoted text becomes `"…"` (a backticked name stays if it's short);
//! 5. URLs, emails, IP addresses and host names become `<url>`, `<email>`, `<ip>` and
//!    `<host>`;
//! 6. token-like runs (long, with digits) become `<redacted>`;
//! 7. the result is cut to [`MAX_CHARS`].

use std::net::{IpAddr, Ipv6Addr};

/// The longest scrubbed text, in characters.
pub const MAX_CHARS: usize = 300;

/// A backticked span longer than this is cut like a quote.
const MAX_BACKTICKED: usize = 40;

/// A run shorter than this is never taken for a token.
const MIN_TOKEN: usize = 20;

/// Top-level domains taken as a host name's end. Not `rs` (Serbia's, but also every
/// Rust file name).
const TLDS: &[&str] = &[
    "com",
    "net",
    "org",
    "io",
    "dev",
    "app",
    "ai",
    "me",
    "co",
    "info",
    "xyz",
    "chat",
    "cloud",
    "de",
    "uk",
    "eu",
    "fr",
    "nl",
    "no",
    "se",
    "dk",
    "fi",
    "ch",
    "at",
    "us",
    "ca",
    "local",
    "lan",
    "internal",
    "home",
    "test",
    "localhost",
];

/// What identifies the machine a report is written on, to be taken out of it. The
/// server scrubs with [`Machine::none`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Machine {
    pub home: Option<String>,
    pub user: Option<String>,
    pub host: Option<String>,
}

impl Machine {
    /// Nothing known: the server's view of a report.
    pub fn none() -> Machine {
        Machine::default()
    }

    /// This machine, read once at startup. A user or host name under 3 characters is
    /// left out: as a whole word it would blank ordinary text (the home folder still
    /// goes).
    pub fn this() -> Machine {
        let home = ["HOME", "USERPROFILE"]
            .iter()
            .find_map(|var| std::env::var(var).ok())
            .filter(|h| h.len() > 1);
        let long = |name: String| (name.chars().count() >= 3).then_some(name);
        Machine {
            home,
            user: whoami::username().ok().and_then(long),
            host: whoami::hostname().ok().and_then(long),
        }
    }
}

/// `text` with anything personal taken out, on one line (no control characters at all),
/// at most [`MAX_CHARS`] long.
pub fn scrub_text(text: &str, machine: &Machine) -> String {
    let text: String = text.chars().filter(|c| !is_hidden(*c)).collect();
    let text = replace_machine(&text, machine);
    // Before newlines go: a `Debug` dump is cut to the end of its line.
    let text = cut_debug_values(&text);
    let text = cut_quotes(&text);
    let text = replace_words(&text);
    let text: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
        .collect();
    cap(&text, MAX_CHARS)
}

/// Control and bidi-override characters (tabs and newlines become spaces at the end).
fn is_hidden(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}')
}

fn replace_machine(text: &str, machine: &Machine) -> String {
    let mut out = text.to_owned();
    if let Some(home) = machine.home.as_deref().filter(|h| h.len() > 1) {
        out = out.replace(home.trim_end_matches(['/', '\\']), "~");
    }
    if let Some(user) = machine.user.as_deref() {
        out = replace_word(&out, user, "<user>");
    }
    if let Some(host) = machine.host.as_deref() {
        out = replace_word(&out, host, "<host>");
    }
    out
}

/// Every `word` in `text` that stands alone (not inside a longer word), as `with`.
fn replace_word(text: &str, word: &str, with: &str) -> String {
    if word.chars().count() < 2 {
        return text.to_owned();
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(word) {
        let before = rest[..at].chars().next_back();
        let after = rest[at + word.len()..].chars().next();
        out.push_str(&rest[..at]);
        if before.is_some_and(is_word) || after.is_some_and(is_word) {
            out.push_str(word);
        } else {
            out.push_str(with);
        }
        rest = &rest[at + word.len()..];
    }
    out.push_str(rest);
    out
}

/// A value's `Debug` after these is data, not code: the rest of its line goes. The
/// standard library's `unwrap` and `assert_eq!` messages use them.
const DEBUG_MARKERS: &[&str] = &["`Err` value: ", "Err value: ", "left: ", "right: "];

fn cut_debug_values(text: &str) -> String {
    text.split('\n')
        .map(|line| {
            match DEBUG_MARKERS
                .iter()
                .filter_map(|m| line.find(m).map(|at| at + m.len()))
                .min()
            {
                Some(end) => format!("{}…", &line[..end]),
                None => line.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Quoted text as `"…"`: double quotes always; single quotes only as quotes, not
/// apostrophes (`can't`); backticks when longer than [`MAX_BACKTICKED`]. An unclosed
/// quote cuts to the end.
fn cut_quotes(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let opens = match c {
            '"' | '`' => true,
            '\'' => i == 0 || !chars[i - 1].is_alphanumeric(),
            _ => false,
        };
        if !opens {
            out.push(c);
            i += 1;
            continue;
        }
        let close = (i + 1..chars.len()).find(|&j| {
            chars[j] == c && (c != '\'' || chars.get(j + 1).is_none_or(|n| !n.is_alphanumeric()))
        });
        let end = close.unwrap_or(chars.len());
        let inner = end - i - 1;
        if c == '`' && close.is_some() && inner <= MAX_BACKTICKED {
            out.extend(&chars[i..=end]);
        } else {
            out.push(c);
            out.push('…');
            if close.is_some() {
                out.push(c);
            }
        }
        i = end + 1;
    }
    out
}

/// Each whitespace-separated word, classified on its own.
fn replace_words(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    for c in text.chars() {
        if c.is_whitespace() {
            out.push_str(&replace_word_kind(&word));
            word.clear();
            out.push(c);
        } else {
            word.push(c);
        }
    }
    out.push_str(&replace_word_kind(&word));
    out
}

/// Punctuation around a word, kept as it was.
const WRAPPING: &[char] = &[
    '(', ')', '[', ']', '{', '}', '<', '>', ',', ';', '"', '\'', '`', '.', ':', '!', '?',
];

fn replace_word_kind(word: &str) -> String {
    let core = word.trim_matches(WRAPPING);
    if core.is_empty() {
        return word.to_owned();
    }
    let start = word.find(core).unwrap_or(0);
    let (mut before, after) = (&word[..start], &word[start + core.len()..]);
    let replaced = if core.contains("://") {
        "<url>".to_owned()
    } else if is_email(core) {
        "<email>".to_owned()
    } else if is_ip(core) {
        // `[::1]:443`: the bracket goes with the address.
        if core.contains(']') {
            before = before.strip_suffix('[').unwrap_or(before);
        }
        "<ip>".to_owned()
    } else if is_host(core) {
        "<host>".to_owned()
    } else {
        redact_tokens(core)
    };
    format!("{before}{replaced}{after}")
}

fn is_email(word: &str) -> bool {
    match word.split_once('@') {
        Some((name, domain)) => {
            !name.is_empty() && domain.contains('.') && !domain.starts_with('.')
        }
        None => false,
    }
}

/// An IPv4 or IPv6 address, perhaps with a port or in brackets.
fn is_ip(word: &str) -> bool {
    let bare = word.trim_start_matches('[');
    let bare = bare.split(']').next().unwrap_or(bare);
    if bare.parse::<IpAddr>().is_ok() {
        // Rust paths like `a::b` parse as IPv6: an address has a digit.
        return bare.contains(|c: char| c.is_ascii_digit());
    }
    // `1.2.3.4:5678`
    if let Some((addr, port)) = bare.rsplit_once(':')
        && port.chars().all(|c| c.is_ascii_digit())
        && addr.parse::<IpAddr>().is_ok()
    {
        return true;
    }
    bare.parse::<Ipv6Addr>().is_ok()
}

/// `name.tld` or `a.b.tld` (perhaps `:port`), with a known top-level domain.
fn is_host(word: &str) -> bool {
    let host = match word.rsplit_once(':') {
        Some((host, port)) if port.chars().all(|c| c.is_ascii_digit()) => host,
        _ => word,
    };
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let labels: Vec<&str> = host.split('.').collect();
    labels.len() >= 2
        && labels
            .iter()
            .all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        && labels
            .last()
            .is_some_and(|tld| TLDS.iter().any(|t| tld.eq_ignore_ascii_case(t)))
}

/// Runs of base64, base64url or hex characters that look like a token, id or key: at
/// least [`MIN_TOKEN`] long with three or more digits, or a code in dash-separated
/// groups (a recovery code's `7KQ2-M9XD-4TZP-81LD`, `abc-123-def-456`): three or more
/// groups of 3 to 8 letters and digits, with three or more digits. Names
/// (`scroll_to_bottom`, `aarch64-apple-darwin`) have few digits and stay.
fn redact_tokens(word: &str) -> String {
    let in_run = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-');
    let mut out = String::with_capacity(word.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        let digits = run.chars().filter(char::is_ascii_digit).count();
        let groups: Vec<&str> = run.split('-').collect();
        let grouped_code = groups.len() >= 3
            && groups.iter().all(|g| {
                (3..=8).contains(&g.len()) && g.chars().all(|c| c.is_ascii_alphanumeric())
            });
        if digits >= 3 && (run.chars().count() >= MIN_TOKEN || grouped_code) {
            out.push_str("<redacted>");
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in word.chars() {
        if in_run(c) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// A stack frame scrubbed. A native frame is `module+0x1a2b`: its offset is kept apart
/// (never part of a token), and a system module's name (`libwebrtc.dylib`,
/// `api-ms-win-core-synch-l1-2-0.dll`) is kept as it is, since its version digits would
/// otherwise read as a token. Every other frame, and every other text, is scrubbed in
/// full ([`scrub_text`]).
pub fn scrub_frame(frame: &str, machine: &Machine) -> String {
    let Some((module, offset)) = frame.rsplit_once("+0x") else {
        return scrub_text(frame, machine);
    };
    if offset.is_empty() || offset.len() > 16 || !offset.chars().all(|c| c.is_ascii_hexdigit()) {
        return scrub_text(frame, machine);
    }
    let module = if is_system_module(module) {
        module.to_owned()
    } else {
        scrub_text(module, machine)
    };
    cap(&format!("{module}+0x{offset}"), MAX_CHARS)
}

/// A shared library's file name as systems name them: plain characters, and a library
/// suffix or a Windows API set's prefix.
fn is_system_module(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let plain = !name.is_empty()
        && name.len() <= 80
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'));
    let library = [".dll", ".so", ".dylib"]
        .iter()
        .any(|suffix| lower.ends_with(suffix))
        || lower.contains(".so.")
        || ["api-ms-win-", "ext-ms-"]
            .iter()
            .any(|prefix| lower.starts_with(prefix));
    plain && library
}

/// At most `max` characters, ending in `…` when cut.
fn cap(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine() -> Machine {
        Machine {
            home: Some("/Users/testperson".into()),
            user: Some("testperson".into()),
            host: Some("testbox".into()),
        }
    }

    #[test]
    fn a_report_holds_no_home_path_user_name_or_server_address() {
        let text = "failed to open /Users/testperson/Library/yapp/cache.sqlite3 for \
                    testperson on testbox while talking to https://chat.example.org/v1/x \
                    and chat.example.org:7171: \"hello from alice\"";
        let scrubbed = scrub_text(text, &machine());
        for leaked in ["testperson", "testbox", "example", "hello from alice"] {
            assert!(!scrubbed.contains(leaked), "{leaked} in {scrubbed}");
        }
        assert!(
            scrubbed.contains("~/Library/yapp/cache.sqlite3"),
            "{scrubbed}"
        );
        assert!(scrubbed.contains("<user> on <host>"), "{scrubbed}");
        assert!(
            scrubbed.contains("<url>") && scrubbed.contains("<host>"),
            "{scrubbed}"
        );
        assert!(scrubbed.ends_with("\"…\""), "{scrubbed}");
    }

    #[test]
    fn a_name_inside_a_longer_word_stays() {
        let m = Machine {
            user: Some("eli".into()),
            ..Machine::none()
        };
        assert_eq!(scrub_text("delivery by eli", &m), "delivery by <user>");
    }

    #[test]
    fn debug_dumps_after_err_value_and_left_right_are_cut() {
        assert_eq!(
            scrub_text(
                "called `Result::unwrap()` on an `Err` value: Io(Custom { body: secret })",
                &Machine::none()
            ),
            "called `Result::unwrap()` on an `Err` value: …"
        );
        assert_eq!(
            scrub_text(
                "called `Result::unwrap()` on an Err value: Message { body: secret }",
                &Machine::none()
            ),
            "called `Result::unwrap()` on an Err value: …"
        );
        assert_eq!(
            scrub_text(
                "assertion `left == right` failed\n  left: 3 secret\n right: 4",
                &Machine::none()
            ),
            "assertion `left == right` failed   left: …  right: …"
        );
    }

    #[test]
    fn quotes_go_but_apostrophes_and_short_names_stay() {
        let m = Machine::none();
        assert_eq!(
            scrub_text("can't parse \"my message\"", &m),
            "can't parse \"…\""
        );
        assert_eq!(
            scrub_text("unknown 'secret thing' here", &m),
            "unknown '…' here"
        );
        assert_eq!(
            scrub_text("called `Option::unwrap()` on a `None` value", &m),
            "called `Option::unwrap()` on a `None` value"
        );
        let long = format!("bad `{}`", "x ".repeat(30));
        assert_eq!(scrub_text(&long, &m), "bad `…`");
        assert_eq!(scrub_text("unclosed \"to the end", &m), "unclosed \"…");
    }

    #[test]
    fn tokens_ips_and_emails_are_redacted() {
        let m = Machine::none();
        assert_eq!(
            scrub_text("token yapp_s_8f3K2mQ9xL4vT7wR1zB6 bad", &m),
            "token <redacted> bad"
        );
        assert_eq!(
            scrub_text("id 01a28a1b-753b-779c-a503-7cdb9818a9ee gone", &m),
            "id <redacted> gone"
        );
        assert_eq!(
            scrub_text("from 192.168.1.20:7171 and [2001:db8::1]:443", &m),
            "from <ip> and <ip>"
        );
        assert_eq!(scrub_text("mail (bob@example.org).", &m), "mail (<email>).");
    }

    #[test]
    fn recovery_and_grouped_codes_in_a_message_are_scrubbed() {
        let m = Machine::none();
        assert_eq!(
            scrub_text("bad code yapp_r_7KQ2-M9XD-4TZP-81LD here", &m),
            "bad code <redacted> here"
        );
        assert_eq!(
            scrub_text("bad code 7KQ2-M9XD-4TZP-81LD here", &m),
            "bad code <redacted> here"
        );
        assert_eq!(scrub_text("got abc-123-def-456", &m), "got <redacted>");
        assert_eq!(scrub_text("ab1-cd2-ef3-gh4-ij5-kl6-mn7", &m), "<redacted>");
        // Free text gets no exemption for module-like names.
        assert_eq!(
            scrub_text("in api-ms-win-core-synch-l1-2-0.dll", &m),
            "in <redacted>.dll"
        );
        // Ordinary names with a few digits stay.
        assert_eq!(
            scrub_text("aarch64-apple-darwin on 2026-12-18", &m),
            "aarch64-apple-darwin on 2026-12-18"
        );
    }

    #[test]
    fn a_system_modules_name_survives_in_a_frame() {
        let m = Machine::none();
        assert_eq!(
            scrub_frame("api-ms-win-core-synch-l1-2-0.dll+0x1a2b", &m),
            "api-ms-win-core-synch-l1-2-0.dll+0x1a2b"
        );
        assert_eq!(
            scrub_frame("libwebrtc.dylib+0x4c4c", &m),
            "libwebrtc.dylib+0x4c4c"
        );
        // Only a module's name, only in a frame, and only a system-shaped one.
        assert_eq!(
            scrub_frame("7KQ2-M9XD-4TZP-81LD+0x10", &m),
            "<redacted>+0x10"
        );
        assert_eq!(
            scrub_frame("abc-123-def-456.dll in text", &m),
            "<redacted>.dll in text"
        );
        assert_eq!(
            scrub_frame("yapp_gpui::shell::Shell::select_channel", &m),
            "yapp_gpui::shell::Shell::select_channel"
        );
    }

    #[test]
    fn code_names_and_file_lines_stay() {
        let m = Machine::none();
        for kept in [
            "yapp_gpui::message_list::MessageList::scroll_to_bottom_of_the_list",
            "apps/desktop-gpui/src/message_list.rs:412:31",
            "core::panicking::panic_fmt",
            "<alloc::vec::Vec<T> as core::ops::Index<usize>>::index",
            "index out of bounds: the len is 3 but the index is 7",
        ] {
            assert_eq!(scrub_text(kept, &m), kept);
        }
    }

    #[test]
    fn hidden_characters_go_and_long_text_is_cut() {
        let m = Machine::none();
        assert_eq!(scrub_text("a\u{202E}b\u{0007}c", &m), "abc");
        assert_eq!(
            scrub_text("one\r\ntwo\tthree\u{1b}[2J\u{9b}", &m),
            "one two three[2J",
            "one line, no controls"
        );
        let long = "word ".repeat(100);
        let cut = scrub_text(&long, &m);
        assert_eq!(cut.chars().count(), MAX_CHARS);
        assert!(cut.ends_with('…'));
    }
}
