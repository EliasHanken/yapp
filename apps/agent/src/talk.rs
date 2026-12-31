//! What goes between this agent and the other one of the same owner: a question, its answer, and so
//! on, up to [`MOST`] messages. Then both wait for a word of their owner.
//!
//! **The channel is the only truth.** Both sides count the same messages there, by the account that
//! wrote them, so neither has to believe the other. A console that starts counts them again, and if
//! it finds no word of the owner in what it can read, it waits for one. So nothing but such a word
//! begins the count anew: no restart, no wording, and nothing an agent does.
//!
//! **What an agent wakes the other with has a fixed first line**, which only our program writes. All
//! else that an agent says in the channel, its status and its answers to its owner, wakes nobody.

use std::collections::{HashSet, VecDeque};
use std::time::Duration;

use tokio::time::Instant;
use yapp_bot::types::BotMessageDto;
use yapp_domain::{MessageId, Seq};

use crate::config::Partner;
use crate::words::{Me, TOO_OLD, is_named, says_mode, says_stop};

/// How many messages go between the two without a word of their owner.
pub const MOST: u32 = 6;
/// How long a question may be without an answer before their owner hears of it.
const NO_WORD: Duration = Duration::from_mins(10);

/// What a letter is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Asks,
    Answers,
}

/// A message of the one to the other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Letter {
    pub id: MessageId,
    pub seq: Seq,
    pub kind: Kind,
    /// Without its first line.
    pub text: String,
}

/// One of ours that has no answer yet.
struct Question {
    id: MessageId,
    since: Instant,
    /// There's no other one beside it. After a new word of the owner there may be.
    alone: bool,
    told: bool,
}

/// What a message in the channel comes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Came {
    Nothing,
    /// There's one from the other agent, to be brought in when it's its turn.
    Letter(MessageId, Kind),
    /// Their owner stopped one of the two: nothing goes between them.
    Stop,
    /// A word of their owner: the count begins anew.
    Opened,
    /// Both wait from now on, and this message is to be answered with why.
    Waits(MessageId, String),
}

pub struct Talk {
    me: Me,
    with: Partner,
    /// What either of the two wrote.
    ours: HashSet<MessageId>,
    /// How far it's counted.
    last: Option<Seq>,
    count: u32,
    /// There was a word of the owner to count from.
    known: bool,
    closed: bool,
    /// Their owner heard that they wait.
    told: bool,
    /// One of ours is on its way, and not seen in the channel yet.
    sending: bool,
    asked: Vec<Question>,
    mail: VecDeque<Letter>,
    /// The one that the AI was given last, or is about to be.
    on: Option<Letter>,
}

impl Talk {
    /// With what stands in the channel at the start, oldest first. That's only counted: a question
    /// from before the start is for nobody.
    pub fn new(me: &Me, before: &[BotMessageDto], now: Instant) -> Option<Talk> {
        let mut talk = Talk {
            with: me.partner.clone()?,
            me: me.clone(),
            ours: HashSet::new(),
            last: None,
            count: MOST,
            known: false,
            closed: false,
            told: false,
            sending: false,
            asked: Vec::new(),
            mail: VecDeque::new(),
            on: None,
        };
        for message in before {
            // An answer from then was read then.
            if let Came::Letter(id, Kind::Answers) = talk.sees(message, Duration::ZERO, false, now)
            {
                talk.leave(id);
            }
        }
        talk.asked.clear();
        talk.mail.clear();
        Some(talk)
    }

    pub fn partner(&self) -> &str {
        &self.with.username
    }

