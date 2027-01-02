//! What the row over the chat says of the games people play there, and what can be pressed
//! on it: words alone, made from who plays what.

use yapp_client_core::GameStop;
use yapp_domain::{GameId, UserId};

use super::ended;
use super::showing::shortened;
use crate::room_row::all_of;

/// How it goes with your own board in one of the channel's games.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Yours {
    OnItsWay,
    /// In a window of its own, as for everyone now.
    Open,
    /// In YAPP, and not large.
    PutAway,
    /// In a window of its own, out of YAPP's.
    PoppedOut,
    /// You play it there on another of your devices.
    Elsewhere,
    Stopped(GameStop),
}

/// Whether you could play it too.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Joining {
    Can,
    /// Not, and why, unless that's said elsewhere already.
    Cannot(Option<String>),
}

/// Someone who plays, by name.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Player {
    pub id: UserId,
    pub name: String,
    /// How it goes, if their game says so.
    pub score: Option<String>,
}

/// One game in the channel.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Line {
    pub game: GameId,
    pub name: String,
    /// Everyone but you, the first to start first.
    pub others: Vec<Player>,
    pub yours: Option<Yours>,
    /// How it goes for you, if your game says so.
    pub your_score: Option<String>,
    /// Yours can't talk to the others': too many games go on at the server.
    pub no_room: bool,
    /// Whether its program knows you here, if it has one.
    pub knows_you: Option<bool>,
    pub joining: Joining,
}

const NO_ROOM: &str = "Too many games are going on. YAPP tries again soon";
/// So many people's scores are told; of more it's said how many there are.
const SCORES: usize = 3;

/// Quotes, and the dots that could pass for the one between two people.
const ENDS_A_QUOTE: &str = "\"“”„‟«»‹›❝❞❠⹂〝〞〟＂🙶🙷🙸″‴⁗‶‷〃ʺ˝ˮ״\u{5f2}·•●∙⋅‧・･ꞏ⸱᛫\u{387}\u{1427}";
/// Two of these side by side look like a quote.
const HALF_A_QUOTE: &str = "'‘’‚‛′‵ʹʼ`´❛❜＇";

/// `text`, with a left-to-right mark on each side if anything in it is written from right to left:
/// signs and numbers beside it, which are ours or somebody else's, would turn round with it
/// otherwise. Not the marks that are made for this (U+2068 and U+2069): Windows doesn't heed them.
fn by_itself(text: String) -> String {
    let from_the_right = |c: char| {
        matches!(
            c,
            '\u{590}'..='\u{8ff}'
                | '\u{fb1d}'..='\u{fdff}'
                | '\u{fe70}'..='\u{fefc}'
                | '\u{10800}'..='\u{10fff}'
                | '\u{1e800}'..='\u{1efff}'
        )
    };
    match text.chars().any(from_the_right) {
        true => format!("\u{200e}{text}\u{200e}"),
        false => text,
    }
}

/// What a game says, less all that looks like the end of its quote or like what stands between
/// two people's: it can't go on as somebody else's, or as YAPP's.
fn without_quotes(score: &str) -> String {
    let half = |c: Option<&char>| c.is_some_and(|c| HALF_A_QUOTE.contains(*c));
    let chars: Vec<char> = score.chars().collect();
    let mut plain = String::with_capacity(score.len());
    for (i, c) in chars.iter().enumerate() {
        let before = i.checked_sub(1).and_then(|i| chars.get(i));
        let pair = half(Some(c)) && (half(before) || half(chars.get(i + 1)));
        // An accent without a letter under it: two strokes high up, for one.
        let alone = ('\u{300}'..='\u{36f}').contains(c)
            && plain.chars().last().is_none_or(char::is_whitespace);
        // A space, so that what stood on either side doesn't become one word or number.
        plain.push(if pair || alone || ENDS_A_QUOTE.contains(*c) {
            ' '
        } else {
            *c
        });
    }
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What can be pressed for a game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    PlayToo,
    /// Here, and no more on your other device.
    PlayHere,
    PlayAgain,
    /// Bring its window to the front.
    Show,
    /// From its own window back into YAPP.
    PutBack,
    /// Close the game, open or on its way.
    Stop,
    Leave,
    /// Put away that it stopped.
    Close,
    /// Say yes to its program after all.
    LetKnow,
    /// Take that back.
    Forget,
}

