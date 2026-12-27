//! Where you want the chat of your call beside its pictures, kept on this device: the
//! others see nothing of it.

/// Where the chat of your call goes, if there's room for it there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatPlace {
    /// Under the call.
    Below,
    /// Beside it.
    Beside,
    /// Nowhere: only the call.
    Away,
}

impl ChatPlace {
    pub const ALL: [ChatPlace; 3] = [ChatPlace::Below, ChatPlace::Beside, ChatPlace::Away];

    /// As it's kept.
    pub(crate) fn stored(self) -> &'static str {
        match self {
            ChatPlace::Below => "below",
            ChatPlace::Beside => "beside",
            ChatPlace::Away => "away",
        }
    }
}
