//! Installing the skill that teaches AI agents to use schedx.

mod helpers;

use helpers::TestEnv;

#[test]
fn setup_installs_skill_with_frontmatter_at_byte_zero() {
    let env = TestEnv::new();
    let home = env.home();

    // Codex installs into the shared `~/.agents/skills/schedx/` path.
    env.cmd()
        .env("HOME", &home)
        .args(["setup", "--agent", "codex"])
        .assert()
        .success();

    let skill = home.join(".agents/skills/schedx/SKILL.md");
    assert!(skill.exists(), "skill not installed at {}", skill.display());
    let content = std::fs::read_to_string(&skill).expect("failed to read installed SKILL.md");

    // The version marker must NOT push the frontmatter off byte 0.
    assert!(
        content.starts_with("---\n"),
        "installed SKILL.md must start with YAML frontmatter at byte 0, got: {:?}",
        &content[..content.len().min(40)]
    );

    // The frontmatter must be valid YAML with the skill's identity intact.
    let body = content.strip_prefix("---\n").unwrap();
    let close = body
        .find("\n---")
        .expect("SKILL.md frontmatter must be closed with `---`");
    let frontmatter: serde_norway::Value =
        serde_norway::from_str(&body[..close]).expect("SKILL.md frontmatter must be valid YAML");
    assert_eq!(
        frontmatter
            .get("name")
            .and_then(serde_norway::Value::as_str),
        Some("schedx"),
        "frontmatter `name` must survive installation"
    );
    assert!(
        frontmatter
            .get("description")
            .and_then(serde_norway::Value::as_str)
            .is_some_and(|d| !d.is_empty()),
        "frontmatter `description` must survive installation"
    );

    // The stamped version must match the binary that wrote it (drift-proof).
    let version = env!("CARGO_PKG_VERSION");
    assert!(
        content.contains(&format!("<!-- schedx-skill v{version} -->")),
        "installed skill must carry the current version marker v{version}"
    );
}

#[test]
fn setup_all_installs_every_supported_agent() {
    // `--all` must install for every supported agent, detected or not — the
    // docs promise it and the flag name implies it. Cursor installs into the
    // current directory, so run from an isolated CWD to avoid polluting.
    let env = TestEnv::new();
    let home = env.home();
    let cwd = tempfile::tempdir().expect("failed to make cwd");

    env.cmd()
        .env("HOME", &home)
        .current_dir(cwd.path())
        .args(["setup", "--all"])
        .assert()
        .success();

    // Claude → ~/.claude, the shared trio → ~/.agents, cursor → project CWD.
    assert!(
        home.join(".claude/skills/schedx/SKILL.md").exists(),
        "claude skill missing"
    );
    assert!(
        home.join(".agents/skills/schedx/SKILL.md").exists(),
        "shared agents skill missing"
    );
    assert!(
        cwd.path().join(".cursor/skills/schedx/SKILL.md").exists(),
        "cursor skill should land in the current project dir"
    );
}

#[test]
fn setup_json_is_a_single_document() {
    // `--json` must emit exactly ONE JSON document so it is parseable by jq /
    // serde. (It used to print the skills array and then a separate agents
    // object — two concatenated top-level values that broke every consumer.)
    let env = TestEnv::new();
    let home = env.home();
    let cwd = tempfile::tempdir().expect("failed to make cwd");

    let output = env
        .cmd()
        .env("HOME", &home)
        .current_dir(cwd.path())
        .args(["setup", "--agent", "codex", "--json"])
        .output()
        .expect("failed to run setup --json");

    // serde_json::from_slice rejects trailing data, so a clean parse is proof
    // the output is a single document — it would fail on two concatenated ones.
    let doc: serde_json::Value = serde_json::from_slice(&output.stdout)
        .expect("setup --json must be exactly one JSON document");
    assert!(
        doc.get("skills").and_then(|s| s.as_array()).is_some(),
        "the combined document must carry a skills array"
    );
    assert!(
        doc.get("agents").is_some(),
        "the combined document must fold in the agent detection"
    );
}

#[test]
fn setup_list_reports_installed_skill() {
    let env = TestEnv::new();
    let home = env.home();
    env.cmd()
        .env("HOME", &home)
        .args(["setup", "--agent", "codex"])
        .assert()
        .success();

    let output = env
        .cmd()
        .env("HOME", &home)
        .args(["setup", "--list", "--json"])
        .output()
        .expect("failed to run setup --list");
    let entries: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("--list --json must be valid JSON");
    let codex = entries
        .as_array()
        .and_then(|a| a.iter().find(|e| e["agent"] == "codex"))
        .expect("codex entry must be present");
    assert!(
        codex["status"] == "already_installed",
        "codex should have the skill of this version, got {codex}"
    );
}
