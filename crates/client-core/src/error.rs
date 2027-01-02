/// What an upload is for, which decides its size limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadKind {
    /// A file sent with a message: the server's limit, said on connecting.
    File,
    /// An image added as a sticker: [`yapp_domain::MAX_STICKER_BYTES`].
    Sticker,
    /// A voice message: [`yapp_protocol::voice_messages::MAX_BYTES`], or the server's
    /// limit on files if that's less.
    VoiceMessage,
}

/// "files can be up to 25 MB"; without a known limit, that it was too large.
fn too_large(what: UploadKind, max_bytes: Option<u64>) -> String {
    let things = match what {
        UploadKind::File => "files",
        UploadKind::Sticker => "stickers",
        UploadKind::VoiceMessage => "voice messages",
    };
    match max_bytes {
        Some(max) => format!("{things} can be up to {}", size_text(max)),
        None => match what {
            UploadKind::File => "that file is larger than the server accepts".to_owned(),
            UploadKind::Sticker => "that image is larger than a sticker may be".to_owned(),
            UploadKind::VoiceMessage => {
                "that recording is larger than the server accepts".to_owned()
            }
        },
    }
}

/// A size for people, in powers of 1024: "512 B", "512 KB", "25 MB", "1.6 MB". Whole
/// numbers drop the decimal, so a limit reads as it was set.
pub fn size_text(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    for unit in ["KB", "MB", "GB"] {
        if value < 1024.0 {
            let rounded = format!("{value:.1}");
            let number = rounded.strip_suffix(".0").unwrap_or(&rounded);
            return format!("{number} {unit}");
        }
        value /= 1024.0;
    }
    format!("{value:.1} TB")
}

/// Only where `address` is: scheme, host and port.
fn bare(address: &url::Url) -> String {
    address.origin().ascii_serialization()
}