impl Act {
    pub fn label(self) -> &'static str {
        match self {
            Act::PlayToo => "Play too",
            Act::PlayHere => "Play here",
            Act::PlayAgain => "Play again",
            Act::Show => "Show",
            Act::PutBack => "Put back",
            Act::Stop => "Stop",
            Act::Leave => "Leave",
            Act::Close => "Close",
            Act::LetKnow => "Let it know me…",
            Act::Forget => super::knowing::FORGET,
        }
    }

    /// The same said of `game`: in the list, and by a screen reader.
    pub fn of(self, game: &str) -> String {
        match self {
            Act::PlayToo => format!("Play {game} too"),
            Act::PlayHere => format!("Play {game} here"),
            Act::PlayAgain => format!("Play {game} again"),
            Act::PutBack => format!("Put {game} back"),
            Act::Show | Act::Stop | Act::Leave | Act::Close => format!("{} {game}", self.label()),
            Act::LetKnow => format!("Let {game} know me…"),
            Act::Forget => self.label().to_owned(),
        }
    }
}

impl Line {
    /// Whether you're among those who play it.
    fn you_play(&self) -> bool {
        use Yours::{Elsewhere, Open, PoppedOut, PutAway};
        matches!(self.yours, Some(Open | PutAway | PoppedOut | Elsewhere))
    }

    /// Everyone who plays it, their names short enough that the rest of the sentence is seen.
    fn names(&self) -> Vec<String> {
        let others = self.others.iter().map(|p| by_itself(shortened(&p.name)));
        (self.you_play().then(|| "You".to_owned()))
            .into_iter()
            .chain(others)
            .collect()
    }

    /// "Ada and Bo are playing".
    fn who_plays(&self) -> String {
        let names = self.names();
        match names.as_slice() {
            [one] if !self.you_play() => format!("{one} is playing"),
            names => format!("{} are playing", all_of(names)),
        }
    }

    /// How it goes, as the game's word and not YAPP's: `Lantern says “4 of 6 tries”`, and whose
    /// it is where several play.
    fn goes(&self) -> Option<String> {
        let quoted = |score: &String| {
            let plain = without_quotes(score);
            (!plain.is_empty()).then(|| format!("“{}”", by_itself(plain)))
        };
        let yours = self.your_score.as_ref().filter(|_| self.you_play());
        let others = self.others.iter();
        let others =
            others.filter_map(|p| Some((by_itself(shortened(&p.name)), p.score.as_ref()?)));
        let all: Vec<String> = (yours.map(|score| ("You".to_owned(), score)).into_iter())
            .chain(others)
            .filter_map(|(who, score)| Some(format!("{who} {}", quoted(score)?)))
            .collect();
        let players = self.others.len() + usize::from(self.you_play());
        if let (1, Some(only)) = (
            players,
            yours.or_else(|| self.others.first()?.score.as_ref()),
        ) {
            return quoted(only).map(|only| format!("{} says {only}", self.name));
        }
        let told = all.get(..SCORES).unwrap_or(&all).join(" · ");
        match all.len().saturating_sub(SCORES) {
            _ if all.is_empty() => None,
            0 => Some(format!("{} says: {told}", self.name)),
            more => Some(format!("{} says: {told} · {more} more", self.name)),
        }
    }

    pub fn words(&self) -> String {
        match self.yours {
            Some(Yours::OnItsWay) => format!("Getting {}…", self.name),
            Some(Yours::Stopped(stop)) => ended(&self.name, stop),
            Some(Yours::Open | Yours::PutAway | Yours::PoppedOut | Yours::Elsewhere) | None => {
                format!("{} {}", self.who_plays(), self.name)
            }
        }
    }

    /// The same where there's little room, the game first.
    pub fn short_words(&self) -> String {
        match self.yours {
            Some(Yours::OnItsWay) => self.words(),
            // Why is in the list.
            Some(Yours::Stopped(_)) => format!("{} stopped", self.name),
            Some(Yours::Open | Yours::PutAway | Yours::PoppedOut | Yours::Elsewhere) | None => {
                format!("{}: {}", self.name, all_of(&self.names()))
            }
        }
    }

    /// The second line: how it goes, and where your own is or why you can't play.
    pub fn under(&self) -> Option<String> {
        if let Some(Yours::OnItsWay | Yours::Stopped(_)) = self.yours {
            return None;
        }
        let parts = match self.no_room {
            true => [self.place(), self.goes()],
            false => [self.goes(), self.place()],
        };
        let parts: Vec<String> = parts.into_iter().flatten().collect();
        (!parts.is_empty()).then(|| parts.join(" · "))
    }

