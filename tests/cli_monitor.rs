//! Status, health, live output, and stopping.

mod helpers;

use std::io::Read;

use helpers::{TestEnv, wait_for};
use predicates::prelude::*;

#[test]
fn status_summarizes_jobs_and_runs() {
    let env = TestEnv::new();
    env.add("fine", "every 1h", "true");
    env.add("broken", "every 1h", "exit 1");
    env.run(&["run", "fine"]);
    env.cmd().args(["run", "broken"]).assert().code(7);

    let status = env.json(&["status", "--json"]);
    assert!(status["scheduler"].is_null(), "nothing has ticked yet");
    assert_eq!(status["jobs"]["active"], 2);
    env.cmd().args(["status"]).assert().success();
}

#[test]
fn doctor_reports_that_nothing_runs_the_jobs() {
    let env = TestEnv::new();
    env.add("job", "every 1h", "true");
    env.cmd()
        .args(["doctor"])
        .assert()
        .code(1)
        .stdout(predicate::str::contains("schedx daemon"));

    env.run(&["_dispatch"]);
    let findings = env.json(&["doctor", "--json"]);
    assert!(
        !findings.to_string().contains("\"error\""),
        "a fresh tick is enough: {findings}"
    );
}

#[test]
fn doctor_warns_about_missing_programs() {
    let env = TestEnv::new();
    env.run(&[
        "add",
        "every 1h",
        "--name",
        "job",
        "--run",
        "no-such-program-anywhere",
    ]);
    env.cmd()
        .args(["doctor"])
        .assert()
        .stdout(predicate::str::contains("no-such-program-anywhere"));
}

#[test]
fn a_detached_run_can_be_followed_and_stopped() {
    let env = TestEnv::new();
    env.add(
        "job",
        "every 1h",
        "echo started; sleep 60; echo not reached",
    );
    env.run(&["run", "job", "--detach"]);
    wait_for(|| env.job("job")["running"].is_object());

    // A second run would overlap.
    env.cmd().args(["run", "job"]).assert().code(8);

    let mut follower = env.spawn(&["logs", "job", "--follow"]);
    env.run(&["stop", "job"]);
    let mut output = String::new();
    let mut stdout = follower.0.stdout.take().expect("stdout is piped");
    stdout.read_to_string(&mut output).expect("read output");
    assert!(output.contains("started"), "{output}");
    assert!(!output.contains("not reached"), "{output}");

    wait_for(|| env.history("job").len() == 1);
    assert_eq!(env.history("job")[0]["status"], "cancelled");
}

#[test]
fn history_can_show_failures_only() {
    let env = TestEnv::new();
    env.add("fine", "every 1h", "true");
    env.add("broken", "every 1h", "exit 1");
    env.run(&["run", "fine"]);
    env.cmd().args(["run", "broken"]).assert().code(7);
    let failed = env.json(&["history", "--failed", "--json"]);
    assert_eq!(failed.as_array().map(Vec::len), Some(1));
    assert_eq!(failed[0]["job_name"], "broken");
}

#[test]
fn secrets_are_never_printed() {
    let env = TestEnv::new();
    env.run(&[
        "add",
        "every 1h",
        "--name",
        "hook",
        "--webhook",
        "https://example.com",
        "--header",
        "Authorization: Bearer s3cret",
    ]);
    env.run(&[
        "add",
        "every 1h",
        "--name",
        "job",
        "--run",
        "true",
        "--env",
        "API_TOKEN=s3cret",
    ]);
    for args in [
        vec!["get", "hook"],
        vec!["get", "hook", "--json"],
        vec!["get", "job"],
        vec!["get", "job", "--json"],
        vec!["list", "--json"],
    ] {
        env.cmd()
            .args(args)
            .assert()
            .success()
            .stdout(predicate::str::contains("s3cret").not());
    }
}

#[test]
fn settings_are_validated_and_can_be_reset() {
    let env = TestEnv::new();
    env.run(&["config", "log_retention_days", "7"]);
    env.cmd()
        .args(["config", "log_retention_days"])
        .assert()
        .success()
        .stdout(predicate::str::contains("7"));
    for (key, value) in [("log_retention_days", "many"), ("no_such_setting", "1")] {
        env.cmd().args(["config", key, value]).assert().code(2);
    }
    env.run(&["config", "log_retention_days", "--unset"]);
    env.cmd()
        .args(["config", "log_retention_days"])
        .assert()
        .stdout(predicate::str::contains("30"));
}

#[test]
fn errors_are_json_when_asked_for() {
    let env = TestEnv::new();
    let output = env
        .cmd()
        .args(["get", "nothing", "--json"])
        .output()
        .expect("run schedx");
    assert_eq!(output.status.code(), Some(3));
    let error: serde_json::Value =
        serde_json::from_slice(&output.stderr).expect("the error is JSON");
    assert_eq!(error["error"]["code"], "not_found");
    assert_eq!(error["error"]["exit_code"], 3);
}

#[test]
fn completions_exist_for_common_shells() {
    let env = TestEnv::new();
    for shell in ["bash", "zsh", "fish"] {
        assert!(env.run(&["completions", shell]).contains("schedx"));
    }
}
