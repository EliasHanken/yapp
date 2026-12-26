//! Which Windows can give the sound of one program, or of all but one.

/// Windows 10 version 2004, the first with process loopback.
const FIRST: u32 = 19_041;
/// The first Microsoft promises it for. Windows 11 begins at 22000.
const PROMISED: u32 = 20_348;

/// Whether `build` may have it. One that doesn't say which it is may not.
pub(super) fn may_have_it(build: Option<u32>) -> bool {
    build.is_some_and(|build| build >= FIRST)
}

/// What to tell the person when `build` didn't start it, for `why`.
pub(super) fn why_not(build: Option<u32>, why: &str) -> String {
    match build.is_some_and(|build| build >= PROMISED) {
        true => format!("Windows didn't give it ({why})"),
        false => format!("this Windows 10 didn't give it, Windows 11 can ({why})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_before_10_version_2004_cant_and_later_ones_may() {
        assert!(!may_have_it(None));
        assert!(!may_have_it(Some(18_363)), "10 version 1909");
        assert!(may_have_it(Some(19_045)), "10 version 22H2");
        assert!(may_have_it(Some(26_100)), "11 version 24H2");
    }

    #[test]
    fn a_windows_10_that_doesnt_start_it_says_which_one_can() {
        let old = why_not(Some(19_045), "no such interface");
        assert!(old.contains("Windows 11 can"), "{old}");
        assert!(old.contains("no such interface"), "{old}");
        let new = why_not(Some(26_100), "access denied");
        assert_eq!(new, "Windows didn't give it (access denied)");
    }
}
