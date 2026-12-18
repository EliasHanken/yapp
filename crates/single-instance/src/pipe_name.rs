//! The Windows pipe's name: random, and read back from the folder only in that exact
//! shape, so a name planted in the file can't lead a start to a pipe on another
//! computer (`\\server\pipe\...`) or to any other program's pipe.

const PREFIX: &str = r"\\.\pipe\yapp-";

/// A new name: the prefix, then 128 random bits as 32 lowercase hex digits.
#[cfg(windows)]
pub(crate) fn new() -> String {
    format!("{PREFIX}{}", uuid::Uuid::new_v4().simple())
}

/// Whether `name` has exactly the shape [`new`] gives.
pub(crate) fn is_ours(name: &str) -> bool {
    name.strip_prefix(PREFIX).is_some_and(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn only_a_local_pipe_of_ours_is_used() {
        assert!(is_ours(&format!("{PREFIX}{ID}")));
        for name in [
            format!(r"\\server\pipe\yapp-{ID}"),
            format!(r"\\.\pipe\other-{ID}"),
            format!(r"\\.\pipe\yapp-{}", ID.to_uppercase()),
            format!(r"\\.\pipe\yapp-{ID}0"),
            format!(r"\\.\pipe\yapp-{}", &ID[1..]),
            format!(r"\\.\pipe\yapp-{ID}\n"),
            format!(r"\\.\pipe\yapp-{}\..\x", &ID[..26]),
            format!(r"\\?\pipe\yapp-{ID}"),
            format!("\\\\.\\pipe\\yapp-{ID}\n"),
            String::new(),
        ] {
            assert!(!is_ours(&name), "{name}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_new_name_is_ours_and_new() {
        let (a, b) = (new(), new());
        assert!(is_ours(&a), "{a}");
        assert_ne!(a, b);
    }
}
