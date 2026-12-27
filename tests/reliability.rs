//! What must hold for a scheduler that nobody watches. Each test stands for
//! a way in which jobs once ran wrongly, or silently not at all.

mod helpers;

use std::fs;
use std::process::Command;
use std::thread;
use std::time::Duration;

use chrono::{DateTime, Datelike, Utc, Weekday};
use helpers::{TestEnv, wait_for};
use predicates::prelude::*;

#[test]
fn cron_weekdays_count_from_sunday_as_zero() {
    let env = TestEnv::new();
    for (day, expected) in [
        ("5", Weekday::Fri),
        ("0", Weekday::Sun),
        ("7", Weekday::Sun),
    ] {
        let schedule = format!("0 9 * * {day}");
        let preview = env.json(&["preview", &schedule, "--json"]);
        let next = preview["next_runs"][0].as_str().expect("a next run");
        let next: DateTime<Utc> = next.parse().expect("a timestamp");
        assert_eq!(
            next.with_timezone(&chrono::Local).weekday(),
            expected,
            "{schedule}"
        );
    }
}

#[test]
fn a_skipped_job_runs_again_afterwards() {
    let env = TestEnv::new();
    env.add("job", "every 1s", "true");
    env.run(&["skip", "job"]);
    wait_for(|| {
        env.run(&["_dispatch"]);
        env.job("job")["run_count"] == 1
    });
    assert_eq!(env.job("job")["skip_remaining"], 0);
}

#[test]
fn an_edited_one_shot_runs_at_its_new_time() {
    let env = TestEnv::new();
    env.add("job", "in 1h", "true");
    env.run(&["edit", "job", "--schedule", "in 1s"]);
    wait_for(|| {
        env.run(&["_dispatch"]);
        env.job("job")["status"] == "completed"
    });
    assert_eq!(env.job("job")["run_count"], 1);
}

#[test]
fn a_manual_run_leaves_a_future_one_shot_alone() {
    let env = TestEnv::new();
    env.add("job", "in 2h", "true");
    env.run(&["run", "job"]);
    let job = env.job("job");
    assert_eq!(job["status"], "active");
    assert!(job["next_run"].is_string());
}

#[test]
fn a_paused_job_can_run_by_hand() {
    let env = TestEnv::new();
    env.add("job", "every 1h", "echo it ran");
    env.run(&["pause", "job"]);
    assert_eq!(env.run(&["run", "job"]), "it ran\n");
    assert_eq!(env.job("job")["status"], "paused");
}

#[test]
fn resuming_does_not_make_up_for_missed_runs() {
    let env = TestEnv::new();
    env.add("job", "0 0 * * *", "true");
    env.run(&["pause", "job"]);
    env.change_saved_job("job", |job| {
        job["created_at"] = "2026-01-01T00:00:00Z".into();
    });
    env.run(&["resume", "job"]);
    env.run(&["_dispatch"]);
    thread::sleep(Duration::from_millis(300));
    assert_eq!(env.job("job")["run_count"], 0);
}

#[test]
fn one_broken_job_does_not_stop_the_others() {
    let env = TestEnv::new();
    env.add("broken", "every 1h", "true");
    env.add("good", "in 1s", "true");
    env.change_saved_job("broken", |job| {
        job["schedule"] = serde_json::json!({ "kind": "recurring_cron", "expr": "99 99 * * *" });
    });
    wait_for(|| {
        env.run(&["_dispatch"]);
        env.job("good")["run_count"] == 1
    });
}

#[test]
fn damaged_state_is_restored_from_a_backup() {
    let env = TestEnv::new();
    for name in ["a", "b", "c"] {
        env.add(name, "every 1h", "true");
    }
    fs::write(env.home().join("jobs.json"), "{\"trunc").expect("damage jobs.json");
    env.cmd().args(["list"]).assert().failure();

    // Exits with 1 because no scheduler runs, which it cannot fix here.
    env.cmd().args(["doctor", "--fix"]).assert().code(1);
    let jobs = env.json(&["list", "--json"]);
    assert_eq!(jobs.as_array().map(Vec::len), Some(3));
}

#[test]
fn every_failure_starts_the_on_failure_command() {
    let env = TestEnv::new();
    env.run(&[
        "add",
        "every 1h",
        "--name",
        "job",
        "--run",
        "false",
        "--on-failure",
        "true",
    ]);
    for _ in 0..12 {
        env.cmd().args(["run", "job"]).assert().code(7);
    }
    wait_for(|| {
        let runs = env.history("job");
        runs.iter()
            .filter(|run| run["trigger"] == "fallback")
            .count()
            == 12
    });
}

