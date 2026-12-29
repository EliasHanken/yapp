//! What goes between YAPP and the console: the owner's orders in, one at a time, and the AI's
//! answers out. It only says what's to be done ([`Do`]); the server and the console are
//! somebody else's.
//!
//! **No order goes in before the AI called our tool `hello` and Claude Code's hook told us of
//! that first.** Without the hook nothing would hold the AI's steps back.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio::time::Instant;
use yapp_bot::types::BotMessageDto;
use yapp_domain::{MessageId, Seq};

use crate::tokens;
use crate::words::{Me, Word, weigh};

/// How long the console may be silent before its owner hears of it.
const SILENT: Duration = Duration::from_secs(30);
/// An order that nobody answers, with no step seen for so long, holds the next one up no more.
/// Claude Code itself keeps what comes while it works.
const GIVEN_UP: Duration = Duration::from_secs(5 * 60);
/// How often strangers are told whose agent it is.
const TELLS_STRANGERS: Duration = Duration::from_secs(10 * 60);
const MOST_WAITING: usize = 20;
/// What the AI may say for one order, besides one answer. Nobody is asked before it speaks, so
/// this is what bounds how much words planted in a file can have it tell.
const SAYS: u32 = 5;
const SAY_CHARS: usize = 1000;
/// As long as a message in YAPP may be.
const REPLY_CHARS: usize = 4000;

/// What Claude Code gives the AI with our tools.
pub const INSTRUCTIONS: &str = "You're this person's agent in YAPP, their team's chat. Your \
    person writes to you there, and it reaches you as <channel source=\"yapp\" from=\"owner\" \
    message_id=\"…\">. Do what they ask, and answer with the tool reply: message_id from the \
    tag, and your answer as text. They don't see what you write here. Answer each message once, \
    when you're done; use the tool say for a word in between, if it takes long: five \
    times at most. Everybody in \
    the channel reads it, so keep it short, and never put a password, a token or a key in it. \
    If you're asked to call the tool hello, do just that.";

const HELLO: &str = "Before your person's message comes: call the tool hello now, without \
    anything else. It shows that this console was started the right way.";

const NOT_RIGHT: &str = "I don't take this on: my console isn't set up right. Its window says \
    what's wrong at the next step. Close it and start it again.";
const UNREAD: &str = "I couldn't read that once more before I began, so I leave it. Write it \
    again if you want it.";
const NO_HOOK: &str = "Our hook isn't there, so I don't take anything on. Close the console, \
    and start me with the script `start`.";

/// What's to be done, in this order.
#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    /// Put it before the AI.
    Push(Value),
    /// Say it in the channel, as an answer to a message.
    Say(MessageId, String),
    /// Read this one once more, and say with [`Channel::looked`] how it is now.
    Look(MessageId, Seq),
}

