//! Calls of two straight between their computers, for dev builds only, to try them while
//! they're switched off in the app we ship (`version::SERVER_ONLY_FEATURES`): with
//! `YAPP_TEST_DIRECT=on` this app tells a server that it speaks them. Both people need it, and
//! each learns the other's network addresses. Release builds don't read it.

use yapp_protocol::version::{CALLS_DIRECT, app_features};

/// The variable that switches them on.
pub(crate) const VAR: &str = "YAPP_TEST_DIRECT";

/// Whether `value` (of [`VAR`]) asks for them.
pub(crate) fn asked(value: Option<&str>) -> Result<bool, String> {
    match value.map(str::trim) {
        None | Some("" | "off") => Ok(false),
        Some("on") => Ok(true),
        Some(other) => Err(format!("{VAR}={other:?}: use on (or leave it unset)")),
    }
}

/// What the app says it speaks: the usual, and with `direct` these calls too.
pub(crate) fn features(direct: bool) -> Vec<&'static str> {
    let mut features = app_features();
    if direct && !features.contains(&CALLS_DIRECT) {
        features.push(CALLS_DIRECT);
    }
    features
}
