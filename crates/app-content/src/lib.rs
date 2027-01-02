//! What bots may show in YAPP: the blocks ([`WidgetNode`]) of widgets, cards and panels,
//! checked the same way by the server and `yapp-cli`. `yapp-bot` and our examples are Apache
//! or MIT, and this isn't, so they can't use it.
//!
//! Two layers:
//!
//! - [`tree`], the core, checks typed blocks against the limits of where they stand: how
//!   many, how deep, how long, and nothing hidden. Widgets and cards use only this, and
//!   ignore fields they don't know (ADR-0016 section 8).
//! - [`page`], a front for panels, reads the raw JSON first (docs/plans/2026-12-23-app-panels.md,
//!   section 3). It names every unknown field and wrong type with what to do instead, mends
//!   words rather than refusing them, and then asks the core.
//!
//! [`blocks`] is the one table of what each block may hold. The [`guide`] for people's own AIs
//! and the JSON [`schema`] of a page are made from it. What a panel's program may take is in
//! [`program`].
//!
//! [`WidgetNode`]: yapp_protocol::widgets::WidgetNode

pub mod blocks;
pub mod bot_guide;
pub mod chart;
pub mod game_guide;
pub mod guide;
pub mod page;
pub mod program;
pub mod runs;
pub mod schema;
pub mod stand_in;
pub mod text;
pub mod tree;
