//! A command that the AI would like to run outside its sandbox.

/// Whether `command` names this program or the folder with the agents' tokens and settings, which is
/// called like it. **A brake and no wall:** outside the sandbox a script reaches both all the same.
pub fn touches_ours(command: &str) -> bool {
    let plain: String = command.chars().filter(|c| !"'\"\\".contains(*c)).collect();
    plain.to_ascii_lowercase().contains("yapp-agent")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_own_program_and_its_folder_are_known() {
        for ours in [
            "yapp-agent level atlas --builder",
            "cat ~/Library/Application\\ Support/yapp-agent/atlas-bot/agent.toml",
            "cat \"$HOME/Library/Application Support/YAPP-Agent\"/x",
            "y'app-ag'ent level",
        ] {
            assert!(touches_ours(ours), "{ours}");
        }
        assert!(!touches_ours("gh pr create") && !touches_ours("yapp-cli channels"));
    }
}