    /// Where your own is, or why you can't play.
    fn place(&self) -> Option<String> {
        match (self.yours, &self.joining) {
            (Some(Yours::Open | Yours::PoppedOut | Yours::PutAway), _) if self.no_room => {
                Some(NO_ROOM.to_owned())
            }
            (Some(Yours::Open | Yours::PoppedOut), _) => Some("In its own window".to_owned()),
            (Some(Yours::PutAway), _) => Some("Put away".to_owned()),
            (Some(Yours::OnItsWay | Yours::Stopped(_)), _) => None,
            (_, Joining::Cannot(Some(why))) => Some(why.clone()),
            (Some(Yours::Elsewhere), _) => Some("On another of your devices".to_owned()),
            (None, _) => None,
        }
    }

    pub fn acts(&self) -> &'static [Act] {
        match (self.yours, &self.joining) {
            (Some(Yours::OnItsWay), _) => &[Act::Stop],
            (Some(Yours::Open | Yours::PutAway), _) => &[Act::Show, Act::Leave],
            (Some(Yours::PoppedOut), _) => &[Act::Show, Act::PutBack, Act::Leave],
            (Some(Yours::Stopped(_)), Joining::Can) => &[Act::PlayAgain, Act::Close],
            (Some(Yours::Stopped(_)), Joining::Cannot(_)) => &[Act::Close],
            (Some(Yours::Elsewhere), Joining::Can) => &[Act::PlayHere],
            (None, Joining::Can) => &[Act::PlayToo],
            (Some(Yours::Elsewhere) | None, Joining::Cannot(_)) => &[],
        }
    }

    /// What's only in the list, while you play it: who you are to its program.
    pub fn more(&self) -> Option<Act> {
        match (self.you_play(), self.knows_you?) {
            (true, true) => Some(Act::Forget),
            (true, false) => Some(Act::LetKnow),
            (false, _) => None,
        }
    }

    /// What its line in the list says under what it does.
    pub fn in_list(&self) -> String {
        let why = match (self.yours, &self.joining) {
            (Some(Yours::OnItsWay | Yours::Stopped(_)), _) => return self.words(),
            (Some(Yours::Open | Yours::PoppedOut | Yours::PutAway), _) if self.no_room => {
                Some(NO_ROOM.to_owned())
            }
            (_, Joining::Cannot(why)) => why.clone(),
            _ => None,
        };
        let parts = [Some(self.who_plays()), why, self.goes()];
        parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
    }

    /// Said once by a screen reader, as somebody starts it.
    pub fn started(&self) -> String {
        match self.acts() {
            [] => format!("{}.", self.words()),
            [act, ..] => format!("{}. {}, button", self.words(), act.label()),
        }
    }
}

/// A button of the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Button {
    Do(GameId, Act),
    /// Opens the list of all there is to do.
    List,
}

/// The row itself.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Says {
    pub words: String,
    pub under: Option<String>,
    /// Whose faces go before the words.
    pub faces: Vec<UserId>,
    pub buttons: Vec<(Button, String)>,
}

