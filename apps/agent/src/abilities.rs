//! Each tool that Claude Code has by itself, and what we decided for it at each level. **What isn't
//! here is off**, since most of them don't run in the sandbox. So that nothing falls behind unseen, a
//! scheduled job compares this with the list in
//! [Claude Code's documentation](https://code.claude.com/docs/en/tools-reference), and goes red at one
//! that nobody decided.

use crate::level::Level;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Has {
    On,
    /// It has it, and its person is asked each time.
    Asks,
    Off,
}

#[derive(Debug, Clone, Copy)]
pub struct Ability {
    pub tool: &'static str,
    pub careful: Has,
    pub builder: Has,
    /// Why a Builder has it, or not.
    pub why: &'static str,
}

const fn both(tool: &'static str, why: &'static str) -> Ability {
    of(tool, Has::On, Has::On, why)
}

const fn builds(tool: &'static str, builder: Has, why: &'static str) -> Ability {
    of(tool, Has::Off, builder, why)
}

const fn off(tool: &'static str, why: &'static str) -> Ability {
    of(tool, Has::Off, Has::Off, why)
}

const fn of(tool: &'static str, careful: Has, builder: Has, why: &'static str) -> Ability {
    Ability {
        tool,
        careful,
        builder,
        why,
    }
}

const ACCOUNT: &str = "It reaches the person's account, far beyond the project.";
const LATER: &str = "It works on once nobody can stop it.";
const ELSEWHERE: &str = "It's only there where we don't start Claude Code.";
const PLAN: &str = "It keeps the AI's own list of what to do.";

pub const ALL: [Ability; 60] = [
    both(
        "Bash",
        "In the sandbox. Outside it, its person is asked each time.",
    ),
    both("Read", "Only in its folder."),
    both("Edit", "Only in its folder."),
    both("Write", "Only in its folder."),
    builds(
        "Agent",
        Has::On,
        "A helper has the same sandbox, rules and hook.",
    ),
    builds("Glob", Has::On, "It only looks, by the rules for Read."),
    builds("Grep", Has::On, "It only looks, by the rules for Read."),
    builds(
        "WebSearch",
        Has::On,
        "An app is built with what's on the web.",
    ),
    builds("WebFetch", Has::Asks, "An address can carry something out."),
    builds("TaskStop", Has::On, "It ends a command in the background."),
    builds("TaskCreate", Has::On, PLAN),
    builds("TaskGet", Has::On, PLAN),
    builds("TaskList", Has::On, PLAN),
    builds("TaskUpdate", Has::On, PLAN),
    builds("TodoWrite", Has::On, PLAN),
    builds(
        "ToolSearch",
        Has::On,
        "It finds only the tools that are on.",
    ),
    off("TaskOutput", "Claude Code took it out."),
    off("SendFeedback", "Claude Code took it out."),
    off(
        "Monitor",
        "It runs commands, and our hook for commands doesn't hear them.",
    ),
    off("PowerShell", "There's no sandbox for it on a Mac."),
    off("REPL", "Our hook doesn't hear what it runs."),
    off(
        "LSP",
        "It starts a program of the project's outside the sandbox.",
    ),
    off("NotebookEdit", "Our hook doesn't hear its file yet."),
    off("AskUserQuestion", "Nobody is shown its choices yet."),
    off("EnterPlanMode", "It changes the mode, and we allow one."),
    off("ExitPlanMode", "It changes the mode, and we allow one."),
    off("EnterWorktree", "An agent has one folder."),
    off("ExitWorktree", "An agent has one folder."),
    off("EndConversation", "A job ends with its result, or a Stop."),
    off(
        "Skill",
        "Skills wait until their person trusted the project.",
    ),
    off("Workflow", "It starts many helpers that nobody sees."),
    off("CronCreate", LATER),
    off("CronDelete", LATER),
    off("CronList", LATER),
    off("ScheduleWakeup", LATER),
    off("RemoteTrigger", ACCOUNT),
    off(
        "SendMessage",
        "It can write to the person's other AI sessions.",
    ),
    off("ListAgents", "It names the person's other AI sessions."),
    off("PushNotification", "Its person hears of it in YAPP."),
    off("SendUserFile", ACCOUNT),
    off("Artifact", "It publishes, and nobody is asked."),
    off("CodeHost", "It writes in the person's name."),
    off("ShareOnboardingGuide", "It publishes."),
    off("ReportFindings", "Its person reads the result in YAPP."),
    off("ListMcpResourcesTool", "Our own server has none."),
    off("ReadMcpResourceTool", "Our own server has none."),
    off(
        "WaitForMcpServers",
        "There's only ours, and it's there from the start.",
    ),
    off("McpEvents", "Our own server has none."),
    off("ReadNotifications", ACCOUNT),
    off("SubagentHandback", ELSEWHERE),
    off("ListConnectors", ACCOUNT),
    off("SuggestConnectors", ACCOUNT),
    off("SearchMcpRegistry", ACCOUNT),
    off("ListPlugins", ACCOUNT),
    off("SearchPlugins", ACCOUNT),
    off("SuggestPluginInstall", ACCOUNT),
    off("ListSkills", ACCOUNT),
    off("SearchSkills", ACCOUNT),
    off("SuggestSkills", ACCOUNT),
    off("propose_skills", ACCOUNT),
];

