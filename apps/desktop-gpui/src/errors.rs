//! What to tell people when a client call fails: advice, not internals.

use std::time::Duration;

use yapp_client_core::{ClientError, names_of};
use yapp_protocol::http::RateLimitKind;

/// A sentence for `e`. `server` names the server in "can't reach" messages.
pub fn user_message(e: &ClientError, server: &str) -> String {
    match e {
        ClientError::InvalidCredentials => "Wrong username or password.".into(),
        ClientError::WrongPassword => "The current password is wrong.".into(),
        ClientError::TwoFactorRequired => {
            "Enter the 6-digit code from your authenticator app.".into()
        }
        ClientError::RateLimited {
            retry_after_s,
            limit,
        } => format!(
            "{}. Try again in {}.",
            what_is_limited(*limit),
            wait_clock(Duration::from_secs(*retry_after_s))
        ),
        ClientError::Network(why) if why.contains("certificate") => format!(
            "Couldn't verify the certificate of {server}, so YAPP didn't connect. If you run \
             this server, check its certificate is valid for this address."
        ),
        ClientError::Network(_) => format!("Can't reach {server}. Is the server running?"),
        ClientError::UnsupportedOrigin(why) => {
            sentence(&format!("This server address can't be used: {why}"))
        }
        ClientError::InvalidInvite => {
            "This invite can't be used. It may be used up, revoked or expired.".into()
        }
        ClientError::InvalidRecovery => "That username and recovery code don't work. Check \
                                         both; each code works only once."
            .into(),
        ClientError::NotAnInvite => "That doesn't look like an invite link. Paste the whole \
                                     link, or the code starting with yapp_i_."
            .into(),
        ClientError::UsernameTaken => "That username is taken.".into(),
        ClientError::InvalidPassword(why) | ClientError::InvalidAccount(why) => sentence(why),
        ClientError::Forbidden => "You don't have permission to do that.".into(),
        ClientError::NameTaken => "A channel with that name already exists.".into(),
        ClientError::NotFound => "That's gone, or you're no longer a member.".into(),
        ClientError::InvalidName(why) | ClientError::Refused(why) => sentence(why),
        ClientError::NotesStay { files } => format!(
            "YAPP couldn't take the hidden notes, such as where it was taken, out of {}, so it \
             wasn't sent. Save it as a new JPEG, PNG or MP4 and try that.",
            names_of(files)
        ),
        ClientError::ServerOutdated => {
            "The server doesn't support this yet. Is it running the latest version?".into()
        }
        ClientError::PasskeysElsewhere(at) => format!(
            "Passkeys here work at {}. Sign in there to use them.",
            crate::root::host_of(at)
        ),
        other => sentence(&other.to_string()),
    }
}

/// What a limit holds back, in plain words, without a full stop.
pub fn what_is_limited(limit: Option<RateLimitKind>) -> &'static str {
    match limit {
        Some(RateLimitKind::Messages) => "You're sending messages too fast",
        Some(RateLimitKind::Uploads) => "Too many uploads",
        Some(RateLimitKind::Gifs) => "Too many GIF searches",
        Some(RateLimitKind::NewConversations) => "Too many new conversations",
        Some(RateLimitKind::Calls) => "Too many calls started",
        Some(RateLimitKind::Reactions) => "Too many reactions",
        Some(RateLimitKind::Votes) => "You're voting too fast",
        Some(RateLimitKind::ForumPosts) => "Too many new posts",
        Some(RateLimitKind::Reports) => "Too many reports for now. Try again later",
        Some(RateLimitKind::Export) => "One export a day",
        Some(RateLimitKind::Search) => "Too many searches",
        Some(RateLimitKind::Presence) => "Too many status changes",
        Some(RateLimitKind::Voice) => "Too many mute and share changes",
        Some(RateLimitKind::VoicePings) => "Too many delay reports",
        Some(RateLimitKind::CallSignals) => "Too many tries to connect the call directly",
        Some(RateLimitKind::Interactions) => "You're using apps too fast",
        Some(RateLimitKind::SlowMode) => "This channel is in slow mode",
        Some(RateLimitKind::CrashReports) => "Too many crash reports for now",
        Some(RateLimitKind::CallAnswers) => "Too many answers about calls for now",
        Some(RateLimitKind::Webhooks) => "Too many webhook posts",
        Some(RateLimitKind::Apps) => "Too many app changes for now",
        Some(RateLimitKind::FriendRequests) => "Too many friend requests for now",
        Some(RateLimitKind::VoiceHost) => "Too many moves, disconnects and mutes",
        Some(RateLimitKind::Rooms) => "Too many rooms made or renamed for now",
        Some(RateLimitKind::Waves) => "You waved at them already",
        Some(RateLimitKind::Sounds) => "Too many sounds in this call for now",
        Some(RateLimitKind::Roles) => "Too many changes to roles for now",
        Some(RateLimitKind::Asides) => "Too much side talk for now",
        Some(RateLimitKind::Games) => "You're switching games too fast",
        Some(RateLimitKind::Rings) => "It's too soon to ring them again",
        Some(RateLimitKind::CallReactions) => "Too many reactions in this call for now",
        Some(RateLimitKind::ServerBusy) => "The server is busy",
        Some(RateLimitKind::Unknown) | None => "Too many attempts",
    }
}

