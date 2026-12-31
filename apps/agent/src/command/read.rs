//! The part of the shell's language that's read here: words, quotes, variables, what comes between
//! commands, `for` over words that stand there, and what's written to a file. Everything else is
//! nothing: another command in the middle of one, patterns, `~`, a block, a `#`, a `!`, a `\` outside of
//! single quotes. **It's a list of what's read, and never one of what isn't:** a word is wholly in
//! quotes or wholly of a few signs, since a shell can take the two together for something else.

/// A word of a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word(pub Vec<Part>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text(String),
    /// What a variable of this name says. It stands in double quotes, so it stays one word.
    Named(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// A program and its words, and the files that what it says goes into.
    Run {
        words: Vec<Word>,
        into: Vec<Word>,
        fed: bool,
    },
    /// All of it once for each word.
    Each {
        name: String,
        of: Vec<Word>,
        all: Vec<Said>,
        fed: bool,
    },
}

impl Said {
    /// The command before says something to it.
    pub fn is_fed(&self) -> bool {
        match self {
            Said::Run { fed, .. } | Said::Each { fed, .. } => *fed,
        }
    }

    /// Whether parts of it run at once.
    pub fn has_a_pipe(&self) -> bool {
        let inside = match self {
            Said::Run { .. } => &[],
            Said::Each { all, .. } => all.as_slice(),
        };
        self.is_fed() || inside.iter().any(Said::has_a_pipe)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// And whether it stands there without any quotes.
    Word(Word, bool),
    /// What's said goes into the next word.
    Into,
    /// `;`: a command has to come before it.
    Then,
    /// The end of a line, which can be empty.
    Line,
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
    ("\n", Token::Line),
    (">>", Token::Into),
    (">", Token::Into),
];

/// These begin or end something of the shell's, or have it run what they're given.
const ITS_OWN: [&str; 42] = [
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
    "fc",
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

/// Signs that a word without quotes can begin with.
fn begins_a_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || "_./-".contains(c)
}

/// And those that can come after that.
fn is_in_a_word(c: char) -> bool {
    begins_a_word(c) || ",:@%+".contains(c)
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
        } else if let Some(after) = goes_nowhere(rest).filter(|_| has_a_command(&tokens)) {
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

/// Whether what comes next can belong to a command. One that only throws something away is none, and
/// zsh runs a `cat` for it, which waits.
fn has_a_command(tokens: &[Token]) -> bool {
    matches!(tokens.last(), Some(Token::Word(..)))
        && bare(&tokens[tokens.len() - 1..]) != Some("do")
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
    let (parts, bare, rest) = if let Some(inside) = text.strip_prefix('\'') {
        let (inside, rest) = inside.split_once('\'')?;
        is_shown(inside).then_some(())?;
        (vec![Part::Text(inside.to_owned())], false, rest)
    } else if let Some(inside) = text.strip_prefix('"') {
        let mut parts = Vec::new();
        let rest = quoted(inside, &mut parts)?;
        (parts, false, rest)
    } else {
        let end = match text.chars().next()? {
            // A test's, and only alone.
            '[' | ']' => 1,
            first if begins_a_word(first) => text.find(|c| !is_in_a_word(c)).unwrap_or(text.len()),
            _ => return None,
        };
        let (word, rest) = text.split_at(end);
        (vec![Part::Text(word.to_owned())], true, rest)
    };
    is_over(rest).then_some((Word(parts), bare, rest))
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
        parts.push(Part::Named(name));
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
    while let [Token::Line, after @ ..] = tokens {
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
            Some("for") => each(&rest[1..], fed)?,
            _ => run(rest, fed)?,
        };
        all.push(one);
        fed = after.first() == Some(&Token::Feeds);
        rest = match after {
            [Token::With | Token::Feeds, after @ ..] => {
                let after = after_empty_lines(after);
                (!after.is_empty() && bare(after) != Some("done")).then_some(after)?
            }
            [Token::Then, after @ ..] => after_empty_lines(after),
            [Token::Line, ..] | [] => after_empty_lines(after),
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
fn each(tokens: &[Token], fed: bool) -> Option<(Said, &[Token])> {
    let name = bare(tokens).filter(|name| may_be_a_loops(name))?;
    (bare(&tokens[1..]) == Some("in")).then_some(())?;
    let mut rest = &tokens[2..];
    let mut of = Vec::new();
    while let [Token::Word(word, _), after @ ..] = rest {
        of.push(word.clone());
        rest = after;
    }
    let [Token::Then | Token::Line, after @ ..] = rest else {
        return None;
    };
    let after = after_empty_lines(after);
    (bare(after) == Some("do")).then_some(())?;
    let (all, rest) = commands(&after[1..], true)?;
    (!all.is_empty() && bare(rest) == Some("done")).then_some(())?;
    let name = name.to_owned();
    let each = Said::Each { name, of, all, fed };
    Some((each, &rest[1..]))
}
