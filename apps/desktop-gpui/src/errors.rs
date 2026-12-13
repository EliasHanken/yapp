//! What to tell people when a client call fails: advice, not internals.

use yapp_client_core::ClientError;

/// A sentence for `e`. `server` names the server in "can't reach" messages.
pub fn user_message(e: &ClientError, server: &str) -> String {
    match e {
        ClientError::InvalidCredentials => "Wrong username or password.".into(),
        ClientError::WrongPassword => "The current password is wrong.".into(),
        ClientError::RateLimited { retry_after_s } => {
            format!("Too many attempts. Try again in {retry_after_s} s.")
        }
        ClientError::Network(_) => format!("Can't reach {server}. Is the server running?"),
        ClientError::UnsupportedOrigin(why) => format!("This server can't be used yet: {why}"),
        ClientError::InvalidInvite => {
            "This invite can't be used. It may be used up, revoked or expired.".into()
        }
        ClientError::UsernameTaken => "That username is taken.".into(),
        ClientError::InvalidPassword(why) | ClientError::InvalidAccount(why) => sentence(why),
        ClientError::Forbidden => "You don't have permission to do that.".into(),
        ClientError::NameTaken => "A channel with that name already exists.".into(),
        ClientError::NotFound => "That's gone, or you're no longer a member.".into(),
        ClientError::InvalidName(why) | ClientError::Refused(why) => sentence(why),
        ClientError::ServerOutdated => {
            "The server doesn't support this yet. Is it running the latest version?".into()
        }
        other => sentence(&other.to_string()),
    }
}

/// Capitalized, with a full stop.
pub fn sentence(s: &str) -> String {
    let mut chars = s.trim().trim_end_matches('.').chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).chain(['.']).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_read_as_advice_not_internals() {
        let s = "http://127.0.0.1:7171";
        let cases = [
            (
                ClientError::InvalidCredentials,
                "Wrong username or password.",
            ),
            (
                ClientError::RateLimited { retry_after_s: 30 },
                "Too many attempts. Try again in 30 s.",
            ),
            (
                ClientError::Network("error sending request".into()),
                "Can't reach http://127.0.0.1:7171. Is the server running?",
            ),
            (ClientError::WrongPassword, "The current password is wrong."),
            (ClientError::UsernameTaken, "That username is taken."),
            (
                ClientError::InvalidAccount("username must be 2 to 32 characters".into()),
                "Username must be 2 to 32 characters.",
            ),
        ];
        for (e, want) in cases {
            assert_eq!(user_message(&e, s), want);
        }
    }
}
