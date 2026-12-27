use crate::model::config::AgentProfile;

/// A CLI agent that schedx knows how to run unattended.
pub struct KnownAgent {
    pub name: &'static str,
    /// Arguments in front of the prompt.
    args: &'static [&'static str],
    pub description: &'static str,
}

impl KnownAgent {
    pub fn to_profile(&self) -> AgentProfile {
        AgentProfile {
            bin: self.name.to_string(),
            args: self.args.iter().map(ToString::to_string).collect(),
            prompt_stdin: false,
        }
    }
}

/// Nobody is there to approve anything during a scheduled run, so each agent
/// gets the flags that let it work without asking.
pub const KNOWN_CLI_AGENTS: &[KnownAgent] = &[
    KnownAgent {
        name: "claude",
        args: &["--permission-mode", "auto", "-p"],
        description: "Claude Code (Anthropic)",
    },
    KnownAgent {
        name: "codex",
        args: &["exec", "--skip-git-repo-check", "--approve-for-me"],
        description: "Codex CLI (OpenAI)",
    },
    KnownAgent {
        name: "gemini",
        args: &["--yolo", "-p"],
        description: "Gemini CLI (Google)",
    },
    KnownAgent {
        name: "opencode",
        args: &["run"],
        description: "OpenCode",
    },
];