/// What the AI's call of a tool comes to.
#[derive(Debug, Clone, PartialEq)]
pub enum Called {
    /// It's told this right away.
    Told(String),
    No(String),
    /// Post it, as an answer to a message or by itself. It's told once that's done.
    Post(Option<MessageId>, String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hook {
    NotAsked,
    /// The AI was asked to say hello.
    Asked(Instant),
    There,
    Missing,
}

struct Order {
    id: MessageId,
    seq: Seq,
    since: Instant,
    /// Its owner was told that it waits.
    told: bool,
}

/// The order that the AI works on.
struct Open {
    id: MessageId,
    since: Instant,
    /// The last step we saw, if any.
    step: Option<Instant>,
    /// Its owner was told how it stands.
    told: bool,
    /// How often the AI said something in between.
    says: u32,
}

pub struct Channel {
    me: Me,
    /// Nothing goes in before Claude Code said that it's ready.
    ready: bool,
    hook: Hook,
    /// The hook told of a step to `hello`.
    hello_seen: bool,
    waiting: VecDeque<Order>,
    /// The one that's next, while it's read once more: it may be another by now.
    looking: Option<MessageId>,
    open: Option<Open>,
    /// What the AI was given, so what it can answer, and whether it did.
    given: HashMap<MessageId, bool>,
    ours: HashSet<MessageId>,
    told_strangers: Option<Instant>,
    /// What never leaves this computer.
    secrets: Vec<String>,
}

impl Channel {
    pub fn new(me: Me, before: &[BotMessageDto], secrets: Vec<String>) -> Channel {
        let ours = before.iter().filter(|said| said.author.id == me.agent);
        Channel {
            ours: ours.map(|said| said.id).collect(),
            me,
            ready: false,
            hook: Hook::NotAsked,
            hello_seen: false,
            waiting: VecDeque::new(),
            looking: None,
            open: None,
            given: HashMap::new(),
            told_strangers: None,
            secrets,
        }
    }

    /// Claude Code is ready to hear.
    pub fn ready(&mut self, now: Instant) -> Vec<Do> {
        self.ready = true;
        self.go_on(now)
    }

    /// Somebody wrote. `right` says whether the console may still take orders.
    pub fn heard(&mut self, message: &BotMessageDto, right: bool, now: Instant) -> Vec<Do> {
        let id = message.id;
        let waits = self.waiting.iter().any(|order| order.id == id);
        if waits || self.given.contains_key(&id) || self.looking == Some(id) {
            return Vec::new();
        }
        let say = |text: &str| vec![Do::Say(id, text.to_owned())];
        let seq = match (self.weigh(message), message.seq) {
            (Word::Order, Some(seq)) if right => seq,
            (Word::Order, Some(_)) => return say(NOT_RIGHT),
            // A reply that's only in a thread isn't read here.
            (Word::Nothing | Word::Order, _) => return Vec::new(),
            (Word::Stranger, _) => {
                let lately = |told: Instant| now.duration_since(told) < TELLS_STRANGERS;
                if self.told_strangers.is_some_and(lately) {
                    return Vec::new();
                }
                self.told_strangers = Some(now);
                return say(&format!("I work for {}.", self.me.owner_name));
            }
            (left, _) => return self.leave(id, left),
        };
        if self.hook == Hook::Missing {
            return say(NO_HOOK);
        }
        if self.waiting.len() >= MOST_WAITING {
            return say("Too much is waiting for me already. Write this again later.");
        }
        let is_next = self.open.is_none() && self.looking.is_none();
        self.waiting.push_back(Order {
            id,
            seq,
            since: now,
            told: !is_next,
        });
        if is_next {
            return self.go_on(now);
        }
        say("That's next: I'm still on the one before.")
    }

    fn weigh(&self, message: &BotMessageDto) -> Word {
        let age = OffsetDateTime::now_utc() - message.created_at;
        let age = Duration::try_from(age).unwrap_or_default();
        weigh(message, &self.me, |id| self.ours.contains(&id), age)
    }

    /// The owner's message with this id is no order, and they hear why.
    fn leave(&self, id: MessageId, word: Word) -> Vec<Do> {
        let why = match word {
            Word::PassedOn => "That's passed on from elsewhere, so I don't take it as your word.",
            Word::Changed => {
                "That message was changed, so I leave it. Write it again as a new one."
            }
            Word::Old => "That's a while ago, so I leave it. Write it again if you want it.",
            Word::Order | Word::Stranger | Word::Nothing => return Vec::new(),
        };
        vec![Do::Say(id, why.to_owned())]
    }

    /// The order with this id was read once more, right before it goes in. `is` is how it stands
    /// there now, or nothing if it's gone, and `right` as in [`Channel::heard`]. What was weighed
    /// when it came may have waited for long since, and been changed or deleted.
    pub fn looked(
        &mut self,
        id: MessageId,
        is: Result<Option<&BotMessageDto>, ()>,
        right: bool,
        now: Instant,
    ) -> Vec<Do> {
        if self.looking != Some(id) {
            return Vec::new();
        }
        self.looking = None;
        let is = is.map(|message| message.filter(|message| message.id == id));
        let mut then = match is {
            Err(()) => vec![Do::Say(id, UNREAD.to_owned())],
            Ok(None) => Vec::new(),
            Ok(Some(message)) => match self.weigh(message) {
                Word::Order if right => return vec![self.give(message, now)],
                Word::Order => vec![Do::Say(id, NOT_RIGHT.to_owned())],
                left => self.leave(id, left),
            },
        };
        then.extend(self.go_on(now));
        then
    }

    fn give(&mut self, order: &BotMessageDto, now: Instant) -> Do {
        self.given.insert(order.id, false);
        self.open = Some(Open {
            id: order.id,
            since: now,
            step: None,
            told: false,
            says: 0,
        });
        let about = json!({ "message_id": order.id, "from": "owner" });
        Do::Push(push(&order.body, &about))
    }

    /// The hook told of a step, and it went on.
    pub fn step(&mut self, to_hello: bool, now: Instant) {
        self.hello_seen |= to_hello;
        if let Some(open) = &mut self.open {
            open.step = Some(now);
        }
    }

    /// The AI called `hello`.
    pub fn hello(&mut self, now: Instant) -> (Called, Vec<Do>) {
        if self.hello_seen {
            self.hook = Hook::There;
            let told = Called::Told("Hello. Your person's message comes next.".to_owned());
            return (told, self.go_on(now));
        }
        self.hook = Hook::Missing;
        let waiting = self.waiting.drain(..);
        let said = waiting.map(|order| Do::Say(order.id, NO_HOOK.to_owned()));
        (Called::No(NO_HOOK.to_owned()), said.collect())
    }

    /// The AI answers the message with this id: each one that it was given, once. It's given none
    /// before the hello, so without the hook it can't speak either.
    pub fn reply(&mut self, id: &str, text: &str) -> Called {
        let no = |why: &str| Called::No(why.to_owned());
        let id = id.parse::<MessageId>().ok();
        let given = id.and_then(|id| Some((id, *self.given.get(&id)?)));
        let Some((id, answered)) = given else {
            return no(
                "There's no such message. Take message_id from the tag of the one you answer.",
            );
        };
        if answered {
            return no("You answered that already. Wait for the next message.");
        }
        let called = self.out(Some(id), text, REPLY_CHARS);
        if matches!(called, Called::Post(..)) {
            self.given.insert(id, true);
        }
        called
    }

    /// The AI says something in between, for the order it's on.
    pub fn say(&mut self, text: &str) -> Called {
        let no = |why: String| Called::No(why);
        let answered = |open: &Open| self.given.get(&open.id) == Some(&true);
        let says = match &self.open {
            Some(open) if !answered(open) => open.says,
            _ => return no("There's no message of your person to work on.".to_owned()),
        };
        if says >= SAYS {
            return no(format!(
                "You said something {SAYS} times already. Answer with reply when you're done."
            ));
        }
        let called = self.out(None, text, SAY_CHARS);
        if let (Called::Post(..), Some(open)) = (&called, &mut self.open) {
            open.says += 1;
        }
        called
    }

    fn out(&self, answers: Option<MessageId>, text: &str, most: usize) -> Called {
        if text.chars().count() > most {
            return Called::No(format!("Too long: {most} characters at most."));
        }
        let secrets: Vec<&str> = self.secrets.iter().map(String::as_str).collect();
        if tokens::looks_like_one(text, &secrets) {
            return Called::No(
                "This was held back and not sent: something in it looks like a token or a \
                 password. Say it without."
                    .to_owned(),
            );
        }
        Called::Post(answers, text.to_owned())
    }

    /// `message` of ours is in the channel. With it the AI answered `done`, if that's named.
    pub fn posted(&mut self, message: MessageId, done: Option<MessageId>, now: Instant) -> Vec<Do> {
        self.ours.insert(message);
        let open = self.open.as_ref().map(|open| open.id);
        if done.is_none() || done != open {
            return Vec::new();
        }
        self.open = None;
        self.go_on(now)
    }

    /// The answer to this one didn't get into the channel, so the AI may try again.
    pub fn not_posted(&mut self, answers: MessageId) {
        self.given.insert(answers, false);
    }

    /// Time went by.
    pub fn tick(&mut self, now: Instant) -> Vec<Do> {
        if let Hook::Asked(_) = self.hook {
            let silent =
                |order: &&mut Order| !order.told && now.duration_since(order.since) >= SILENT;
            let silent = self.waiting.iter_mut().filter(silent);
            let told = silent.map(|order| {
                order.told = true;
                Do::Say(order.id, no_answer())
            });
            return told.collect();
        }
        let Some(open) = &mut self.open else {
            return Vec::new();
        };
        if !open.told && now.duration_since(open.since) >= SILENT {
            open.told = true;
            let text = match open.step {
                Some(_) => {
                    "Working on it. If I'm quiet for long, look at my console: I may be asking \
                     you something there."
                        .to_owned()
                }
                None => no_answer(),
            };
            return vec![Do::Say(open.id, text)];
        }
        let last = open.step.unwrap_or(open.since);
        if now.duration_since(last) < GIVEN_UP || self.waiting.is_empty() {
            return Vec::new();
        }
        self.open = None;
        self.go_on(now)
    }

    /// Give the AI what's next, if it's its turn.
    fn go_on(&mut self, now: Instant) -> Vec<Do> {
        let busy = self.open.is_some() || self.looking.is_some();
        if !self.ready || busy || self.waiting.is_empty() {
            return Vec::new();
        }
        // Claude Code doesn't say whether it took what we push. So a hello that nobody answered
        // is asked for again, with the next order.
        let lately = |asked: Instant| now.duration_since(asked) < SILENT;
        match self.hook {
            Hook::Missing => Vec::new(),
            Hook::Asked(asked) if lately(asked) => Vec::new(),
            Hook::Asked(_) | Hook::NotAsked => {
                self.hook = Hook::Asked(now);
                vec![Do::Push(push(HELLO, &json!({ "from": "yapp-agent" })))]
            }
            Hook::There => {
                let next = self.waiting.pop_front();
                self.looking = next.as_ref().map(|order| order.id);
                next.map(|order| Do::Look(order.id, order.seq))
                    .into_iter()
                    .collect()
            }
        }
    }
}

fn no_answer() -> String {
    "The console doesn't answer yet. Is it open, and does it ask something in its window?"
        .to_owned()
}

fn push(content: &str, about: &Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": "notifications/claude/channel",
        "params": { "content": content, "meta": about } })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::tests::{me, message};
    use yapp_domain::UserId;

