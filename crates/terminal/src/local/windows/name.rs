//! The pipe's name: random, and read back from the folder only in that exact shape, so a
//! name planted there leads neither to another computer (`\\server\pipe\…`) nor to another
//! program's pipe.

const PREFIX: &str = r"\\.\pipe\yapp-terminal-";

/// A new name: the prefix, then 128 random bits as 32 lowercase hex digits.
pub fn new() -> String {
    format!("{PREFIX}{}", uuid::Uuid::new_v4().simple())
}

/// Whether `name` has exactly the shape [`new`] gives.
pub fn is_ours(name: &str) -> bool {
    let digit = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    name.strip_prefix(PREFIX)
        .is_some_and(|id| id.len() == 32 && id.bytes().all(digit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_pipe_of_ours_on_this_computer_counts() {
        let name = new();
        assert!(is_ours(&name), "{name}");
        assert_ne!(name, new());
        let id = &name[PREFIX.len()..];
        for other in [
            format!(r"\\server\pipe\yapp-terminal-{id}"),
            format!(r"\\?\pipe\yapp-terminal-{id}"),
            format!(r"\\.\pipe\yapp-{id}"),
            format!("{name}0"),
            format!("{name}\n"),
            format!(r"{PREFIX}..\{}", &id[3..]),
            name[..name.len() - 1].to_owned(),
            format!("{PREFIX}{}", "A".repeat(32)),
        ] {
            assert!(!is_ours(&other), "{other}");
        }
    }
}
