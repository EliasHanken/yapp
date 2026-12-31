//! What's said of asking a bot aloud, as plain sentences: the same words on screen and for a
//! screen reader.

use yapp_client_core::ask::{AskStep, Asking, ByHand};
use yapp_client_core::speech::{NoSpeech, Readiness};
use yapp_protocol::http::UserDto;

use super::key::Silent;
use crate::voice::Tone;

/// A bot you could ask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToAsk {
    pub bot: UserDto,
    /// Whose agent it is; `None` for a bot that's nobody's.
    pub of: Option<Owner>,
    /// It would hear of it now.
    pub there: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Owner {
    You,
    Other(String),
}

impl ToAsk {
    /// What's to know of it before you ask, if anything.
    pub(super) fn note(&self) -> Option<String> {
        let name = &self.bot.display_name;
        match &self.of {
            Some(Owner::Other(owner)) => Some(format!(
                "{name} is {owner}'s agent: it reads what you say, but takes orders only from \
                 {owner}"
            )),
            _ if !self.there => Some(format!(
                "{name} isn't connected now. It can read this once it's back"
            )),
            _ => None,
        }
    }
}

/// What the chip's line says, and how it's meant.
pub(super) fn line(
    whom: &ToAsk,
    readiness: Option<&Readiness>,
    now: Option<&Asking>,
    silent: Silent,
    key: Option<&str>,
) -> (String, Tone) {
    let step = now.map(|now| now.step);
    if !step.is_some_and(AskStep::is_listening)
        && let Some(says) = silence(silent)
    {
        return (says.to_owned(), Tone::Warn);
    }
    if let Some(step) = step {
        let says = match step {
            AskStep::Opening => "One moment, your microphone is opening",
            AskStep::Listening if silent == Silent::Locked => {
                "The call still doesn't hear you. Enter sends it, Escape throws it away"
            }
            AskStep::Listening => "The call doesn't hear you",
            AskStep::Understanding => "One moment",
            AskStep::Waiting => "About to be sent. Escape takes it back",
            AskStep::ByHand(_) => "It waits for you to send it",
        };
        return (says.to_owned(), Tone::Good);
    }
    if let Some(Readiness::Not(why)) = readiness {
        let tone = match why {
            // Nothing's wrong: this computer can't.
            NoSpeech::NotHere | NoSpeech::NotThisLanguage => Tone::Quiet,
            _ => Tone::Warn,
        };
        return (why.to_string(), tone);
    }
    match readiness {
        Some(Readiness::ToFetch { language }) => {
            let needs = format!("Needs a speech model from Apple first, for {language}");
            return (needs, Tone::Quiet);
        }
        Some(Readiness::Fetching { language }) => {
            let fetches = format!("Your Mac is fetching Apple's speech model for {language}");
            return (fetches, Tone::Quiet);
        }
        _ => {}
    }
    if let Some(note) = whom.note() {
        return (note, Tone::Quiet);
    }
    let how = match key {
        Some(key) => format!("Hold {key} and speak: it goes as text"),
        None => "Hold this and speak: it goes as text".to_owned(),
    };
    (how, Tone::Quiet)
}

/// That the call still doesn't hear you, though nothing listens to you.
pub(super) fn silence(silent: Silent) -> Option<&'static str> {
    match silent {
        Silent::No => None,
        Silent::Down => Some("The call doesn't hear you until you let go"),
        Silent::Locked => Some("The call doesn't hear you. Enter lets it hear you again"),
        Silent::Unseen => Some("The call doesn't hear you"),
    }
}

/// Where it goes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Place {
    /// The room, or whom the conversation is with.
    pub name: String,
    /// The workspace, if everyone there can read it.
    pub open_to: Option<String>,
}

impl Place {
    fn says(&self) -> String {
        let name = match self.name.as_str() {
            "" => "the call's chat",
            name => name,
        };
        match &self.open_to {
            Some(all) => format!(
                "It goes in {name}, as your message. Everyone in {all} who may read there can see it."
            ),
            None => format!("It goes in {name}, as your message."),
        }
    }
}

/// The card's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Card {
    pub heading: String,
    /// Who hears you, or what comes next.
    pub below: String,
    /// What was understood, or what stands there until something is.
    pub words: String,
    pub understood: bool,
}

/// The card of what you're asking `name`. `language` is what's understood here.
pub(super) fn card(name: &str, now: &Asking, place: &Place, language: Option<&str>) -> Card {
    let understood = !now.words.as_str().is_empty();
    let instead = match now.step {
        AskStep::Opening => "One moment…",
        AskStep::Listening => match language {
            Some(language) => &format!("Speak now, in {language}"),
            None => "Speak now",
        },
        AskStep::Understanding | AskStep::Waiting | AskStep::ByHand(_) => "…",
    };
    Card {
        heading: match now.step {
            AskStep::Waiting => format!("To {name}, in a moment"),
            AskStep::ByHand(_) => format!("To {name}, once you send it"),
            _ => format!("You're asking {name}"),
        },
        below: match now.step {
            AskStep::Opening => "Your microphone is opening. The call doesn't hear you.".into(),
            AskStep::Listening => {
                "Only this computer hears you, and only the text goes out.".into()
            }
            AskStep::Understanding => "The last words are being understood.".into(),
            AskStep::Waiting => place.says(),
            AskStep::ByHand(why) => {
                let why = match why {
                    ByHand::Lasted => "It listens for 50 seconds at most, and stopped.".to_owned(),
                    ByHand::TooLong => "There's more of it than fits here.".to_owned(),
                    ByHand::BotGone => format!("{name} can't read there any more."),
                };
                format!("{why} {}", place.says())
            }
        },
        words: match understood {
            true => now.words.as_str().to_owned(),
            false => instead.to_owned(),
        },
        understood,
    }
}

