//! The part of the shell's language that's read here: words, quotes, variables, what comes between
//! commands, `for` over words that stand there, and what's written to a file. Everything else is
//! nothing: another command in the middle of one, patterns, `~`, a block, a `#`, a `!`, a `\` outside of
//! single quotes. **What a shell could read in another way than we do isn't read.**

/// A word of a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word(pub Vec<Part>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text(String),
    /// What a variable says.
    Named {
        name: String,
        quoted: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// A program and its words, and the files that what it says goes into.
    Run {
        words: Vec<Word>,
        into: Vec<Word>,
        /// The command before says something to it.
        fed: bool,
    },
    /// All of it once for each word.
    Each {
        name: String,
        of: Vec<Word>,
        all: Vec<Said>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// And whether it stands there without any quotes.
    Word(Word, bool),
    /// What's said goes into the next word.
    Into,
    /// `;` or the end of a line.
    Then,
    /// `&&` or `||`: a command has to come before and after it.
    With,
    /// `|`, the same.
    Feeds,
}

/// Between commands and words. The longer ones come first.
const SIGNS: [(&str, Token); 7] = [
    ("&&", Token::With),
    ("||", Token::With),
    ("|", Token::Feeds),
    (";", Token::Then),
    ("\n", Token::Then),
    (">>", Token::Into),
    (">", Token::Into),
];

/// These begin or end something of the shell's, or have it run what they're given.
const ITS_OWN: [&str; 41] = [
    "if",
    "then",
    "else",
    "elif",
    "fi",
    "for",
    "do",
    "done",
    "while",
    "until",
    "case",
    "esac",
    "select",
    "function",
    "in",
    "time",
    "coproc",
    "repeat",
    "foreach",
    "end",
    "eval",
    "source",
    ".",
    "exec",
    "builtin",
    "command",
    "noglob",
    "nocorrect",
    "alias",
    "set",
    "export",
    "typeset",
    "declare",
    "local",
    "trap",
    "unset",
    "setopt",
    "cd",
    "chdir",
    "pushd",
    "popd",
];

pub fn is_of_the_shell(program: &str) -> bool {
    ITS_OWN.contains(&program) || program.contains('=') || program == "]"
}

/// What `command` says. Nothing if some of it isn't of what we read.
pub fn read(command: &str) -> Option<Vec<Said>> {
    let tokens = tokens(command)?;
    let (all, rest) = commands(&tokens, false)?;
    (rest.is_empty() && !all.is_empty()).then_some(all)
}

/// Signs that mean nothing to a shell, wherever they stand in a word.
fn is_plain_sign(c: char) -> bool {
    c.is_ascii_alphanumeric() || "_./,:@%+-".contains(c)
}

/// Whether `text` is one word without quotes too.
pub fn is_plain(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_plain_sign)
}

/// Whether a word is over where `rest` begins.
fn is_over(rest: &str) -> bool {
    rest.is_empty() || rest.starts_with([' ', '\t', '\n', ';', '|', '&', '>'])
}

fn tokens(command: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut rest = command;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix([' ', '\t']) {
            rest = after;
        } else if let Some(after) = goes_nowhere(rest) {
            rest = after;
        } else if let Some((sign, token)) = SIGNS.iter().find(|(sign, _)| rest.starts_with(sign)) {
            rest = &rest[sign.len()..];
            // `;;` and `>|` are others.
            let is_another = matches!(*sign, ";") && rest.starts_with([';', '&', '|'])
                || matches!(*sign, ">" | ">>") && rest.starts_with(['|', '&', '!', '>']);
            (!is_another).then_some(())?;
            tokens.push(token.clone());
        } else {
            let (word, bare, after) = word(rest)?;
            // `2>` and the like say which of two ways out is meant.
            (!after.starts_with('>')).then_some(())?;
            tokens.push(Token::Word(word, bare));
            rest = after;
        }
    }
    Some(tokens)
}

/// What comes after words that nobody keeps, if `rest` begins by throwing some away.
fn goes_nowhere(rest: &str) -> Option<&str> {
    let signs = [
        "2>/dev/null",
        "2> /dev/null",
        ">/dev/null",
        "> /dev/null",
        "2>&1",
    ];
    let after = signs.iter().find_map(|sign| rest.strip_prefix(sign))?;
    is_over(after).then_some(after)
}

/// The word that `text` begins with, whether it has no quotes, and what comes after it.
fn word(text: &str) -> Option<(Word, bool, &str)> {
    let mut parts: Vec<Part> = Vec::new();
    let mut bare = true;
    let mut rest = text;
    while !is_over(rest) {
        if let Some(inside) = rest.strip_prefix('\'') {
            let (inside, after) = inside.split_once('\'')?;
            // A setting of zsh reads two of them as one sign.
            (!after.starts_with('\'') && is_shown(inside)).then_some(())?;
            bare = false;
            parts.push(Part::Text(inside.to_owned()));
            rest = after;
        } else if let Some(inside) = rest.strip_prefix('"') {
            bare = false;
            rest = quoted(inside, &mut parts)?;
        } else if let Some(name) = rest.strip_prefix('$') {
            let (name, after) = named(name)?;
            bare = false;
            parts.push(Part::Named {
                name,
                quoted: false,
            });
            rest = after;
        } else {
            let whole = rest.split([' ', '\t', '\n', ';']).next();
            let end = match whole {
                // Alone they're a test's.
                Some(one @ ("[" | "]" | "=" | "!=")) if parts.is_empty() => one.len(),
                _ => {
                    let end = rest.find(|c| !is_plain_sign(c) && c != '=');
                    let end = end.unwrap_or(rest.len());
                    // zsh takes a word that begins with `=` for a program's place.
                    let is_a_place = parts.is_empty() && rest.starts_with('=');
                    (end > 0 && !is_a_place).then_some(end)?
                }
            };
            parts.push(Part::Text(rest[..end].to_owned()));
            rest = &rest[end..];
        }
    }
    (!parts.is_empty()).then_some((Word(parts), bare, rest))
}