/// Errors from the client core.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("local cache error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("the client has shut down")]
    Closed,
    /// What a server left here can't be deleted while a client is open on it.
    #[error("YAPP is open there; close it first")]
    OpenThere,
    /// Signing out couldn't delete everything kept here, and why: the next start tries
    /// again.
    #[error("not everything on this computer could be deleted, the next start tries again: {0}")]
    NotAllDeleted(String),
    #[error("what the game saved couldn't be deleted, try again in a moment")]
    SavesNotDeleted,
    #[error("games are turned off for now. They come back by themselves")]
    GamesOff,
    #[error("unknown channel")]
    UnknownChannel,
    /// What's saved here was written by a newer YAPP, and is left as it is. An older app that
    /// updates itself while it says this is the new one once it's opened again.
    #[error(
        "a newer YAPP was used on this computer. Quit YAPP and open it again; if this stays, \
         download the newest version"
    )]
    IncompatibleCache { version: i64 },
    #[error("corrupt local data: {0}")]
    Corrupt(String),
    #[error("unsupported server address: {0}")]
    UnsupportedOrigin(String),
    #[error("TLS couldn't be set up: {0}")]
    Tls(String),
    #[error("wrong username or password")]
    InvalidCredentials,
    /// The password was right, and the account uses two-step sign-in: sign in again
    /// with the code from its authenticator app (`two_factor.v1`).
    #[error("this account uses two-step sign-in: enter the code from your authenticator app")]
    TwoFactorRequired,
    #[error("the current password is wrong")]
    WrongPassword,
    #[error("this invite can't be used: it is unknown, used up, revoked or expired")]
    InvalidInvite,
    /// The same for an unknown username, a wrong code and a used one.
    #[error("that username and recovery code don't work")]
    InvalidRecovery,
    /// New recovery codes waited too long to be confirmed, or newer ones replaced them;
    /// the account's earlier codes still work.
    #[error("those recovery codes weren't saved in time; make new ones")]
    RecoveryCodesExpired,
    /// What was given isn't an invite link or code at all, so it never reached the server.
    #[error("that isn't an invite link or code")]
    NotAnInvite,
    #[error("that username is taken")]
    UsernameTaken,
    #[error("{0}")]
    InvalidAccount(String),
    #[error("you are not allowed to do that")]
    Forbidden,
    #[error("that no longer exists, or you are no longer a member")]
    NotFound,
    #[error("a channel with that name already exists")]
    NameTaken,
    #[error("{0}")]
    InvalidName(String),
    #[error("the server doesn't support this; it may be older than this app")]
    ServerOutdated,
    #[error("{0}")]
    InvalidPassword(String),
    /// `limit` says which limit was reached, when the server said.
    #[error("too many attempts; retry in {retry_after_s} s")]
    RateLimited {
        retry_after_s: u64,
        limit: Option<yapp_protocol::http::RateLimitKind>,
    },
    #[error("invalid message: {0}")]
    InvalidMessage(String),
    #[error("{0}")]
    InvalidProfile(String),
    /// A file over a size limit. `max_bytes` is the limit, when it is known.
    #[error("{}", too_large(*.what, *.max_bytes))]
    FileTooLarge {
        what: UploadKind,
        max_bytes: Option<u64>,
    },
    /// A picture that's damaged, or that would take too much memory to show.
    #[error("the picture is damaged or too large to show")]
    NotShown,
    /// The pictures and videos `files` can carry hidden notes, and they can't be taken out:
    /// nothing was sent.
    #[error(
        "the hidden notes in {} can't be taken out, such as where it was taken",
        crate::hidden_notes::names_of(files)
    )]
    NotesStay {
        files: Vec<crate::hidden_notes::StuckFile>,
    },
    #[error("keychain error: {0}")]
    Keychain(String),
    #[error("{0}")]
    Network(String),
    /// Something that goes at once waited for messages written before it, still held
    /// or queued, and they didn't go in time; it wasn't sent, so the order holds.
    #[error("an earlier message is still on its way; try again in a moment")]
    EarlierStillSending,
    /// Something sent at once got no answer: it may be there or not. Sending it again is
    /// safe, since it keeps its key.
    #[error("the server didn't answer, so it may have been sent or not")]
    MaybeSent,
    /// The server understood the request and won't do it; the reason is for people.
    #[error("{0}")]
    Refused(String),
    /// The server's passkeys work at this address of its, and the app is connected to it
    /// by another one. The server said so: show it as text, and connect only when asked.
    #[error("passkeys here work at {}; sign in there to use them", bare(.0))]
    PasskeysElsewhere(url::Url),
    #[error("server error: {0}")]
    Server(String),
}

