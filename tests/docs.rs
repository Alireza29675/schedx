//! The documentation must match the program.

mod helpers;

use std::collections::BTreeSet;

use helpers::TestEnv;

const REFERENCE: &str = include_str!("../docs/REFERENCE.md");

const DOCUMENTS: [&str; 6] = [
    REFERENCE,
    include_str!("../README.md"),
    include_str!("../docs/EXAMPLES.md"),
    include_str!("../docs/ONBOARDING.md"),
    include_str!("../skills/README.md"),
    include_str!("../skills/schedx/SKILL.md"),
];

/// The first word after every `schedx` that starts a line of a shell block.
fn documented_commands(markdown: &str) -> BTreeSet<&str> {
    let mut commands = BTreeSet::new();
    let mut in_shell_block = false;
    for line in markdown.lines().map(str::trim_start) {
        if line.starts_with("```") {
            in_shell_block = line == "```bash";
        } else if in_shell_block {
            let mut words = line.split_whitespace();
            if words.next() == Some("schedx") {
                commands.extend(words.next());
            }
        }
    }
    commands
}

#[test]
fn documented_commands_exist() {
    let env = TestEnv::new();
    let commands: BTreeSet<&str> = DOCUMENTS
        .into_iter()
        .flat_map(documented_commands)
        .filter(|command| !command.starts_with('-'))
        .collect();
    assert!(commands.contains("add") && commands.contains("dashboard"));
    for command in commands {
        // The help of an unknown command is an error.
        env.run(&[command, "--help"]);
    }
}

#[test]
fn the_reference_covers_every_command_and_setting() {
    let env = TestEnv::new();
    let help = env.run(&["--help"]);
    let commands = help
        .lines()
        .take_while(|line| !line.starts_with("Options:"))
        .filter_map(|line| line.strip_prefix("  "))
        .filter_map(|line| line.split_whitespace().next());
    for command in commands {
        assert!(
            REFERENCE.contains(&format!("`schedx {command}`")),
            "docs/REFERENCE.md does not describe 'schedx {command}'"
        );
    }

    let settings = env.json(&["config", "--json"]);
    for key in settings.as_object().expect("settings by name").keys() {
        assert!(
            REFERENCE.contains(&format!("| `{key}` |")),
            "docs/REFERENCE.md does not describe the setting '{key}'"
        );
    }
}

/// A skill has to be complete in its own directory, and language models want
/// one file, so copies are needed. This keeps them equal.
#[test]
fn copies_of_the_reference_are_up_to_date() {
    for (path, copy) in [
        (
            "skills/schedx/reference.md",
            include_str!("../skills/schedx/reference.md"),
        ),
        ("llms-full.txt", include_str!("../llms-full.txt")),
    ] {
        assert!(copy == REFERENCE, "run: cp docs/REFERENCE.md {path}");
    }
}
