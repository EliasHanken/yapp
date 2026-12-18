//! Your account's data and its end (beta slice 7, docs/plans/2026-12-18-beta-slice7.md).

use anyhow::Context as _;

use crate::auth;
use crate::error::AppError;

pub mod deletion;
pub mod export;

/// Does `password` match the stored hash `phc`? Checked off the async threads (Argon2
/// is slow on purpose). Callers limit guesses ([`crate::http::password_change_key`]).
pub(crate) async fn password_matches(password: &str, phc: String) -> Result<bool, AppError> {
    let password = password.to_owned();
    Ok(
        tokio::task::spawn_blocking(move || auth::verify_password(&password, &phc))
            .await
            .context("password verification task")?,
    )
}