impl From<crate::api::ApiError> for ClientError {
    fn from(e: crate::api::ApiError) -> Self {
        use crate::api::ApiError;
        use yapp_protocol::http::ErrorCode;
        match e {
            ApiError::Transport(t) => ClientError::Network(t),
            ApiError::TryingOut => crate::trying_out::refusal(),
            ApiError::Status {
                code: ErrorCode::Forbidden,
                message,
                ..
            } => crate::channel_access::forbidden(&message),
            ApiError::Status {
                code: ErrorCode::NotFound,
                ..
            } => ClientError::NotFound,
            ApiError::Status {
                code: ErrorCode::NameTaken,
                ..
            } => ClientError::NameTaken,
            ApiError::Status {
                code:
                    ErrorCode::InvalidRequest
                    | ErrorCode::PollClosed
                    | ErrorCode::PollLocked
                    // The workspace's note says why (beta slice 5b).
                    | ErrorCode::Filtered,
                message,
                ..
            } => ClientError::Refused(message),
            // Its until is in UTC; the app says it in local time where it shows it.
            ApiError::Status {
                code: ErrorCode::TimedOut,
                ..
            } => ClientError::Refused("You're timed out here for now".into()),
            ApiError::Status {
                code: ErrorCode::VoiceMuted,
                ..
            } => ClientError::Refused("A moderator muted you here for now".into()),
            // Said as for a refused post (beta slice 6).
            ApiError::Status {
                code: code @ ErrorCode::RulesNotAccepted,
                message,
                ..
            } => ClientError::Refused(refusal_reason(code, &message)),
            // The server says what to do: read the rules again (beta slice 6), or look at the app
            // again.
            ApiError::Status {
                code: ErrorCode::Conflict | ErrorCode::ManifestChanged,
                message,
                ..
            } => ClientError::Refused(message),
            // An app switched off, paused or disabled: the server's words say which.
            ApiError::Status {
                code: ErrorCode::AppKilled | ErrorCode::AppPaused | ErrorCode::AppDisabled,
                message,
                ..
            } => ClientError::Refused(message),
            // Names who takes messages only from people they already talk to (DM safety).
            ApiError::Status {
                code: ErrorCode::DmClosed,
                message,
                ..
            } => ClientError::Refused(message),
            // Friends: in this app's words, so a refused name reads the same whatever
            // the server said (it may not say why, and mustn't seem to).
            ApiError::Status {
                code: ErrorCode::FriendRequestRefused,
                ..
            } => ClientError::Refused(crate::friends::REFUSED.into()),
            ApiError::Status {
                code: ErrorCode::AlreadyFriends,
                ..
            } => ClientError::Refused("You're friends already.".into()),
            ApiError::Status {
                code: ErrorCode::YouBlockedThem,
                ..
            } => ClientError::Refused("You've blocked them. Unblock them to send a request.".into()),
            ApiError::Status {
                code: ErrorCode::TooManyRequestsOut,
                ..
            } => ClientError::Refused(format!(
                "You have {} friend requests waiting. Cancel some first.",
                yapp_domain::MAX_OUTGOING_FRIEND_REQUESTS
            )),
            // Which of you is full matters, and only the server knows.
            ApiError::Status {
                code: ErrorCode::FriendsFull,
                message,
                ..
            } => ClientError::Refused(sentence(&message)),
            ApiError::Status {
                code: ErrorCode::InvalidInvite,
                ..
            } => ClientError::InvalidInvite,
            ApiError::Status {
                code: ErrorCode::TwoFactorRequired,
                ..
            } => ClientError::TwoFactorRequired,
            // The server's words are for older apps; these say what to do.
            ApiError::Status {
                code: ErrorCode::InvalidTwoFactor,
                ..
            } => ClientError::Refused(crate::two_factor::WRONG_CODE.into()),
            ApiError::Status {
                code: ErrorCode::InvalidRecovery,
                ..
            } => ClientError::InvalidRecovery,
            ApiError::Status {
                code: ErrorCode::RecoveryCodesExpired,
                ..
            } => ClientError::RecoveryCodesExpired,
            ApiError::Status {
                code: ErrorCode::PayloadTooLarge,
                ..
            } => ClientError::FileTooLarge {
                what: UploadKind::File,
                max_bytes: None,
            },
            // An endpoint the server lacks, or a method it doesn't take there (405 has no
            // JSON body): the server predates this client.
            ApiError::Status {
                code: ErrorCode::UnknownEndpoint,
                ..
            }
            | ApiError::Status { status: 405, .. } => ClientError::ServerOutdated,
            ApiError::Status {
                code: ErrorCode::RateLimited,
                retry_after_s,
                limit,
                ..
            } => ClientError::RateLimited {
                retry_after_s: retry_after_s.unwrap_or(60).min(MAX_RETRY_AFTER_S),
                limit,
            },
            other => ClientError::Server(other.to_string()),
        }
    }
}

