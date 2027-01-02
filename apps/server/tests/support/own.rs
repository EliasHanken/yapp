//! A file's own [`Ctx`], for one that adds methods to it: a thin shell around the one that all
//! files share ([`crate::shared`]), so that two files may have a method of the same name.
//! Everything else here is the shared one.
#![allow(dead_code, unused_imports)]

use std::ops::{Deref, DerefMut};

use sqlx::PgPool;
use yapp_server::app::Config;

use crate::shared::support;
pub use crate::shared::support::*;

pub struct Ctx(pub support::Ctx);

impl Ctx {
    pub async fn new(pool: PgPool) -> Ctx {
        Ctx(support::Ctx::new(pool).await)
    }

    /// [`Self::new`], on a server that has docs.
    pub async fn with_docs(pool: PgPool) -> Ctx {
        Ctx(support::Ctx::with_docs(pool).await)
    }

    pub async fn with_config(pool: PgPool, config: Config) -> Ctx {
        Ctx(support::Ctx::with_config(pool, config).await)
    }

    pub async fn on_pool(pool: PgPool, config: Config) -> Ctx {
        Ctx(support::Ctx::on_pool(pool, config).await)
    }

    pub async fn restarted_as(self, config: Config) -> Ctx {
        Ctx(self.0.restarted_as(config).await)
    }
}

impl Deref for Ctx {
    type Target = support::Ctx;
    fn deref(&self) -> &support::Ctx {
        &self.0
    }
}

impl DerefMut for Ctx {
    fn deref_mut(&mut self) -> &mut support::Ctx {
        &mut self.0
    }
}
