//! `yapp-agent`: a person's own Claude Code, joined to YAPP as their agent
//! (docs/plans/2026-12-29-agents-console.md, ADR-0022). The person opens it themselves and
//! signs in with their own plan. We write the settings it's started with, and look at each of
//! its steps.
//!
//! What's here: [`setup`], what a [`start`] does each time, and the [`guard`] behind the tool
//! that Claude Code's hook calls ([`mcp`]). Nothing comes from YAPP or goes there yet.
//!
//! **What holds is Claude Code's own sandbox and settings.** The guard proves only itself.

pub mod claude;
pub mod config;
pub mod folder;
pub mod guard;
pub mod list;
pub mod mcp;
pub mod own;
pub mod settings;
pub mod setup;
pub mod start;
