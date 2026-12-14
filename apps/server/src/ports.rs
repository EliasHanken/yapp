//! What every port shares. A port is a small interface we own in front of something we
//! may swap (docs/architecture.md, "Ports and adapters"): [`crate::media`] and
//! [`crate::gifs`] so far.

use std::future::Future;
use std::pin::Pin;

/// A future an adapter returns; boxed so that adapters can sit behind `dyn`.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
