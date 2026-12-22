//! The composer's model (#165 step a): its state, and one action engine behind every
//! list it shows. Sources ([`ActionSource`]) offer [`Action`]s for what's being typed;
//! the [`Registry`] ranks and groups them; [`ListNav`] is the keyboard model each list
//! shares (#142); [`ArgForm`] is a command's arguments as a form (step c). Pure: the desktop app's views only draw what these say.
//!
//! An AI source plugs in later as one more [`ActionSource`], with no change to the
//! lists that show it (AI needs its own decision record first).

mod action;
mod answer;
mod args;
mod context;
mod list;
mod model;
mod palette;
mod preview;
mod rank;
mod recents;
mod registry;
mod scope;
mod session;
mod source;
pub mod sources;
mod suggesting;

pub use action::{Action, ActionKey, Effect, Section, Symbol, Visual};
pub use answer::Answer;
pub use args::{ArgForm, ArgKind, ArgSpec, ArgValue, Field, FormSpec};
pub use context::{ActionContext, Chip, ChipMessage, SeenPresence};
pub use list::{ListKey, ListNav, ListOutcome, Start};
pub use model::{Attached, Attachment, Composer, Draft, Drafts, Picked};
pub use palette::{Palette, PaletteOutcome, context_label};
pub use preview::{Hint, Preview};
pub use rank::{MatchKind, best_match, match_kind, typed_prefix};
pub use recents::Recents;
pub use registry::{Group, Registry, Suggestions};
pub use scope::Scope;
pub use session::Session;
pub use source::{ActionSource, Query, Trigger};
pub use suggesting::{Empty, Suggesting};