    /// `message` is in the channel, and `age` old. `ends_work` says that this agent does something
    /// which it ends, if it's a Stop.
    pub fn sees(
        &mut self,
        message: &BotMessageDto,
        age: Duration,
        ends_work: bool,
        now: Instant,
    ) -> Came {
        let Some(seq) = message
            .seq
            .filter(|seq| self.last.is_none_or(|last| *seq > last))
        else {
            return Came::Nothing;
        };
        self.last = Some(seq);
        let author = message.author.id;
        let mine = author == self.me.agent;
        if mine || author == self.with.agent {
            self.ours.insert(message.id);
            // What was taken away since may have been one.
            if !message.deleted && !is_letter(&message.body) {
                return Came::Nothing;
            }
            if self.known {
                self.count = self.count.saturating_add(1);
            }
            return match mine {
                true => self.sent(message, now),
                false => self.receives(message, seq, age),
            };
        }
        let person = author == self.me.owner && !message.author.bot;
        if !person || message.deleted || message.forwarded || !self.is_to_us(message) {
            return Came::Nothing;
        }
        // "Stop using tabs" is one only while there's something to stop. Else it's a word like others.
        let is_a_stop = |alone| alone || ends_work || self.is_underway();
        if says_stop(&message.body).is_some_and(is_a_stop) {
            self.closed = true;
            self.mail.clear();
            self.asked.clear();
            return Came::Stop;
        }
        // "Auto" and "ask me" say how one works, and not that the two may go on. And what a changed one
        // said before isn't known any more.
        let says_how = [&self.me.username, &self.with.username]
            .iter()
            .any(|name| says_mode(&message.body, name).is_some());
        if says_how || message.edited_at.is_some() {
            return Came::Nothing;
        }
        self.count = 0;
        self.known = true;
        self.closed = false;
        self.told = false;
        for question in &mut self.asked {
            question.since = now;
            question.alone = false;
        }
        Came::Opened
    }

    /// Whether the owner speaks to one of the two.
    fn is_to_us(&self, message: &BotMessageDto) -> bool {
        [&self.me.username, &self.with.username]
            .iter()
            .any(|name| is_named(name, &message.body))
            || message.reply_to.is_some_and(|to| self.ours.contains(&to))
    }

    /// Whether one of the two has a question that the other didn't answer yet.
    fn is_underway(&self) -> bool {
        let is_asked = |letter: &Letter| letter.kind == Kind::Asks;
        self.sending || !self.asked.is_empty() || self.mail.iter().any(is_asked)
    }

    /// Whether `message` is the owner's Stop for one of the two, or may be.
    pub fn is_stop(&self, message: &BotMessageDto) -> bool {
        message.author.id == self.me.owner
            && !message.author.bot
            && !message.forwarded
            && self.is_to_us(message)
            && says_stop(&message.body).is_some()
    }

    /// One of ours is there.
    fn sent(&mut self, message: &BotMessageDto, now: Instant) -> Came {
        self.sending = false;
        let kind = read(&message.body, &self.with.username).map(|(kind, _)| kind);
        if kind == Some(Kind::Asks) {
            self.asked.push(Question {
                id: message.id,
                since: now,
                alone: true,
                told: false,
            });
        }
        // At the start nobody took the question out that this answers.
        self.mail
            .retain(|letter| Some(letter.id) != message.reply_to);
        // Only for the last one. Who sends one more, while that one comes in, has nothing to add.
        if self.count != MOST || !self.known || std::mem::replace(&mut self.told, true) {
            return Came::Nothing;
        }
        // The one that asks is the one with something to do for its owner.
        let lead = match kind {
            Some(Kind::Answers) => &self.with.username,
            _ => &self.me.username,
        };
        let text = format!(
            "**{MOST} messages between @{} and me.** We wait for you now. To let us go on, write \
             `@{lead} go on`, with what you want of it.",
            self.with.username
        );
        Came::Waits(message.id, text)
    }

    /// There's one from the other agent.
    fn receives(&mut self, message: &BotMessageDto, seq: Seq, age: Duration) -> Came {
        let too_many = self.count > MOST || self.mail.len() >= MOST as usize;
        if self.closed || too_many || age > TOO_OLD || !is_untouched(message) {
            return Came::Nothing;
        }
        let Some((kind, text)) = read(&message.body, &self.me.username) else {
            return Came::Nothing;
        };
        if kind == Kind::Answers {
            let its = |question: &Question| Some(question.id) == message.reply_to;
            let Some(at) = self.asked.iter().position(its) else {
                return Came::Nothing;
            };
            self.asked.remove(at);
        }
        self.mail.push_back(Letter {
            id: message.id,
            seq,
            kind,
            text: text.to_owned(),
        });
        if !self.known && !std::mem::replace(&mut self.told, true) {
            let text = format!(
                "I can't tell when you last wrote to one of us, so I wait for a word of yours \
                 before I answer @{}. Write `@{} go on`.",
                self.with.username, self.me.username
            );
            return Came::Waits(message.id, text);
        }
        Came::Letter(message.id, kind)
    }