/// What's in double quotes, and after them.
fn quoted<'a>(text: &'a str, parts: &mut Vec<Part>) -> Option<&'a str> {
    let mut rest = text;
    loop {
        let (before, sign) = rest.split_at(rest.find(['"', '$', '`', '\\', '!'])?);
        is_shown(before).then_some(())?;
        // Also if there's nothing in them: it's a word all the same.
        parts.push(Part::Text(before.to_owned()));
        if let Some(after) = sign.strip_prefix('"') {
            return Some(after);
        }
        let (name, after) = named(sign.strip_prefix('$')?)?;
        parts.push(Part::Named { name, quoted: true });
        rest = after;
    }
}

/// `name` or `{name}`, and what comes after. zsh reads `[` and `:` there as a part of it.
fn named(text: &str) -> Option<(String, &str)> {
    let end = |text: &str| text.find(|c: char| !c.is_ascii_alphanumeric() && c != '_');
    let (name, after) = match text.strip_prefix('{') {
        Some(text) => text.split_once('}')?,
        None => text.split_at(end(text).unwrap_or(text.len())),
    };
    let is_a_name = end(name).is_none() && name.starts_with(|c: char| c.is_ascii_alphabetic());
    let goes_on = is_over(after) || after.starts_with(['"', '/', '.', '-', ',']);
    (is_a_name && goes_on).then(|| (name.to_owned(), after))
}

/// No sign that steers a terminal or a line.
fn is_shown(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
}

/// The word that comes first, if it has no quotes.
fn bare(tokens: &[Token]) -> Option<&str> {
    match tokens.first()? {
        Token::Word(Word(parts), true) => match parts.as_slice() {
            [Part::Text(text)] => Some(text),
            _ => None,
        },
        _ => None,
    }
}

fn after_empty_lines(mut tokens: &[Token]) -> &[Token] {
    while let [Token::Then, after @ ..] = tokens {
        tokens = after;
    }
    tokens
}

/// The commands up to the end, or up to the `done` of a loop, and what comes after them.
fn commands(tokens: &[Token], in_a_loop: bool) -> Option<(Vec<Said>, &[Token])> {
    let mut all = Vec::new();
    let mut rest = after_empty_lines(tokens);
    let mut fed = false;
    while !rest.is_empty() && !(in_a_loop && bare(rest) == Some("done")) {
        let (one, after) = match bare(rest) {
            Some("for") => each(&rest[1..])?,
            _ => run(rest, fed)?,
        };
        all.push(one);
        fed = after.first() == Some(&Token::Feeds);
        rest = match after {
            [Token::With | Token::Feeds, after @ ..] => {
                let after = after_empty_lines(after);
                (!after.is_empty() && bare(after) != Some("done")).then_some(after)?
            }
            [Token::Then, ..] | [] => after_empty_lines(after),
            _ => return None,
        };
    }
    Some((all, rest))
}

fn run(tokens: &[Token], fed: bool) -> Option<(Said, &[Token])> {
    let (mut words, mut into) = (Vec::new(), Vec::new());
    let mut rest = tokens;
    loop {
        rest = match rest {
            [Token::Word(word, _), after @ ..] => {
                words.push(word.clone());
                after
            }
            [Token::Into, Token::Word(word, _), after @ ..] => {
                into.push(word.clone());
                after
            }
            [Token::Into, ..] => return None,
            _ => break,
        };
    }
    (!words.is_empty()).then_some((Said::Run { words, into, fed }, rest))
}

/// A name that no shell gives a meaning of its own. zsh has many, `path` among them.
fn may_be_a_loops(name: &str) -> bool {
    let is_a_letter = name.len() == 1 && name.starts_with(|c: char| c.is_ascii_lowercase());
    is_a_letter || ["file", "name", "dir", "item", "page"].contains(&name)
}

/// What comes after `for`.
fn each(tokens: &[Token]) -> Option<(Said, &[Token])> {
    let name = bare(tokens).filter(|name| may_be_a_loops(name))?;
    (bare(&tokens[1..]) == Some("in")).then_some(())?;
    let mut rest = &tokens[2..];
    let mut of = Vec::new();
    while let [Token::Word(word, _), after @ ..] = rest {
        of.push(word.clone());
        rest = after;
    }
    let [Token::Then, after @ ..] = rest else {
        return None;
    };
    let after = after_empty_lines(after);
    (bare(after) == Some("do")).then_some(())?;
    let (all, rest) = commands(&after[1..], true)?;
    (!all.is_empty() && bare(rest) == Some("done")).then_some(())?;
    let name = name.to_owned();
    Some((Said::Each { name, of, all }, &rest[1..]))
}