/// `message` as a sentence: a capital first letter and a full stop.
pub(crate) fn sentence(message: &str) -> String {
    let message = message.trim();
    let mut chars = message.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out: String = first.to_uppercase().chain(chars).collect();
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

/// What signing in came back with: a code needed or a wrong code, as everywhere; any
/// other `401` is a wrong username or password.
pub(crate) fn login_error(e: crate::api::ApiError) -> ClientError {
    use yapp_protocol::http::ErrorCode;
    match e {
        crate::api::ApiError::Status {
            code: ErrorCode::TwoFactorRequired | ErrorCode::InvalidTwoFactor,
            ..
        } => e.into(),
        crate::api::ApiError::Status { status: 401, .. } => ClientError::InvalidCredentials,
        other => other.into(),
    }
}

/// The longest wait a server may ask for: a day. A larger `Retry-After` is a bug or
/// hostile, and must not overflow a clock.
pub const MAX_RETRY_AFTER_S: u64 = 24 * 60 * 60;

pub type Result<T, E = ClientError> = std::result::Result<T, E>;

/// Why the server refused a send for good, as the failed message says it: the server's
/// message is written for people, so it is shown without its wire code. Refused for
/// rules this app can show, it says what to do rather than the older-app hint.
pub(crate) fn refusal_reason(code: yapp_protocol::http::ErrorCode, message: &str) -> String {
    match code {
        yapp_protocol::http::ErrorCode::RulesNotAccepted => {
            "agree to this workspace's rules first, then retry".to_owned()
        }
        _ => message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ApiError;
    use yapp_protocol::http::{ErrorCode, RateLimitKind};

    fn limited(retry_after_s: Option<u64>, limit: Option<RateLimitKind>) -> ApiError {
        ApiError::Status {
            status: 429,
            code: ErrorCode::RateLimited,
            message: "rate limited".into(),
            retry_after_s,
            limit,
            user_id: None,
        }
    }

    fn status(status: u16, code: ErrorCode, message: &str) -> ApiError {
        ApiError::Status {
            status,
            code,
            message: message.into(),
            retry_after_s: None,
            limit: None,
            user_id: None,
        }
    }

    fn refusal(e: ApiError) -> String {
        match ClientError::from(e) {
            ClientError::Refused(why) => why,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn friends_refusals_are_said_calmly_and_a_refused_name_always_the_same_way() {
        let refused = [
            "couldn't send a request to that name: check the spelling",
            "no user named mira",
            "",
        ]
        .map(|m| refusal(status(404, ErrorCode::FriendRequestRefused, m)));
        assert!(refused.iter().all(|r| r == crate::friends::REFUSED));
        assert!(!refused[1].contains("mira"), "never the name typed");
        assert_eq!(
            refusal(status(409, ErrorCode::AlreadyFriends, "x")),
            "You're friends already."
        );
        assert_eq!(
            refusal(status(409, ErrorCode::TooManyRequestsOut, "x")),
            "You have 100 friend requests waiting. Cancel some first."
        );
        assert_eq!(
            refusal(status(
                409,
                ErrorCode::FriendsFull,
                "they have as many friends as anyone may"
            )),
            "They have as many friends as anyone may."
        );
    }

    #[test]
    fn what_only_some_roles_may_do_is_said_and_any_other_refusal_isnt() {
        let refused = |said| ClientError::from(status(403, ErrorCode::Forbidden, said));
        let ClientError::Refused(why) = refused("only some roles may post here") else {
            panic!("not said")
        };
        assert_eq!(why, "Only some roles may post here.");
        assert!(matches!(refused("forbidden"), ClientError::Forbidden));
        assert!(matches!(refused("ask Mira"), ClientError::Forbidden));
    }

    fn unauthorized(code: ErrorCode) -> ApiError {
        ApiError::Status {
            status: 401,
            code,
            message: "from the server".into(),
            retry_after_s: None,
            limit: None,
            user_id: None,
        }
    }

    #[test]
    fn signing_in_tells_a_code_needed_and_a_wrong_code_from_a_wrong_password() {
        assert!(matches!(
            login_error(unauthorized(ErrorCode::TwoFactorRequired)),
            ClientError::TwoFactorRequired
        ));
        let wrong = login_error(unauthorized(ErrorCode::InvalidTwoFactor));
        assert!(
            matches!(&wrong, ClientError::Refused(m) if m == crate::two_factor::WRONG_CODE),
            "{wrong:?}"
        );
        assert_eq!(
            wrong.to_string(),
            "That code didn't work. Codes change every 30 seconds; try the current one."
        );
        assert!(matches!(
            login_error(unauthorized(ErrorCode::Unauthorized)),
            ClientError::InvalidCredentials
        ));
    }

    #[test]
    fn a_wrong_code_turning_it_on_or_off_says_so_in_words() {
        let e = ClientError::from(ApiError::Status {
            status: 400,
            code: ErrorCode::InvalidTwoFactor,
            message: "invalid_two_factor".into(),
            retry_after_s: None,
            limit: None,
            user_id: None,
        });
        assert!(matches!(e, ClientError::Refused(m) if m == crate::two_factor::WRONG_CODE));
    }

    #[test]
    fn a_rate_limit_says_which_limit_and_how_long() {
        let e = ClientError::from(limited(Some(231), Some(RateLimitKind::Calls)));
        assert!(matches!(
            e,
            ClientError::RateLimited {
                retry_after_s: 231,
                limit: Some(RateLimitKind::Calls)
            }
        ));
    }

    #[test]
    fn a_servers_wait_is_held_to_a_day() {
        let e = ClientError::from(limited(Some(u64::MAX), None));
        assert!(matches!(
            e,
            ClientError::RateLimited {
                retry_after_s: 86_400,
                ..
            }
        ));
    }

    #[test]
    fn a_rate_limit_without_details_waits_a_minute_for_something_unnamed() {
        let e = ClientError::from(limited(None, None));
        assert!(matches!(
            e,
            ClientError::RateLimited {
                retry_after_s: 60,
                limit: None
            }
        ));
    }

    #[test]
    fn sizes_read_as_set_with_a_decimal_only_when_needed() {
        assert_eq!(size_text(512), "512 B");
        assert_eq!(size_text(512 * 1024), "512 KB");
        assert_eq!(size_text(25 * 1024 * 1024), "25 MB");
        assert_eq!(size_text(1_600 * 1024), "1.6 MB");
        assert_eq!(size_text(30 * 1024 * 1024 + 1), "30 MB");
    }

    #[test]
    fn a_too_large_file_says_the_limit_when_known() {
        let file = |max_bytes| ClientError::FileTooLarge {
            what: UploadKind::File,
            max_bytes,
        };
        assert_eq!(
            file(Some(25 * 1024 * 1024)).to_string(),
            "files can be up to 25 MB"
        );
        assert_eq!(
            file(None).to_string(),
            "that file is larger than the server accepts"
        );
        let sticker = ClientError::FileTooLarge {
            what: UploadKind::Sticker,
            max_bytes: Some(512 * 1024),
        };
        assert_eq!(sticker.to_string(), "stickers can be up to 512 KB");
    }

    /// It's over until they're unmuted: said as it is, and nothing offers to try again
    /// ([`crate::voice`] takes a refusal so).
    #[test]
    fn unmuting_while_a_moderator_muted_you_is_refused_not_failed() {
        let muted = status(
            403,
            ErrorCode::VoiceMuted,
            "a moderator muted you here until",
        );
        assert_eq!(refusal(muted), "A moderator muted you here for now");
    }

    #[test]
    fn a_refused_send_says_why_in_words_not_codes() {
        // The server's note is for people: no wire code before it.
        assert_eq!(
            refusal_reason(ErrorCode::Filtered, "Keep it kind"),
            "Keep it kind"
        );
        // An app that shows welcome pages says what to do, not the older-app hint.
        let rules = refusal_reason(
            ErrorCode::RulesNotAccepted,
            "read and agree to this workspace's rules first (update YAPP if you can't see them)",
        );
        assert_eq!(rules, "agree to this workspace's rules first, then retry");
        assert!(!rules.contains("rules_not_accepted"));
        // The same for anything else they hold back, such as unmuting in a call.
        let refused = refusal(status(
            403,
            ErrorCode::RulesNotAccepted,
            "read and agree to this workspace's rules first (update YAPP if you can't see them)",
        ));
        assert_eq!(refused, rules);
    }
}