/// A wait as minutes and seconds ("3:51", "0:09"), rounded up so it never shows 0:00
/// while there's still time to wait.
pub fn wait_clock(wait: Duration) -> String {
    let secs = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Capitalized, with a full stop, unless it ends in a question.
pub fn sentence(s: &str) -> String {
    let mut chars = s.trim().trim_end_matches('.').chars();
    match chars.next() {
        Some(first) => {
            let stop = (!s.trim_end().ends_with('?')).then_some('.');
            first.to_uppercase().chain(chars).chain(stop).collect()
        }
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sentence_ends_once() {
        assert_eq!(sentence("it's over"), "It's over.");
        assert_eq!(sentence("It's over."), "It's over.");
        assert_eq!(sentence("is it running?"), "Is it running?");
    }

    #[test]
    fn failures_read_as_advice_not_internals() {
        let s = "http://127.0.0.1:7171";
        let cases = [
            (
                ClientError::InvalidCredentials,
                "Wrong username or password.",
            ),
            (
                ClientError::RateLimited {
                    retry_after_s: 30,
                    limit: None,
                },
                "Too many attempts. Try again in 0:30.",
            ),
            (
                ClientError::RateLimited {
                    retry_after_s: 5,
                    limit: Some(RateLimitKind::ServerBusy),
                },
                "The server is busy. Try again in 0:05.",
            ),
            (
                ClientError::RateLimited {
                    retry_after_s: 231,
                    limit: Some(RateLimitKind::Calls),
                },
                "Too many calls started. Try again in 3:51.",
            ),
            (
                ClientError::Network("error sending request".into()),
                "Can't reach http://127.0.0.1:7171. Is the server running?",
            ),
            (
                ClientError::Network(
                    "error sending request: invalid peer certificate: UnknownIssuer".into(),
                ),
                "Couldn't verify the certificate of http://127.0.0.1:7171, so YAPP didn't \
                 connect. If you run this server, check its certificate is valid for this \
                 address.",
            ),
            (
                ClientError::PasskeysElsewhere("https://chat.example.org".parse().unwrap()),
                "Passkeys here work at chat.example.org. Sign in there to use them.",
            ),
            (
                ClientError::UnsupportedOrigin("a server address starts with https://".into()),
                "This server address can't be used: a server address starts with https://.",
            ),
            (ClientError::WrongPassword, "The current password is wrong."),
            (ClientError::UsernameTaken, "That username is taken."),
            (
                ClientError::InvalidInvite,
                "This invite can't be used. It may be used up, revoked or expired.",
            ),
            (
                ClientError::InvalidRecovery,
                "That username and recovery code don't work. Check both; each code works only \
                 once.",
            ),
            (
                ClientError::NotAnInvite,
                "That doesn't look like an invite link. Paste the whole link, or the code \
                 starting with yapp_i_.",
            ),
            (
                ClientError::InvalidAccount("username must be 2 to 32 characters".into()),
                "Username must be 2 to 32 characters.",
            ),
        ];
        for (e, want) in cases {
            assert_eq!(user_message(&e, s), want);
        }
    }

    #[test]
    fn each_limit_says_what_was_limited() {
        use RateLimitKind::*;
        let cases = [
            (Some(Messages), "You're sending messages too fast"),
            (Some(Uploads), "Too many uploads"),
            (Some(Gifs), "Too many GIF searches"),
            (Some(NewConversations), "Too many new conversations"),
            (Some(Calls), "Too many calls started"),
            (Some(Reactions), "Too many reactions"),
            (Some(Search), "Too many searches"),
            (Some(Presence), "Too many status changes"),
            (Some(Voice), "Too many mute and share changes"),
            (Some(Unknown), "Too many attempts"),
            (None, "Too many attempts"),
        ];
        for (limit, want) in cases {
            assert_eq!(what_is_limited(limit), want, "{limit:?}");
        }
    }

    #[test]
    fn a_wait_reads_as_minutes_and_seconds_rounded_up() {
        let cases = [
            (Duration::from_secs(231), "3:51"),
            (Duration::from_secs(9), "0:09"),
            (Duration::from_millis(8_200), "0:09"),
            (Duration::from_millis(1), "0:01"),
            (Duration::ZERO, "0:00"),
            (Duration::from_secs(3600), "60:00"),
        ];
        for (wait, want) in cases {
            assert_eq!(wait_clock(wait), want, "{wait:?}");
        }
    }
}