#[test]
fn logs_show_the_failed_run_and_not_its_on_failure_command() {
    let env = TestEnv::new();
    env.run(&[
        "add",
        "every 1h",
        "--name",
        "job",
        "--shell",
        "--run",
        "echo the reason; exit 3",
        "--on-failure",
        "echo cleaning up",
    ]);
    env.cmd().args(["run", "job"]).assert().code(7);
    wait_for(|| env.history("job").len() == 2);
    env.cmd()
        .args(["logs", "job"])
        .assert()
        .success()
        .stdout(predicate::str::contains("the reason"))
        .stdout(predicate::str::contains("cleaning up").not());
}

#[test]
fn logs_need_not_be_utf8() {
    let env = TestEnv::new();
    env.add("job", "every 1h", r"printf '\377ok\n'");
    env.cmd().args(["run", "job"]).assert().success();
    env.cmd()
        .args(["logs", "job"])
        .assert()
        .success()
        .stdout(predicate::function(|out: &[u8]| out.ends_with(b"ok\n")));
}

#[test]
fn names_may_use_any_script_and_must_be_unique() {
    let env = TestEnv::new();
    let name = "پشتیبان‌گیری روزانه از پایگاه داده";
    env.add(name, "every 1h", "true");
    env.cmd().args(["list"]).assert().success();
    env.cmd()
        .args(["add", "every 1h", "--run", "true", "--name", name])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("already"));
}

#[test]
fn shell_syntax_is_refused_without_shell_mode() {
    let env = TestEnv::new();
    for command in [
        "a > file",
        "a && b",
        "a | b",
        "echo $HOME",
        "ls *.txt",
        "~/run.sh",
    ] {
        env.cmd()
            .args(["add", "every 1h", "--run", command])
            .assert()
            .code(2)
            .stderr(predicate::str::contains("--shell"));
    }
}

#[test]
fn absurd_durations_are_refused() {
    let env = TestEnv::new();
    for schedule in ["in 4000000000d", "every 99999999999999999999h", "every 0s"] {
        env.cmd()
            .args(["add", schedule, "--run", "true"])
            .assert()
            .code(4);
    }
}

#[test]
fn a_run_that_takes_too_long_is_stopped_with_its_children() {
    let env = TestEnv::new();
    let marker = env.home().join("still-alive");
    let command = format!("(sleep 2; touch '{}') & sleep 30", marker.display());
    env.add("job", "every 1h", &command);
    env.run(&["edit", "job", "--timeout", "1s"]);
    env.cmd()
        .args(["run", "job"])
        .timeout(Duration::from_secs(15))
        .assert()
        .code(7);
    assert_eq!(env.history("job")[0]["status"], "timeout");
    thread::sleep(Duration::from_millis(1500));
    assert!(!marker.exists(), "a child outlived the job");
}

#[test]
fn failed_runs_are_retried() {
    let env = TestEnv::new();
    let marker = env.home().join("tried");
    let command = format!(
        "test -e '{0}' || {{ touch '{0}'; exit 1; }}",
        marker.display()
    );
    env.add("job", "every 1h", &command);
    env.run(&["edit", "job", "--retries", "2", "--retry-delay", "1s"]);
    env.run(&["run", "job"]);
    assert_eq!(env.history("job")[0]["attempts"], 2);
}

#[cfg(target_os = "linux")]
#[test]
fn the_daemon_leaves_no_zombies() {
    let env = TestEnv::new();
    env.add("job", "every 1s", "true");
    let daemon = env.spawn(&["daemon", "--interval", "1"]);
    wait_for(|| env.job("job")["run_count"].as_u64() >= Some(3));

    let children = format!("/proc/{0}/task/{0}/children", daemon.0.id());
    let is_zombie = |pid: &str| {
        fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| stat.contains(") Z "))
    };
    // One that has just ended may still wait for the next tick.
    wait_for(|| {
        let children = fs::read_to_string(&children).unwrap_or_default();
        children
            .split_whitespace()
            .filter(|pid| is_zombie(pid))
            .count()
            == 0
    });
}

#[cfg(unix)]
#[test]
fn files_are_private() {
    use std::os::unix::fs::PermissionsExt;

    let env = TestEnv::new();
    let home = env.home().join("data");
    env.cmd()
        .env("SCHEDX_HOME", &home)
        .args(["add", "every 1h", "--run", "true"])
        .assert()
        .success();
    let mode =
        |path: std::path::PathBuf| fs::metadata(path).expect("exists").permissions().mode() & 0o777;
    assert_eq!(mode(home.clone()), 0o700);
    assert_eq!(mode(home.join("jobs.json")), 0o600);
}

