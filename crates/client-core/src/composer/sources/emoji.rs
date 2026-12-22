//! Emoji for `:code`: the workspace's custom emoji, then standard ones (in your skin
//! tone). Picking a standard emoji puts it in the draft; a custom one goes in as
//! `:name: `, which the message shows as its image.

use crate::composer::{
    Action, ActionContext, ActionKey, ActionSource, Effect, Query, Section, Trigger, Visual,
};
use crate::emoji::{self, SkinTone};

/// How many standard emoji are looked at per query: plenty for a list of eight, and
/// cheap.
const SEARCHED: usize = 40;

/// Emoji to offer.
pub struct Emoji<'a> {
    /// The names of the workspace's custom emoji.
    pub custom: Vec<&'a str>,
    /// Your skin tone, for standard emoji that have tones.
    pub tone: SkinTone,
}

impl ActionSource for Emoji<'_> {
    fn actions(&self, query: Query<'_>, _: &ActionContext) -> Vec<Action> {
        if query.trigger != Trigger::Emoji {
            return Vec::new();
        }
        let code = query.text.to_lowercase();
        let custom = self
            .custom
            .iter()
            .filter(|name| name.to_lowercase().contains(&code))
            .map(|name| custom(name));
        let standard = emoji::search(&code, SEARCHED)
            .into_iter()
            .map(|e| standard(e, self.tone));
        custom.chain(standard).collect()
    }
}

fn custom(name: &str) -> Action {
    Action {
        key: ActionKey::new("custom-emoji", name),
        section: Section::Emoji,
        label: format!(":{name}:"),
        usage: None,
        detail: None,
        trailing: None,
        visual: Visual::CustomEmoji(name.to_owned()),
        heading: None,
        spoken: format!(":{name}:"),
        keys: None,
        terms: vec![name.to_owned()],
        also: "",
        effect: Effect::Insert(format!(":{name}: ")),
    }
}

fn standard(e: &'static emoji::Emoji, tone: SkinTone) -> Action {
    let typed = emoji::in_tone(e, tone).as_str().to_owned();
    let code = e.shortcode().unwrap_or_else(|| e.name());
    let mut terms: Vec<String> = e.shortcodes().map(str::to_owned).collect();
    terms.push(e.name().to_owned());
    Action {
        // The emoji itself, not its tone: a recent pick stays one when the tone changes.
        key: ActionKey::new("emoji", e.as_str()),
        section: Section::Emoji,
        label: format!(":{code}:"),
        usage: None,
        detail: None,
        trailing: None,
        visual: Visual::Emoji(typed.clone()),
        heading: None,
        spoken: e.name().to_owned(),
        keys: None,
        terms,
        also: "",
        effect: Effect::Insert(typed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::Registry;
    use crate::composer::sources::testing::{ask, labels};

    #[test]
    fn custom_emoji_come_before_standard_ones_that_match_as_well() {
        let registry = Registry::new().with(Emoji {
            custom: vec!["party_parrot", "thumbsup_cat"],
            tone: SkinTone::Default,
        });
        let found = ask(&registry, Trigger::Emoji, "thumbsup");
        assert_eq!(labels(&found).first(), Some(&":thumbsup_cat:"));
        assert!(found.iter().any(|a| a.key == ActionKey::new("emoji", "👍")));
        assert!(
            labels(&ask(&registry, Trigger::Emoji, "parrot")).contains(&":party_parrot:"),
            "a word in a custom name"
        );
        assert!(
            ask(&registry, Trigger::Mention, "parrot").is_empty(),
            "only for :"
        );
    }

    #[test]
    fn a_standard_emoji_goes_in_in_your_tone_and_a_custom_one_by_name() {
        let registry = Registry::new().with(Emoji {
            custom: vec!["wave_cat"],
            tone: SkinTone::Dark,
        });
        let found = ask(&registry, Trigger::Emoji, "wave");
        let custom = found
            .iter()
            .find(|a| a.label == ":wave_cat:")
            .expect("custom");
        assert_eq!(custom.effect, Effect::Insert(":wave_cat: ".into()));
        let wave = found
            .iter()
            .find(|a| a.key == ActionKey::new("emoji", "👋"))
            .expect("standard");
        assert_eq!(wave.effect, Effect::Insert("👋🏿".into()));
        assert_eq!(
            wave.visual,
            Visual::Emoji("👋🏿".into()),
            "the key ignores the tone"
        );
        assert_eq!(wave.spoken, "waving hand");
    }
}
