//! The made-up place: who is in it, what computers it has, and what was said.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Who {
    Atlas,
    Bolt,
    Reviewer,
    Claude,
    Codex,
    Gemini,
}

pub const AGENTS: [Who; 6] = {
    use Who::*;
    [Atlas, Bolt, Reviewer, Claude, Codex, Gemini]
};

impl Who {
    pub fn name(self) -> &'static str {
        [
            "Atlas",
            "Bolt",
            "Reviewer",
            "Claude Code",
            "Codex",
            "Gemini",
        ][self as usize]
    }

    pub fn about(self) -> &'static str {
        match self {
            Who::Atlas => "The community's own agent",
            Who::Bolt => "Good with servers and tests",
            Who::Reviewer => "Reads what others changed",
            _ => "On your computer, with the plan you have",
        }
    }

    /// Who helps, when a job is for two.
    pub fn helper(self) -> Who {
        match self {
            Who::Bolt => Who::Atlas,
            _ => Who::Bolt,
        }
    }
}

pub struct Computer {
    pub name: &'static str,
    /// "the Mac mini", as it's said in a sentence.
    pub the: &'static str,
    pub about: &'static str,
    pub icon: &'static str,
    pub awake: bool,
}

pub const MAC: usize = 0;
pub const LINUX: usize = 1;
pub const ROBIN: usize = 2;

pub const COMPUTERS: [Computer; 3] = [
    Computer {
        name: "Mac mini",
        the: "the Mac mini",
        about: "Builds iPhone and Mac apps",
        icon: "mini",
        awake: true,
    },
    Computer {
        name: "Linux server",
        the: "the Linux server",
        about: "Always on, good for servers and tests",
        icon: "server",
        awake: true,
    },
    Computer {
        name: "Robin's PC",
        the: "Robin's PC",
        about: "Fast graphics card. Robin says yes first",
        icon: "tower",
        awake: false,
    },
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Ask,
    Plan,
    Build,
}

pub const MODES: [Mode; 3] = [Mode::Ask, Mode::Plan, Mode::Build];

impl Mode {
    pub fn name(self) -> &'static str {
        ["Ask", "Plan", "Build"][self as usize]
    }

    /// What stands in the field to begin with.
    pub fn sample(self) -> &'static str {
        [
            "Why did last night's backup stop?",
            "Plan our move to two data centres, with backups and what it costs",
            "Build a lifting app for the iPhone, with a small server that keeps everyone's lifts",
        ][self as usize]
    }

    pub fn promise(self) -> &'static str {
        [
            "It changes nothing.",
            "It waits for you before it starts.",
            "Nothing goes live without your yes.",
        ][self as usize]
    }
}

pub const MODELS: [(&str, &str); 3] = [
    ("Fast", "Answers in seconds"),
    ("Deep", "Thinks longer, for hard things"),
    ("Your own", "Any model you connect"),
];

/// Where a job runs, and why there, in words.
pub struct Place {
    /// The second is for the helper.
    pub on: Vec<usize>,
    pub why: String,
    /// What one click changes it to, and the words for that.
    pub instead: (Option<usize>, &'static str),
}

/// Which computers fit. `chosen` is what the person said, or nothing if it's left to the agent.
pub fn place(words: &str, chosen: Option<usize>) -> Place {
    let words = words.to_lowercase();
    let has = |any: &[&str]| any.iter().any(|w| words.contains(w));
    let phone = has(&["iphone", "ipad", "ios ", "mac "]);
    let server = has(&["server", "cloud", "backup", "data cent", "website"]);
    let graphics = has(&["3d", "render", "train a"]);
    let (on, why) = match chosen {
        Some(c) if phone && c != MAC => (
            vec![c, MAC],
            format!(
                "On {}, and the Mac mini for the iPhone part, as only a Mac can build that.",
                COMPUTERS[c].the
            ),
        ),
        Some(ROBIN) => (
            vec![ROBIN],
            "On Robin's PC. It's asleep, and Robin gets asked first.".to_owned(),
        ),
        Some(c) => (vec![c], format!("On {}, as you chose.", COMPUTERS[c].the)),
        None if phone && server => (
            vec![MAC, LINUX],
            "On the Mac mini, as this is an iPhone app, and its server on the Linux server."
                .to_owned(),
        ),
        None if phone => (
            vec![MAC],
            "On the Mac mini, as this is for the iPhone or a Mac.".to_owned(),
        ),
        None if graphics => (
            vec![ROBIN],
            "Best on Robin's PC, for its graphics card. Robin gets asked first.".to_owned(),
        ),
        None if server || !words.trim().is_empty() => (
            vec![LINUX],
            "On the Linux server, as it's always on.".to_owned(),
        ),
        None => (
            vec![],
            "It picks the computer that fits, and says which.".to_owned(),
        ),
    };
    let instead = match (chosen, &on[..]) {
        (Some(_), _) => (None, "Let it choose"),
        (None, [MAC, _, ..]) => (Some(MAC), "Only the Mac mini"),
        (None, [MAC]) => (Some(LINUX), "Use the Linux server"),
        _ => (Some(MAC), "Use the Mac mini"),
    };
    Place { on, why, instead }
}

/// Something said before the demo begins: by whom (two letters, or an agent), when, what, and
/// what people thought of it.
pub struct Said {
    pub by: By,
    pub time: &'static str,
    pub words: &'static str,
    pub liked: &'static [(&'static str, &'static str)],
}

#[derive(Clone, Copy, PartialEq)]
pub enum By {
    Person(&'static str, &'static str),
    Agent(Who),
}

pub const YOU: By = By::Person("KI", "Kim");

pub const SAID: [Said; 5] = [
    Said {
        by: By::Person("RO", "Robin"),
        time: "08:52",
        words: "The new backup copies only what changed. My laptop is done in nine seconds.",
        liked: &[("🎉", "9"), ("👀", "2")],
    },
    Said {
        by: By::Agent(Who::Reviewer),
        time: "08:58",
        words: "I read the change. One thing to look at, nothing that stops it.",
        liked: &[],
    },
    Said {
        by: By::Person("MI", "Mika"),
        time: "09:12",
        words: "I still write my lifts on paper, and then I lose the paper.",
        liked: &[],
    },
    Said {
        by: By::Person("RO", "Robin"),
        time: "09:15",
        words: "Same. Every app wants a subscription before it lets me type a number.",
        liked: &[("👍", "4")],
    },
    Said {
        by: By::Person("NO", "Noor"),
        time: "09:21",
        words: "Then we make our own. Three screens, big buttons, and it keeps everything on our server.",
        liked: &[],
    },
];