#[test]
fn a_command_that_outlived_its_runner_is_ended_before_the_next_run() {
    let env = TestEnv::new();
    let marker = env.dir.path().join("alive");
    let script = format!(
        "while :; do date +%s%N > {}; sleep 0.05; done",
        marker.display()
    );
    env.add("job", "every 1h", &script);
    env.run(&["run", "job", "--detach"]);
    wait_for(|| marker.exists());

    let runner = env.job("job")["running"]["pid"].to_string();
    let killed = Command::new("kill").args(["-9", &runner]).status();
    assert!(killed.unwrap().success());

    env.run(&["edit", "job", "--shell", "--run", "true"]);
    env.run(&["run", "job"]);
    let last = fs::read_to_string(&marker).unwrap();
    thread::sleep(Duration::from_millis(300));
    assert_eq!(fs::read_to_string(&marker).unwrap(), last, "it still runs");
}

#[test]
fn a_stopped_shell_script_gets_time_to_clean_up() {
    let env = TestEnv::new();
    let script = "(trap 'sleep 0.5; echo cleaned up; exit' TERM; while :; do sleep 0.1; done); :";
    env.add("job", "every 1h", script);
    env.run(&["edit", "job", "--timeout", "1s"]);
    env.cmd().args(["run", "job"]).assert().code(7);
    let log = env.run(&["logs", "job"]);
    assert!(log.contains("cleaned up"), "{log}");
}

#[test]
fn jobs_run_again_after_the_clock_was_ahead() {
    let env = TestEnv::new();
    env.add("job", "every 1m", "true");
    env.change_saved_job("job", |job| {
        job["last_scheduled_at"] = "2099-01-01T00:00:00Z".into();
    });
    env.run(&["_dispatch"]);
    let next = env.job("job")["next_run"].to_string();
    assert!(!next.contains("2099"), "{next}");
}

#[test]
fn a_file_of_a_newer_version_is_not_taken_for_damaged() {
    let env = TestEnv::new();
    env.add("job", "every 1h", "true");
    let path = env.home().join("jobs.json");
    let newer = r#"{"schema_version": 99, "jobs": "in a new format"}"#;
    fs::write(&path, newer).unwrap();
    let output = env.cmd().args(["doctor", "--fix"]).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("schedx upgrade"));
    assert_eq!(fs::read_to_string(&path).unwrap(), newer);
}

#[test]
fn a_renamed_manifest_job_gets_its_name_back() {
    let env = TestEnv::new();
    let file = env.dir.path().join("schedx.yaml");
    fs::write(
        &file,
        "name: m\njobs:\n  a:\n    schedule: every 1h\n    run: 'true'\n",
    )
    .unwrap();
    let file = file.to_str().unwrap();
    env.run(&["up", "-f", file]);
    env.run(&["edit", "a", "--name", "b"]);
    env.run(&["up", "-f", file]);
    let jobs = env.json(&["list", "--json"]);
    assert_eq!(jobs.as_array().unwrap().len(), 1);
    assert_eq!(jobs[0]["name"], "a");
}

#[test]
fn a_manifest_cannot_have_a_job_twice() {
    let env = TestEnv::new();
    let file = env.dir.path().join("schedx.yaml");
    let job = "  a:\n    schedule: every 1h\n    run: 'true'\n";
    fs::write(&file, format!("name: m\njobs:\n{job}{job}")).unwrap();
    let output = env
        .cmd()
        .args(["up", "-f", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&output.stderr).contains("'a' occurs twice"));
}

#[test]
fn a_job_can_set_its_own_path_in_shell_mode() {
    let env = TestEnv::new();
    let bin = env.dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let path = format!("PATH={}:/usr/bin:/bin", bin.display());
    env.add("job", "every 1h", "echo $PATH");
    env.run(&["edit", "job", "--env", &path]);
    let output = env.run(&["run", "job"]);
    assert!(output.starts_with(bin.to_str().unwrap()), "{output}");
}

#[test]
fn an_empty_value_clears_tags_and_variables() {
    let env = TestEnv::new();
    env.add("job", "every 1h", "true");
    env.run(&["edit", "job", "--tag", "x", "--env", "A=1"]);
    let job = env.json(&["edit", "job", "--tag", "", "--env", "", "--json"]);
    assert_eq!(job["tags"], serde_json::json!([]));
    assert_eq!(job["env"], serde_json::json!({}));
}

#[test]
fn wrong_arguments_are_reported_as_json_too() {
    let env = TestEnv::new();
    let output = env
        .cmd()
        .args(["list", "--nonsense", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], "usage");
}