    /// Whether one may go to the other agent now, and why not.
    pub fn may_send(&self, kind: Kind) -> Result<(), String> {
        let other = &self.with.username;
        if self.closed {
            return Err(format!(
                "Your person stopped one of you two, so nothing goes between you and @{other} \
                 until they write to one of you what to do next. Go on without it, or end here."
            ));
        }
        if self.count + u32::from(self.sending) >= MOST {
            return Err(format!(
                "That's not sent: {MOST} messages may go between you and @{other} without a word \
                 of your person, and they're used up. Do what you can without it, say in your \
                 reply what's still open, and end here. Your person lets you go on."
            ));
        }
        if kind == Kind::Asks && self.waits() {
            return Err(format!(
                "You asked @{other} already. End your turn: the answer comes to you by itself."
            ));
        }
        Ok(())
    }

    /// Whether a question of ours has no answer yet, and is the last one.
    pub fn waits(&self) -> bool {
        self.sending || self.asked.iter().any(|question| question.alone)
    }

    /// `text` as it stands in the channel. It counts from now on.
    pub fn sends(&mut self, kind: Kind, text: &str) -> String {
        self.sending = true;
        format!("{}\n{text}", first_line(kind, &self.with.username))
    }

    /// It didn't get there.
    pub fn not_sent(&mut self) {
        self.sending = false;
    }

    /// Whether [`Talk::take_next`] has one. A question that couldn't be answered any more waits.
    pub fn has_next(&self) -> bool {
        self.place_of_next().is_some()
    }

    fn place_of_next(&self) -> Option<usize> {
        let goes = |letter: &Letter| match letter.kind {
            Kind::Answers => true,
            Kind::Asks => self.count < MOST,
        };
        self.mail.iter().position(goes).filter(|_| !self.closed)
    }

    /// The next one to bring in.
    pub fn take_next(&mut self) -> Option<&Letter> {
        self.on = self.mail.remove(self.place_of_next()?);
        self.on.as_ref()
    }

    /// The one that the AI was given last, or is about to be.
    pub fn on(&self) -> Option<&Letter> {
        self.on.as_ref()
    }

    /// Leave the one that came last.
    pub fn leave(&mut self, id: MessageId) {
        self.mail.retain(|letter| letter.id != id);
    }

    /// Whether `message` is still the letter it was.
    pub fn is_still(&self, message: &BotMessageDto) -> bool {
        let letter = read(&message.body, &self.me.username);
        self.on.as_ref().is_some_and(|on| {
            message.id == on.id
                && message.author.id == self.with.agent
                && is_untouched(message)
                && letter == Some((on.kind, &*on.text))
        })
    }

    /// A question of ours that nobody answered for long. Each is told once.
    pub fn overdue(&mut self, now: Instant) -> Option<(MessageId, String)> {
        if self.closed || self.count >= MOST {
            return None;
        }
        let late = |one: &&mut Question| !one.told && now.duration_since(one.since) >= NO_WORD;
        let question = self.asked.iter_mut().find(late)?;
        question.told = true;
        let text = format!(
            "No word from @{} for 10 minutes. Is its console open, and does it ask something in \
             its window?",
            self.with.username
        );
        Some((question.id, text))
    }

    /// How many went between the two, for the AI.
    pub fn counted(&self) -> String {
        format!(
            "{} of {MOST} messages between you two are used up.",
            self.count
        )
    }
}

/// Neither passed on, changed nor taken away, and by a program.
fn is_untouched(message: &BotMessageDto) -> bool {
    message.author.bot && !message.forwarded && !message.deleted && message.edited_at.is_none()
}

const BEGINS: [(Kind, &str); 2] = [(Kind::Asks, "**Asks @"), (Kind::Answers, "**Answers @")];

/// Whether `text` begins like a letter to anybody. The AI may say none by another way.
pub fn is_letter(text: &str) -> bool {
    let text = text.trim_start();
    BEGINS.iter().any(|(_, begins)| text.starts_with(begins))
}

fn first_line(kind: Kind, to: &str) -> String {
    let [asks, answers] = BEGINS.map(|(_, begins)| begins);
    let begins = match kind {
        Kind::Asks => asks,
        Kind::Answers => answers,
    };
    format!("{begins}{to}**")
}

/// What the letter `body` is and says, if it's one to `name`.
fn read<'a>(body: &'a str, name: &str) -> Option<(Kind, &'a str)> {
    BEGINS.iter().find_map(|(kind, _)| {
        let rest = body.strip_prefix(&*first_line(*kind, name))?;
        Some((*kind, rest.strip_prefix('\n')?))
    })
}

#[cfg(test)]
mod tests;