/// What the question says before macOS asks its own.
pub(super) const ALLOW_TITLE: &str = "Let YAPP turn your speech into text?";
pub(super) const ALLOW_DETAIL: &str = "YAPP has your Mac do it by itself. Your voice isn't kept or \
     sent anywhere, and only the text goes out, after you let go. Others in the room can be heard \
     too, so read it before it goes.\n\nmacOS asks you next, and may say that what you say is sent \
     to Apple. YAPP tells it not to, and where your Mac can't do it by itself, YAPP doesn't do it.";

/// And before macOS fetches a model.
pub(super) fn fetch_title(language: &str) -> String {
    format!("Get Apple's speech model for {language}?")
}
pub(super) const FETCH_DETAIL: &str = "Your Mac fetches it from Apple, once, and keeps it. macOS \
     doesn't say how large it is. With it your speech becomes text on this Mac, and your voice is \
     never sent anywhere.";

#[cfg(test)]
mod tests {
    use yapp_client_core::speech::Words;
    use yapp_domain::{ChannelId, UserId};

    use super::*;
    use crate::shell_fixture::person;

    fn atlas(of: Option<Owner>, there: bool) -> ToAsk {
        let bot = UserDto {
            bot: true,
            ..person("Atlas")
        };
        ToAsk { bot, of, there }
    }

    fn asking(step: AskStep, words: &str) -> Asking {
        Asking {
            to: UserId::new(),
            channel: ChannelId::new(),
            step,
            words: Words::new(words),
        }
    }

    #[test]
    fn before_you_ask_the_line_says_how_or_why_not() {
        let yours = atlas(Some(Owner::You), true);
        let of = |whom: &ToAsk, readiness, key| line(whom, readiness, None, Silent::No, key).0;
        assert_eq!(
            of(&yours, None, Some("F9")),
            "Hold F9 and speak: it goes as text"
        );
        assert_eq!(
            of(&yours, None, None),
            "Hold this and speak: it goes as text"
        );
        let not = Readiness::Not(NoSpeech::NotHere);
        assert_eq!(of(&yours, Some(&not), None), NoSpeech::NotHere.to_string());
        let bos = atlas(Some(Owner::Other("Bo".into())), true);
        assert!(of(&bos, None, None).contains("takes orders only from Bo"));
        let away = atlas(Some(Owner::You), false);
        assert!(of(&away, None, None).contains("isn't connected"));
        assert_eq!(atlas(None, true).note(), None, "a bot that's nobody's");
    }

    #[test]
    fn that_the_call_doesnt_hear_you_goes_before_all_but_that_something_listens() {
        let atlas = atlas(Some(Owner::You), true);
        let of = |step: Option<AskStep>, silent| {
            let now = step.map(|step| asking(step, ""));
            let (says, _) = line(&atlas, Some(&Readiness::ToAsk), now.as_ref(), silent, None);
            says.starts_with("The call doesn't hear you")
        };
        for silent in [Silent::Down, Silent::Locked, Silent::Unseen] {
            let by_hand = AskStep::ByHand(ByHand::Lasted);
            for step in [None, Some(AskStep::Waiting), Some(by_hand)] {
                assert!(of(step, silent), "{step:?}, {silent:?}");
                assert!(!of(step, Silent::No), "{step:?}");
            }
        }
    }

    #[test]
    fn the_card_says_who_hears_you_and_what_was_understood() {
        let home = Place {
            name: "lounge".into(),
            open_to: Some("Home".into()),
        };
        let empty = card(
            "Atlas",
            &asking(AskStep::Listening, ""),
            &home,
            Some("Norwegian"),
        );
        assert_eq!(empty.heading, "You're asking Atlas");
        assert_eq!(
            (empty.words.as_str(), empty.understood),
            ("Speak now, in Norwegian", false)
        );
        let waits = card(
            "Atlas",
            &asking(AskStep::Waiting, "add the boat"),
            &home,
            None,
        );
        assert_eq!(
            (waits.words.as_str(), waits.understood),
            ("add the boat", true)
        );
        assert!(
            waits
                .below
                .starts_with("It goes in lounge, as your message. Everyone in Home")
        );
        let private = Place {
            open_to: None,
            ..home
        };
        let gone = asking(AskStep::ByHand(ByHand::BotGone), "add the boat");
        let gone = card("Atlas", &gone, &private, None);
        let below = "Atlas can't read there any more. It goes in lounge, as your message.";
        assert_eq!(gone.below, below);
    }
}