/// The tools that an agent has at `level`, those included that ask.
pub fn on(level: Level) -> Vec<&'static str> {
    those(|ability| has(ability, level) != Has::Off)
}

/// And those that are kept from it by name, too.
pub fn kept_from(level: Level) -> Vec<&'static str> {
    those(|ability| has(ability, level) == Has::Off)
}

fn has(ability: &Ability, level: Level) -> Has {
    match level {
        Level::Careful => ability.careful,
        Level::Builder => ability.builder,
    }
}

fn those(which: impl Fn(&Ability) -> bool) -> Vec<&'static str> {
    let those = ALL.iter().filter(|ability| which(ability));
    those.map(|ability| ability.tool).collect()
}

/// Claude Code calls its tool for helpers `Task` in the list it gives of its tools, and did so everywhere
/// before 2.1.63 (code.claude.com/docs/en/agent-sdk/subagents#detect-subagent-invocation). It's one tool,
/// so what we decided holds for both names.
pub fn by_its_name(tool: &str) -> &str {
    match tool {
        "Task" => "Agent",
        tool => tool,
    }
}

/// Those of `tools` that nobody decided yet. Somebody else's server has names of its own.
pub fn undecided<'a>(tools: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let is_known = |tool: &str| ALL.iter().any(|ability| ability.tool == by_its_name(tool));
    let tools = tools.into_iter().filter(|tool| !tool.starts_with("mcp__"));
    tools.filter(|tool| !is_known(tool)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::TOOLS;

    #[test]
    fn each_tool_is_decided_once_and_says_why() {
        let mut names: Vec<_> = ALL.iter().map(|ability| ability.tool).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ALL.len());
        assert!(ALL.iter().all(|ability| ability.why.ends_with('.')));
        assert_eq!(on(Level::Careful), TOOLS);
        // A Builder has all that a careful one has.
        let builder = on(Level::Builder);
        assert!(TOOLS.iter().all(|tool| builder.contains(tool)));
        for never in ["SendMessage", "Skill", "RemoteTrigger", "Monitor", "LSP"] {
            assert!(kept_from(Level::Builder).contains(&never), "{never}");
        }
    }

    #[test]
    fn a_new_tool_is_undecided_and_off() {
        let new = ["Bash", "mcp__yapp__say", "Teleport"];
        assert_eq!(undecided(new), ["Teleport"]);
        assert!(undecided(["Task", "Agent"]).is_empty());
        assert!(!on(Level::Builder).contains(&"Teleport"));
    }

    /// The names in the page's first table, which has a row for each tool.
    fn listed(page: &str) -> Vec<&str> {
        let rows = page.lines().skip_while(|line| !line.starts_with("| `"));
        let rows = rows.take_while(|line| line.starts_with('|'));
        rows.filter_map(|row| row.strip_prefix("| `")?.split('`').next())
            .collect()
    }

    #[test]
    fn a_page_is_read_to_the_end_of_its_first_table() {
        let page = "# Tools\n\n| Tool | What |\n| :-- | :-- |\n| `Bash` | Runs |\n| `New` | x |\n\n\
            | `Bash(npm *)` | y |\n";
        assert_eq!(listed(page), ["Bash", "New"]);
    }

    /// Started by a scheduled job, with the page in the file that `CLAUDE_TOOLS_PAGE` names.
    #[test]
    #[ignore = "needs Claude Code's page about its tools"]
    fn every_tool_of_claude_code_is_decided() {
        let page = std::env::var("CLAUDE_TOOLS_PAGE").expect("CLAUDE_TOOLS_PAGE names no file");
        let page = std::fs::read_to_string(page).unwrap();
        let listed = listed(&page);
        // Another layout would find none, and call that fine.
        assert!(listed.len() > 30 && listed.contains(&"Bash"), "{listed:?}");
        let open = undecided(listed);
        assert!(open.is_empty(), "Decide these in abilities.rs: {open:?}");
    }
}
