//! What becomes of the words that were understood: a message that names the bot, as one would
//! write it.

use yapp_domain::mention_spans;

/// Why it isn't sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unsent {
    /// Nothing was understood.
    Nothing,
    /// It would let an agent do more without asking.
    LoosensAnAgent,
    /// It would call somebody besides the bot.
    NamesOthers,
}

/// What is sent of the words that were understood.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Message {
    /// The words themselves, as the person reads them before they go.
    pub(super) said: String,
    /// All of it, with the bot's name.
    pub(super) text: String,
}

/// The message to the bot `username` with `words` in it. Speech names nobody else: a mention in
/// it is left out, so nobody is called by a word that was misheard.
///
/// "Auto" by itself is what makes an agent stop asking its person (`apps/agent/src/words.rs`). A
/// word heard wrong mustn't do that, so it has to be written. To "ask me" and to "stop" narrow
/// what it does, and may be said.
pub(super) fn message(username: &str, words: &str) -> Result<Message, Unsent> {
    let said = without_mentions(words);
    let plain = said.trim_matches(|c: char| !c.is_alphanumeric());
    if plain.is_empty() {
        return Err(Unsent::Nothing);
    }
    if plain.eq_ignore_ascii_case("auto") {
        return Err(Unsent::LoosensAnAgent);
    }
    let text = format!("@{username} {said}");
    // What counts is how the whole of it is read, by the server too.
    if mention_spans(&text).any(|(_, name)| name != username) {
        return Err(Unsent::NamesOthers);
    }
    Ok(Message { said, text })
}

/// `words` on one line, without what [`mention_spans`] finds in them.
fn without_mentions(words: &str) -> String {
    let mut said = on_one_line(words);
    loop {
        let found: Vec<_> = mention_spans(&said).map(|(range, _)| range).collect();
        if found.is_empty() {
            return said;
        }
        for range in found.into_iter().rev() {
            said.replace_range(range, "");
        }
        // What's left may name somebody now, as the end of `@a@b` does.
        said = on_one_line(&said);
    }
}

fn on_one_line(words: &str) -> String {
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_names_the_bot_and_says_what_was_said() {
        let sent = message("atlas-bot", " Add a line\nabout  the boat. ").expect("it goes");
        assert_eq!(sent.said, "Add a line about the boat.");
        assert_eq!(sent.text, "@atlas-bot Add a line about the boat.");
    }

    #[test]
    fn speech_names_nobody_else() {
        for (words, said) in [
            ("tell @everyone hello", "tell hello"),
            ("på@everyone hello", "på hello"),
            ("é@bo hello", "é hello"),
            ("(@bo) and @@eve", "() and @"),
            ("hello @bo@eve", "hello"),
            ("write to bo@home.example", "write to bo@home.example"),
            ("@ home", "@ home"),
        ] {
            let sent = message("a-bot", words).expect(words);
            assert_eq!(sent.said, said);
            assert_eq!(yapp_domain::mentioned_names(&sent.text), ["a-bot"]);
        }
    }

    /// Alone it's code, which names nobody. After the bot's name it isn't.
    #[test]
    fn what_names_somebody_only_in_the_whole_message_isnt_sent() {
        assert_eq!(message("a-bot", "```@bo"), Err(Unsent::NamesOthers));
    }

    #[test]
    fn with_nothing_understood_nothing_is_sent() {
        for said in ["", "  ", "...", "@", "— ?"] {
            assert_eq!(message("a-bot", said), Err(Unsent::Nothing), "{said:?}");
        }
    }

    #[test]
    fn a_word_heard_wrong_never_lets_an_agent_do_more() {
        for said in ["auto", "Auto.", "auto @bo", " AUTO! "] {
            assert_eq!(message("a-bot", said), Err(Unsent::LoosensAnAgent));
        }
        assert!(message("a-bot", "Auto save the page").is_ok());
        assert!(message("a-bot", "Ask me.").is_ok());
        assert!(message("a-bot", "Stop.").is_ok());
    }
}
