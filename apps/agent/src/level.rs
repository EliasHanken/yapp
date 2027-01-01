//! How much an agent may do on its computer. The word is ours and holds for every AI tool: what it
//! comes to for one is in that tool's settings ([`crate::settings`]). Nothing makes an agent a
//! [`Level::Builder`] yet.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Its folder alone and no internet, and it asks before most commands. For an agent that others
    /// may ask, and what each was before there were levels.
    #[default]
    Careful,
    /// It works freely in its folder, and asks before anything outside it. Only its owner orders it.
    Builder,
}