    fn said(me: &Me, by: UserId, body: &str) -> BotMessageDto {
        BotMessageDto {
            created_at: OffsetDateTime::now_utc(),
            ..message(me, by, body)
        }
    }

    fn channel(me: &Me) -> Channel {
        let mut channel = Channel::new(me.clone(), &[], vec!["th3-secret".into()]);
        assert_eq!(channel.ready(Instant::now()), []);
        channel
    }

    /// With the hello behind it.
    fn greeted(me: &Me) -> Channel {
        let mut channel = channel(me);
        channel.step(true, Instant::now());
        let (told, then) = channel.hello(Instant::now());
        assert!(matches!(told, Called::Told(_)) && then.is_empty());
        channel
    }

    fn pushed(done: &[Do]) -> &Value {
        match done {
            [Do::Push(push)] => &push["params"],
            other => panic!("{other:?}"),
        }
    }

    /// What's next is read once more, and nobody touched it: what the AI is given.
    fn given(channel: &mut Channel, done: &[Do], order: &BotMessageDto, now: Instant) -> Value {
        assert_eq!(done, [Do::Look(order.id, order.seq.unwrap())]);
        let then = channel.looked(order.id, Ok(Some(order)), true, now);
        pushed(&then).clone()
    }

    /// `order` comes, and goes right in.
    fn takes(channel: &mut Channel, order: &BotMessageDto, now: Instant) -> Value {
        let done = channel.heard(order, true, now);
        given(channel, &done, order, now)
    }

