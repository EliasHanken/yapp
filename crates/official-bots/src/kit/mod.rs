//! What the official bots share.
//!
//! - [`server`]: what a bot asks of the server, so its rules can be tested without one.
//! - [`rate`]: counting what was done lately.
//! - [`plain`]: people's own words, made safe to repeat.
//! - `fake`: a server in memory, for tests.

#[cfg(test)]
pub mod fake;
pub mod plain;
pub mod rate;
pub mod server;
