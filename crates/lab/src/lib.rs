//! The test lab's community (scripts/lab.sh, docs/testing-on-screen.md): ten made-up
//! people, their channels and two weeks of talk, the same every time.
//!
//! - [`story`]: what they said, read from `story.toml` and checked.
//! - [`seed`]: does it all again through the public API, as the people themselves, so
//!   seeding tests the API too.
//! - [`backdate`]: the one thing the API rightly can't do, saying that it happened two
//!   weeks ago.
//! - [`bots`]: YAPP's own bots, added the way an owner adds them.
//! - [`panels`]: made-up panels for the sandbox, to look at them in the app.

pub mod api;
pub mod backdate;
pub mod bots;
pub mod panels;
pub mod seed;
pub mod story;
