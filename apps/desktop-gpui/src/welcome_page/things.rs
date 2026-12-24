//! What to do first in a workspace: its rules, then the channels it suggests, each ticked
//! once you have. Only you see how far you got.

use yapp_domain::ChannelId;
use yapp_protocol::welcome::WelcomeDto;

/// One thing to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Thing {
    pub(super) what: String,
    /// Where, or how it stands with it; may be empty.
    pub(super) about: String,
    pub(super) done: bool,
    pub(super) goes: Goes,
}

/// Where its button leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Goes {
    /// The rules, in the same sheet.
    ToRules,
    To {
        channel: ChannelId,
        name: String,
        /// Someone wrote what to do there.
        told: bool,
    },
}

impl Goes {
    /// The button's words.
    pub(super) fn words(&self) -> &'static str {
        match self {
            Goes::ToRules => "Read again",
            Goes::To { .. } => "Go there",
        }
    }

    /// The same without the row around it to say where.
    pub(super) fn spoken(&self) -> String {
        match self {
            Goes::ToRules => "Read the rules again".to_owned(),
            Goes::To { name, .. } => format!("Go to #{name}"),
        }
    }
}

impl Thing {
    /// The row for a screen reader, its tick in words.
    pub(super) fn spoken(&self) -> String {
        let parts = [&self.what, &self.about].into_iter().map(String::as_str);
        let done = self.done.then_some("done");
        let said: Vec<&str> = parts.filter(|p| !p.is_empty()).chain(done).collect();
        said.join(", ")
    }
}

/// Whether you agreed to the rules as they are now.
pub(super) fn agreed(page: &WelcomeDto) -> bool {
    !page.must_accept && !page.rules.is_empty() && page.accepted_version == page.rules_version
}

/// What to do first, once no rules wait for you; `now` if you agreed to them a moment ago.
pub(super) fn things(page: &WelcomeDto, now: bool) -> Vec<Thing> {
    let rules = (!page.rules.is_empty()).then(|| Thing {
        what: "Read the rules".to_owned(),
        about: match (agreed(page), now) {
            (true, true) => "You agreed just now",
            (true, false) => "You agreed",
            // Whoever may write them isn't asked.
            (false, _) => "Everyone new agrees to them",
        }
        .to_owned(),
        done: agreed(page),
        goes: Goes::ToRules,
    });
    let channels = page.suggested.iter().map(|s| {
        let told = !s.to_do.is_empty();
        let (what, about) = match told {
            true => (s.to_do.clone(), format!("in #{}", s.name)),
            false => (format!("#{}", s.name), s.topic.clone()),
        };
        Thing {
            what,
            about,
            done: s.done,
            goes: Goes::To {
                channel: s.channel_id,
                name: s.name.clone(),
                told,
            },
        }
    });
    rules.into_iter().chain(channels).collect()
}

/// "Three things to do first", or "Where to start" if nobody wrote what to do.
pub(super) fn heading_of(things: &[Thing]) -> String {
    let told = |t: &Thing| matches!(t.goes, Goes::To { told: true, .. });
    if !things.iter().any(told) {
        return "Where to start".to_owned();
    }
    let many = match things.len() {
        1 => "One thing",
        2 => "Two things",
        3 => "Three things",
        4 => "Four things",
        5 => "Five things",
        _ => "Six things",
    };
    format!("{many} to do first")
}

#[cfg(test)]
mod tests {
    use yapp_protocol::welcome::SuggestedChannelDto;

    use super::*;

    fn channel(name: &str, topic: &str, to_do: &str, done: bool) -> SuggestedChannelDto {
        SuggestedChannelDto {
            channel_id: ChannelId::new(),
            name: name.into(),
            topic: topic.into(),
            to_do: to_do.into(),
            done,
        }
    }

    fn said(things: &[Thing]) -> Vec<String> {
        things.iter().map(Thing::spoken).collect()
    }

    #[test]
    fn rules_come_first_and_what_you_did_is_ticked() {
        let mut page = WelcomeDto {
            rules: "Be kind.".into(),
            rules_version: 2,
            accepted_version: 2,
            suggested: vec![
                channel("general", "Talk", "Tell us your favourite game", true),
                channel("plans", "", "Say which nights suit you", false),
            ],
            ..WelcomeDto::default()
        };
        let all = things(&page, true);
        assert_eq!(heading_of(&all), "Three things to do first");
        assert_eq!(
            said(&all),
            [
                "Read the rules, You agreed just now, done",
                "Tell us your favourite game, in #general, done",
                "Say which nights suit you, in #plans",
            ]
        );
        assert_eq!(all[2].goes.spoken(), "Go to #plans");
        assert_eq!(
            said(&things(&page, false))[0],
            "Read the rules, You agreed, done"
        );
        // Whoever writes the rules never agreed to them.
        page.accepted_version = 0;
        assert!(!things(&page, false)[0].done);
    }

    #[test]
    fn a_channel_nobody_wrote_about_shows_its_topic() {
        let page = WelcomeDto {
            suggested: vec![
                channel("help", "Ask anything", "", false),
                channel("random", "", "", false),
            ],
            ..WelcomeDto::default()
        };
        let all = things(&page, false);
        assert_eq!(heading_of(&all), "Where to start");
        assert_eq!(said(&all), ["#help, Ask anything", "#random"]);
        assert_eq!(heading_of(&[]), "Where to start");
    }
}
