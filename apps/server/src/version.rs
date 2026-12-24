//! The server's release as it tells signed-in clients in `ready` (Settings › About and
//! updates, bug reports). Never on an unauthenticated endpoint, so scanners can't read it.

/// `0.0.1`, or `0.0.1 (abc1234)` for a release build that named its commit.
pub fn text() -> String {
    yapp_domain::release_label(env!("CARGO_PKG_VERSION"), option_env!("YAPP_BUILD_COMMIT"))
}
