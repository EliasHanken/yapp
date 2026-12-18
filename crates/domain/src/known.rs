//! The compatibility rule (ADR-0007): an enum a client reads from the server has an
//! `Unknown` catch-all (`#[serde(other)]`), so a value a newer server adds decodes
//! instead of failing the whole response. The server stays strict: it refuses an
//! unknown value in a request (`yapp_protocol::strict`), and never stores one.

/// An enum with an `Unknown` catch-all for values a newer peer sends.
pub trait Known {
    /// False for the catch-all: a value this build doesn't know.
    fn is_known(&self) -> bool;
}

/// Implement [`Known`] for enums whose catch-all is `Unknown`.
macro_rules! known_unless_unknown {
    ($($t:ty),+ $(,)?) => {
        $(impl $crate::Known for $t {
            fn is_known(&self) -> bool {
                !matches!(self, <$t>::Unknown)
            }
        })+
    };
}

pub(crate) use known_unless_unknown;