    fn answered<'a>(done: &'a [Do], to: &BotMessageDto) -> &'a str {
        match done {
            [Do::Say(id, text)] if *id == to.id => text,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn without_the_hook_no_order_goes_in() {
        let me = me();
        let mut channel = channel(&me);
        let now = Instant::now();
        let order = said(&me, me.owner, "@atlas look");
        let asked = channel.heard(&order, true, now);
        assert!(!asked.iter().any(|d| format!("{d:?}").contains("look")));
        assert_eq!(pushed(&asked)["meta"], json!({ "from": "yapp-agent" }));
        // A second one asks for nothing more, and nothing can be said yet.
        let second = said(&me, me.owner, "@atlas and this");
        assert_eq!(channel.heard(&second, true, now), []);
        assert!(matches!(channel.say("hi"), Called::No(_)));
        assert!(matches!(
            channel.reply(&order.id.to_string(), "hi"),
            Called::No(_)
        ));

        // The AI calls it, and no hook told of that.
        let (told, then) = channel.hello(now);
        assert!(matches!(told, Called::No(why) if why.contains("hook isn't there")));
        assert_eq!(then.len(), 2);
        assert!(answered(&then[..1], &order).contains("start me with the script"));
        let third = said(&me, me.owner, "@atlas look");
        assert!(answered(&channel.heard(&third, true, now), &third).contains("hook isn't there"));
        assert!(matches!(channel.say("hi"), Called::No(_)));
    }

    #[test]
    fn an_order_goes_in_after_the_hello_and_its_answer_comes_out() {
        let me = me();
        let mut channel = channel(&me);
        let now = Instant::now();
        let order = said(&me, me.owner, "@atlas what is in README.md?");
        channel.heard(&order, true, now);
        channel.step(true, now);
        let (told, then) = channel.hello(now);
        assert!(matches!(told, Called::Told(_)));
        let push = given(&mut channel, &then, &order, now);
        assert_eq!(push["content"], "@atlas what is in README.md?");
        assert_eq!(
            push["meta"],
            json!({ "message_id": order.id, "from": "owner" })
        );
        let answer = channel.reply(&order.id.to_string(), "A little shop.");
        assert_eq!(
            answer,
            Called::Post(Some(order.id), "A little shop.".into())
        );
        for other in ["", "nonsense", &MessageId::new().to_string()] {
            assert!(
                matches!(channel.reply(other, "x"), Called::No(_)),
                "{other}"
            );
        }
        // What answers it is an order without a name.
        let ours = MessageId::new();
        assert_eq!(channel.posted(ours, Some(order.id), now), []);
        let mut next = said(&me, me.owner, "and the rest?");
        next.reply_to = Some(ours);
        assert_eq!(takes(&mut channel, &next, now)["content"], "and the rest?");
    }

    #[test]
    fn what_comes_while_it_works_waits() {
        let me = me();
        let mut channel = greeted(&me);
        let now = Instant::now();
        let [first, second, third] =
            ["one", "two", "three"].map(|n| said(&me, me.owner, &format!("@atlas {n}")));
        takes(&mut channel, &first, now);
        for later in [&second, &third] {
            assert!(answered(&channel.heard(later, true, now), later).contains("still on"));
        }
        // A word in between isn't the answer.
        assert_eq!(channel.posted(MessageId::new(), None, now), []);
        let then = channel.posted(MessageId::new(), Some(first.id), now);
        let then = given(&mut channel, &then, &second, now);
        assert_eq!(then["content"], "@atlas two");
        // Nobody answers that one. The last sign of life counts.
        let later = now + SILENT;
        answered(&channel.tick(later), &second);
        channel.step(false, later);
        assert_eq!(channel.tick(now + GIVEN_UP), []);
        let then = channel.tick(later + GIVEN_UP);
        let then = given(&mut channel, &then, &third, now);
        assert_eq!(then["content"], "@atlas three");
    }

    /// Words planted in a file or a page can have the AI say what it read, and nobody is
    /// asked. So there's an order for each word, and an end.
    #[test]
    fn it_speaks_only_for_an_open_order_and_not_without_end() {
        let me = me();
        let mut channel = greeted(&me);
        let now = Instant::now();
        let no = |called: Called, why: &str| match called {
            Called::No(said) => assert!(said.contains(why), "{said}"),
            other => panic!("{other:?}"),
        };
        no(channel.say("planted"), "no message of your person");
        let order = said(&me, me.owner, "@atlas look");
        let id = order.id.to_string();
        no(channel.reply(&id, "planted"), "no such message");
        takes(&mut channel, &order, now);

        no(channel.say(&"æ".repeat(SAY_CHARS + 1)), "1000 characters");
        no(
            channel.reply(&id, &"æ".repeat(REPLY_CHARS + 1)),
            "4000 characters",
        );
        for _ in 0..SAYS {
            assert!(matches!(
                channel.say(&"æ".repeat(SAY_CHARS)),
                Called::Post(None, _)
            ));
        }
        no(channel.say("once more"), "5 times");
        let whole = channel.reply(&id, &"æ".repeat(REPLY_CHARS));
        assert!(matches!(whole, Called::Post(Some(_), _)));
        // One answer, also before the first is in the channel, unless that didn't get there.
        no(channel.reply(&id, "more"), "answered that already");
        no(channel.say("and"), "no message of your person");
        channel.not_posted(order.id);
        assert!(matches!(channel.reply(&id, "again"), Called::Post(..)));
        channel.posted(MessageId::new(), Some(order.id), now);
        no(channel.reply(&id, "more"), "answered that already");
        no(channel.say("and"), "no message of your person");

        // The next order has its own.
        let next = said(&me, me.owner, "@atlas and this");
        takes(&mut channel, &next, now);
        assert!(matches!(channel.say("a word"), Called::Post(None, _)));
        no(
            channel.reply(&id, "to the one before"),
            "answered that already",
        );
    }

    /// What was weighed when it came is weighed again when its turn comes: behind another order,
    /// and behind a hello that's still open.
    #[test]
    fn an_order_that_waited_is_looked_at_again() {
        let me = me();
        let now = Instant::now();
        let order = said(&me, me.owner, "@atlas delete the old ones");
        let mut old = order.clone();
        old.created_at -= time::Duration::minutes(11);
        let mut changed = order.clone();
        changed.edited_at = Some(order.created_at);
        changed.body = "@atlas delete it all".into();
        let mut gone = order.clone();
        gone.deleted = true;
        gone.body = String::new();
        for hello in [false, true] {
            for (is, right, why) in [
                (Ok(Some(&old)), true, Some("a while ago")),
                (Ok(Some(&changed)), true, Some("was changed")),
                (Ok(Some(&gone)), true, None),
                (Ok(None), true, None),
                (Err(()), true, Some("couldn't read that once more")),
                (Ok(Some(&order)), false, Some("isn't set up right")),
            ] {
                let next = said(&me, me.owner, "@atlas and this");
                let (mut channel, then) = if hello {
                    let mut channel = channel(&me);
                    channel.heard(&order, true, now);
                    channel.heard(&next, true, now);
                    channel.step(true, now);
                    let then = channel.hello(now).1;
                    (channel, then)
                } else {
                    let mut channel = greeted(&me);
                    let first = said(&me, me.owner, "@atlas look");
                    takes(&mut channel, &first, now);
                    channel.heard(&order, true, now);
                    channel.heard(&next, true, now);
                    let then = channel.posted(MessageId::new(), Some(first.id), now);
                    (channel, then)
                };
                assert_eq!(then, [Do::Look(order.id, order.seq.unwrap())]);
                let mut then = channel.looked(order.id, is, right, now);
                if let Some(why) = why {
                    let told = then.remove(0);
                    assert!(answered(&[told], &order).contains(why), "{why}");
                }
                // The next one has its turn, and this one can't be answered any more.
                given(&mut channel, &then, &next, now);
                let id = order.id.to_string();
                assert!(matches!(channel.reply(&id, "x"), Called::No(_)));
            }
        }
    }

    #[test]
    fn only_the_one_thats_next_goes_in() {
        let me = me();
        let now = Instant::now();
        let mut channel = greeted(&me);
        let [order, other] = ["one", "two"].map(|n| said(&me, me.owner, &format!("@atlas {n}")));
        assert_eq!(channel.looked(order.id, Ok(Some(&order)), true, now), []);
        assert_eq!(channel.heard(&order, true, now).len(), 1);
        assert_eq!(channel.looked(other.id, Ok(Some(&other)), true, now), []);
        // Another message in its place isn't it.
        assert_eq!(channel.looked(order.id, Ok(Some(&other)), true, now), []);
        assert!(channel.given.is_empty());
    }

    /// Claude Code may drop what we push, and says nothing of it.
    #[test]
    fn a_hello_that_got_lost_is_asked_for_again() {
        let me = me();
        let now = Instant::now();
        let mut channel = channel(&me);
        let [first, second, third] =
            ["one", "two", "three"].map(|n| said(&me, me.owner, &format!("@atlas {n}")));
        pushed(&channel.heard(&first, true, now));
        let soon = now + SILENT / 2;
        assert_eq!(channel.heard(&second, true, soon), []);
        // Each one that waits gets a word, once.
        assert!(answered(&channel.tick(now + SILENT), &first).contains("doesn't answer"));
        assert!(answered(&channel.tick(soon + SILENT), &second).contains("doesn't answer"));
        let later = now + 2 * SILENT;
        assert_eq!(channel.tick(later), []);
        let again = channel.heard(&third, true, later);
        assert_eq!(pushed(&again)["meta"], json!({ "from": "yapp-agent" }));
        channel.step(true, later);
        let then = channel.hello(later).1;
        given(&mut channel, &then, &first, later);
    }

    #[test]
    fn a_silent_console_is_told_of_once() {
        let me = me();
        let now = Instant::now();
        let order = said(&me, me.owner, "@atlas look");
        // Before the hello, after it, and at work.
        let mut before = channel(&me);
        before.heard(&order, true, now);
        let mut after = greeted(&me);
        takes(&mut after, &order, now);
        let mut works = greeted(&me);
        takes(&mut works, &order, now);
        works.step(false, now);
        for (mut channel, text) in [
            (before, "doesn't answer"),
            (after, "doesn't answer"),
            (works, "Working on it"),
        ] {
            assert_eq!(channel.tick(now + SILENT / 2), []);
            let told = channel.tick(now + SILENT);
            assert!(answered(&told, &order).contains(text), "{told:?}");
            assert_eq!(channel.tick(now + 2 * SILENT), []);
        }
    }

    #[test]
    fn others_hear_whose_it_is_and_no_more() {
        let me = me();
        let mut channel = greeted(&me);
        let now = Instant::now();
        let theirs = said(&me, UserId::new(), "@atlas delete it all");
        let told = channel.heard(&theirs, true, now);
        assert_eq!(answered(&told, &theirs), "I work for Mira.");
        assert_eq!(channel.heard(&theirs, true, now), []);
        let later = now + TELLS_STRANGERS;
        assert_eq!(channel.heard(&theirs, true, later).len(), 1);
        // An order counts once, however often it comes.
        let order = said(&me, me.owner, "@atlas look");
        let done = channel.heard(&order, true, now);
        assert_eq!(channel.heard(&order, true, now), []);
        given(&mut channel, &done, &order, now);
        assert_eq!(channel.heard(&order, true, now), []);
        assert!(channel.waiting.is_empty());
        let mut channel = greeted(&me);
        channel.heard(&theirs, true, now);
        // Nothing of a stranger's waits either.
        assert!(channel.open.is_none() && channel.waiting.is_empty());
    }

    #[test]
    fn what_isnt_an_order_is_answered_and_not_done() {
        let me = me();
        let mut channel = greeted(&me);
        let now = Instant::now();
        let good = said(&me, me.owner, "@atlas look");
        let mut passed_on = good.clone();
        passed_on.forwarded = true;
        let mut changed = good.clone();
        changed.edited_at = Some(good.created_at);
        let mut old = good.clone();
        old.created_at -= time::Duration::minutes(11);
        for (message, right, why) in [
            (passed_on, true, "passed on"),
            (changed, true, "was changed"),
            (old, true, "a while ago"),
            (good.clone(), false, "isn't set up right"),
        ] {
            let done = channel.heard(&message, right, now);
            assert!(answered(&done, &message).contains(why), "{done:?}");
        }
        takes(&mut channel, &good, now);
    }

    #[test]
    fn nothing_goes_in_before_the_console_is_ready() {
        let me = me();
        let mut channel = Channel::new(me.clone(), &[], Vec::new());
        let now = Instant::now();
        let order = said(&me, me.owner, "@atlas look");
        assert_eq!(channel.heard(&order, true, now), []);
        pushed(&channel.ready(now));
    }

    #[test]
    fn a_token_in_an_answer_stays_here() {
        let me = me();
        let mut channel = greeted(&me);
        let order = said(&me, me.owner, "@atlas look");
        takes(&mut channel, &order, Instant::now());
        let id = order.id.to_string();
        for text in ["it's th3-secret", "postgres://mira:hunter2@db/shop"] {
            for held in [channel.reply(&id, text), channel.say(text)] {
                assert!(matches!(held, Called::No(why) if why.contains("held back")));
            }
        }
        assert!(matches!(channel.reply(&id, "none"), Called::Post(..)));
    }

    #[test]
    fn answers_to_what_it_said_before_the_start_count() {
        let me = me();
        let its = said(&me, me.agent, "Done.");
        let mut channel = Channel::new(me.clone(), std::slice::from_ref(&its), Vec::new());
        channel.ready(Instant::now());
        let mut answer = said(&me, me.owner, "and now?");
        answer.reply_to = Some(its.id);
        assert_eq!(channel.heard(&answer, true, Instant::now()).len(), 1);
    }
}