/// What the row says of `lines`, yours first; nothing where nobody plays. `narrow`: there's
/// room for the words and one button.
pub(super) fn says(lines: &[Line], narrow: bool) -> Option<Says> {
    let (first, more) = lines.split_first()?;
    let list = |label: String| (Button::List, label);
    let do_it = |act: &Act| (Button::Do(first.game, *act), act.label().to_owned());
    if first.yours.is_none() && !more.is_empty() {
        let names: Vec<String> = lines.iter().map(|l| l.name.clone()).collect();
        return Some(Says {
            words: format!("{} games here", lines.len()),
            under: (!narrow).then(|| all_of(&names)),
            faces: Vec::new(),
            buttons: vec![list("Show".to_owned())],
        });
    }
    let acts = first.acts();
    if narrow {
        let buttons = match (acts, more) {
            ([], []) if first.more().is_none() => Vec::new(),
            ([act], []) if first.more().is_none() => vec![do_it(act)],
            // The rest is in the list, and so is this one.
            _ => vec![list("Show".to_owned())],
        };
        return Some(Says {
            words: first.short_words(),
            under: None,
            faces: Vec::new(),
            buttons,
        });
    }
    let more = match more {
        [] => first.more().map(|_| list("More".to_owned())),
        more => Some(list(format!("{} more", more.len()))),
    };
    // Of one that isn't open here, the words are about it and not about people.
    let faces: &[Player] = match first.yours {
        Some(Yours::OnItsWay | Yours::Stopped(_)) => &[],
        Some(Yours::Open | Yours::PutAway | Yours::PoppedOut | Yours::Elsewhere) | None => {
            &first.others
        }
    };
    Some(Says {
        words: first.words(),
        under: first.under(),
        faces: faces.iter().map(|p| p.id).collect(),
        buttons: acts.iter().map(do_it).chain(more).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(name: &str, others: &[&str], yours: Option<Yours>) -> Line {
        let player = |name: &&str| Player {
            id: UserId::new(),
            name: (*name).to_owned(),
            score: None,
        };
        Line {
            game: GameId::new(),
            name: name.to_owned(),
            others: others.iter().map(player).collect(),
            yours,
            your_score: None,
            no_room: false,
            knows_you: None,
            joining: Joining::Can,
        }
    }

    /// The row's words, its second line and its buttons.
    fn row(lines: &[Line], narrow: bool) -> (String, Option<String>, Vec<String>) {
        let says = says(lines, narrow).unwrap();
        let buttons = says.buttons.into_iter().map(|(_, label)| label);
        (says.words, says.under, buttons.collect())
    }

    fn wide(lines: &[Line]) -> (String, Option<String>, Vec<String>) {
        row(lines, false)
    }

    fn is(words: &str, under: &str, buttons: &[&str]) -> (String, Option<String>, Vec<String>) {
        (
            words.to_owned(),
            (!under.is_empty()).then(|| under.to_owned()),
            buttons.iter().map(|b| (*b).to_owned()).collect(),
        )
    }

    #[test]
    fn nobody_playing_is_no_row() {
        assert_eq!(says(&[], false), None);
        assert_eq!(says(&[], true), None);
    }

    #[test]
    fn who_plays_is_named_and_more_are_counted() {
        let ada = line("Lantern", &["Ada"], None);
        assert_eq!(
            wide(&[ada]),
            is("Ada is playing Lantern", "", &["Play too"])
        );
        let two = line("Lantern", &["Ada", "Bo"], None);
        let said = is("Ada and Bo are playing Lantern", "", &["Play too"]);
        assert_eq!(wide(&[two]), said);
        let many = line(
            "Lantern",
            &["Ada", "Bo", "Mira", "Cy", "Di", "Eve", "Flo"],
            None,
        );
        let said = "Ada, Bo, Mira and 4 others are playing Lantern";
        assert_eq!(wide(&[many]), is(said, "", &["Play too"]));
    }

    /// Names are anyone's to choose.
    #[test]
    fn a_name_never_turns_the_sentence_round() {
        let you = line("Lantern", &["You"], None);
        assert_eq!(wide(std::slice::from_ref(&you)).0, "You is playing Lantern");
        assert_eq!(you.in_list(), "You is playing");
        let yours = line("Lantern", &[], Some(Yours::Elsewhere));
        assert_eq!(yours.in_list(), "You are playing");
        let long = format!("Ada {}", "a".repeat(60));
        let long = line("Lantern", &[&long], None);
        let said = "Ada aaaaaaaaaaaaaaaaaaa… is playing Lantern";
        assert_eq!(wide(&[long]).0, said);
    }

    #[test]
    fn yours_says_where_it_is_and_how_to_leave_it() {
        let yours = line("Lantern", &["Bo"], Some(Yours::Open));
        let said = is(
            "You and Bo are playing Lantern",
            "In its own window",
            &["Show", "Leave"],
        );
        assert_eq!(wide(&[yours]), said);
        let alone = line("Lantern", &[], Some(Yours::Open));
        assert_eq!(wide(&[alone]).0, "You are playing Lantern");
        let coming = line("Lantern", &["Bo"], Some(Yours::OnItsWay));
        assert_eq!(wide(&[coming]), is("Getting Lantern…", "", &["Stop"]));
        let there = line("Lantern", &["Bo"], Some(Yours::Elsewhere));
        let said = is(
            "You and Bo are playing Lantern",
            "On another of your devices",
            &["Play here"],
        );
        assert_eq!(wide(&[there]), said);
    }

    /// Each of `others` with what their game says.
    fn going(others: &[(&str, &str)]) -> Line {
        let names: Vec<&str> = others.iter().map(|(name, _)| *name).collect();
        let mut line = line("Lantern", &names, None);
        for (player, (_, score)) in line.others.iter_mut().zip(others) {
            player.score = (!score.is_empty()).then(|| (*score).to_owned());
        }
        line
    }

    #[test]
    fn how_it_goes_is_the_games_word() {
        let under = |line: &Line| line.under().unwrap_or_default();
        let mut ada = going(&[("Ada", "4 of 6 tries")]);
        assert_eq!(under(&ada), "Lantern says “4 of 6 tries”");
        let list = "Ada is playing · Lantern says “4 of 6 tries”";
        assert_eq!(ada.in_list(), list);
        assert_eq!(ada.started(), "Ada is playing Lantern. Play too, button");
        let narrow = row(std::slice::from_ref(&ada), true);
        assert_eq!(narrow, is("Lantern: Ada", "", &["Play too"]));
        ada.joining = Joining::Cannot(Some("Games need macOS 15 or newer".into()));
        let said = "Lantern says “4 of 6 tries” · Games need macOS 15 or newer";
        assert_eq!(under(&ada), said);

        let mut yours = going(&[("Bo", "120 points")]);
        yours.your_score = Some("90 points".to_owned());
        assert_eq!(under(&yours), "Lantern says “120 points”", "you don't play");
        yours.yours = Some(Yours::Open);
        let said = "Lantern says: You “90 points” · Bo “120 points”";
        assert_eq!(under(&yours), format!("{said} · In its own window"));
        yours.no_room = true;
        assert_eq!(under(&yours), format!("{NO_ROOM} · {said}"));
        for over in [Yours::OnItsWay, Yours::Stopped(GameStop::Crashed)] {
            yours.yours = Some(over);
            assert_eq!(yours.under(), None);
            assert_eq!(yours.in_list(), yours.words());
        }
    }

    #[test]
    fn of_several_only_some_may_say_it_and_only_a_few_are_told() {
        let one = going(&[("Ada", ""), ("Bo", "3")]);
        assert_eq!(one.under().as_deref(), Some("Lantern says: Bo “3”"));
        let many = going(&[("Ada", "1"), ("Bo", "2"), ("Mira", "3"), ("Cy", "4")]);
        let said = "Lantern says: Ada “1” · Bo “2” · Mira “3” · 1 more";
        assert_eq!(many.under().as_deref(), Some(said));
    }

    /// The text is whatever the page chose.
    #[test]
    fn a_score_never_speaks_for_somebody_else() {
        let goes = |score: &str| going(&[("Ada", score), ("Bo", "2")]).under().unwrap();
        for (open, close, dot) in [
            ("“", "”", "·"),
            ("\"", "\"", "•"),
            ("❝", "❞", "∙"),
            ("〝", "〞", "・"),
            ("＂", "״", "⋅"),
            ("🙶", "🙷", "‧"),
            ("‘‘", "’’", "･"),
            ("″", "‟", "●"),
            ("›", "ײ", "ᐧ"),
            ("‹", " \u{30b}", "·"),
            ("", "\"\u{30b}", "·"),
        ] {
            let said = goes(&format!("1{close} {dot} Bo {open}99"));
            assert_eq!(said, "Lantern says: Ada “1 Bo 99” · Bo “2”");
        }
        // A number doesn't become another one, and a word keeps its apostrophe.
        assert_eq!(goes("1·2"), "Lantern says: Ada “1 2” · Bo “2”");
        let plain = "Ada’s 5' of 3:1";
        assert_eq!(goes(plain), format!("Lantern says: Ada “{plain}” · Bo “2”"));
        assert_eq!(
            goes("Erdo\u{30b}s"),
            "Lantern says: Ada “Erdo\u{30b}s” · Bo “2”"
        );
        // Nothing left is nothing said.
        assert_eq!(goes("”·“"), "Lantern says: Bo “2”");
        let mut alone = going(&[("Ada", "\"\"")]);
        assert_eq!(alone.under(), None);
        alone.others[0].score = Some("“won”".to_owned());
        assert_eq!(alone.under().as_deref(), Some("Lantern says “won”"));
    }

    /// Two in Hebrew beside each other, with nothing between them that goes the other way, would
    /// otherwise be read as one: the first one's words last.
    #[test]
    fn what_goes_from_right_to_left_turns_nothing_beside_it() {
        let two = going(&[("נועה", "שלב 3"), ("דן", "12")]);
        let said =
            "Lantern says: \u{200e}נועה\u{200e} “\u{200e}שלב 3\u{200e}” · \u{200e}דן\u{200e} “12”";
        assert_eq!(two.under().as_deref(), Some(said));
        let who = "\u{200e}נועה\u{200e} and \u{200e}דן\u{200e} are playing Lantern";
        assert_eq!(two.words(), who);
    }

    #[test]
    fn no_room_at_the_server_is_said_of_the_game_you_play() {
        let mut yours = line("Lantern", &["Bo"], Some(Yours::Open));
        yours.no_room = true;
        let said = "Too many games are going on. YAPP tries again soon";
        assert_eq!(yours.under().as_deref(), Some(said));
        let list = format!("You and Bo are playing · {said}");
        assert_eq!(yours.in_list(), list, "where the row has no room for it");
        yours.yours = None;
        assert_eq!(yours.under(), None);
    }

    #[test]
    fn one_that_stopped_says_why() {
        let stopped = |stop| wide(&[line("Lantern", &["Bo"], Some(Yours::Stopped(stop)))]);
        let buttons = ["Play again", "Close"];
        let crashed = is("Lantern stopped by itself", "", &buttons);
        assert_eq!(stopped(GameStop::Crashed), crashed);
        let big = is("Lantern stopped, as it took too much memory", "", &buttons);
        assert_eq!(stopped(GameStop::TooBig), big);
    }

    #[test]
    fn faces_stand_only_beside_words_about_people() {
        let faces = |yours| {
            let line = line("Lantern", &["Bo"], yours);
            says(&[line], false).unwrap().faces.len()
        };
        assert_eq!((faces(None), faces(Some(Yours::Open))), (1, 1));
        assert_eq!(faces(Some(Yours::OnItsWay)), 0);
        assert_eq!(faces(Some(Yours::Stopped(GameStop::Crashed))), 0);
    }

    #[test]
    fn several_games_are_counted_and_yours_comes_first() {
        let all = [
            line("Lantern", &["Ada"], None),
            line("2048", &["Bo"], None),
            line("Pong", &["Mira"], None),
        ];
        let said = is("3 games here", "Lantern, 2048 and Pong", &["Show"]);
        assert_eq!(wide(&all), said);
        let mut with_yours = all;
        with_yours[0].yours = Some(Yours::Open);
        let said = is(
            "You and Ada are playing Lantern",
            "In its own window",
            &["Show", "Leave", "2 more"],
        );
        assert_eq!(wide(&with_yours), said);
    }

    #[test]
    fn who_cant_play_sees_why_and_no_button() {
        let mut there = line("Lantern", &["Ada"], None);
        there.joining = Joining::Cannot(Some("Games run on Macs for now".into()));
        let said = is("Ada is playing Lantern", "Games run on Macs for now", &[]);
        assert_eq!(wide(&[there.clone()]), said);
        assert_eq!(there.started(), "Ada is playing Lantern.");
        there.joining = Joining::Cannot(None);
        assert_eq!(wide(&[there]), is("Ada is playing Lantern", "", &[]));
    }

    #[test]
    fn with_little_room_the_game_comes_first_and_one_button_is_left() {
        let narrow = |line: &Line| row(std::slice::from_ref(line), true);
        let two = line("Lantern", &["Ada", "Bo"], None);
        assert_eq!(narrow(&two), is("Lantern: Ada and Bo", "", &["Play too"]));
        let yours = line("Lantern", &["Bo"], Some(Yours::Open));
        assert_eq!(narrow(&yours), is("Lantern: You and Bo", "", &["Show"]));
        assert_eq!(
            says(std::slice::from_ref(&yours), true).unwrap().buttons[0].0,
            Button::List
        );
        let coming = line("Lantern", &[], Some(Yours::OnItsWay));
        assert_eq!(narrow(&coming), is("Getting Lantern…", "", &["Stop"]));
        let stopped = line("Lantern", &["Bo"], Some(Yours::Stopped(GameStop::TooBig)));
        assert_eq!(narrow(&stopped), is("Lantern stopped", "", &["Show"]));
        let why = "Lantern stopped, as it took too much memory";
        assert_eq!(stopped.in_list(), why);
        assert_eq!(
            row(&[two.clone(), yours], true),
            is("2 games here", "", &["Show"])
        );
    }

    #[test]
    fn a_start_is_said_with_its_button() {
        let ada = line("Lantern", &["Ada"], None);
        assert_eq!(ada.started(), "Ada is playing Lantern. Play too, button");
    }

    #[test]
    fn in_the_list_each_line_says_what_it_does() {
        let two = line("Lantern", &["Ada", "Bo"], None);
        assert_eq!(two.in_list(), "Ada and Bo are playing");
        assert_eq!(Act::PlayToo.of("Lantern"), "Play Lantern too");
        assert_eq!(Act::Leave.of("Lantern"), "Leave Lantern");
    }
}
