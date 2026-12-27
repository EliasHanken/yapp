//! The order of requests that can pass each other on the way.

use std::convert::Infallible;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;

use crate::app::AppState;
use crate::error::AppError;

/// A request's turn ([`crate::hub::Hub::request_turn`]). A handler takes it first: signing in
/// is read from the database too, and requests could pass each other there.
pub struct Turn(pub u64);

impl FromRequestParts<AppState> for Turn {
    type Rejection = Infallible;

    async fn from_request_parts(_: &mut Parts, state: &AppState) -> Result<Self, Infallible> {
        Ok(Turn(state.hub.request_turn()))
    }
}

/// To a request that crossed a later one: what that said stands.
pub const OVERTAKEN: AppError = AppError::Conflict("you asked for something else since");
