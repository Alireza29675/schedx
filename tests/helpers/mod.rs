// Every test file compiles its own copy and uses a part of it.
#![allow(dead_code)]

use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
use tempfile::TempDir;

/// A fresh `SCHEDX_HOME`, gone after the test.
pub struct TestEnv {
    pub dir: TempDir,
}

impl TestEnv {
    pub fn new() -> Self {
        Self {
            dir: TempDir::new().expect("failed to create temp dir"),
        }
    }

    pub fn home(&self) -> PathBuf {
        self.dir.path().to_path_buf()
    }

    /// `schedx`, using this home and no system scheduler.
    pub fn cmd(&self) -> assert_cmd::Command {
        let mut cmd = assert_cmd::Command::new(binary());
        cmd.env("SCHEDX_HOME", self.home());
        cmd.env("SCHEDX_BACKEND", "none");
        cmd
    }

    /// Start `schedx` without waiting for it.
    pub fn spawn(&self, args: &[&str]) -> Running {
        let child = Command::new(binary())
            .env("SCHEDX_HOME", self.home())
            .env("SCHEDX_BACKEND", "none")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("failed to start schedx");
        Running(child)
    }

    /// Run a command that must succeed, and return its output.
    pub fn run(&self, args: &[&str]) -> String {
        let output = self.cmd().args(args).output().expect("failed to run");
        assert!(
            output.status.success(),
            "{args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("output is UTF-8")
    }

    /// Like [`Self::run`], for commands with `--json`.
    pub fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.run(args)).expect("output is JSON")
    }

    /// Add a job that runs a shell command.
    pub fn add(&self, name: &str, schedule: &str, command: &str) {
        self.run(&["add", schedule, "--name", name, "--shell", "--run", command]);
    }

    pub fn job(&self, job: &str) -> Value {
        self.json(&["get", job, "--json"])
    }

    /// The runs of a job, newest first.
    pub fn history(&self, job: &str) -> Vec<Value> {
        let runs = self.json(&["history", job, "--limit", "200", "--json"]);
        runs.as_array().expect("a list of runs").clone()
    }

    /// The content of `jobs.json`.
    pub fn saved_state(&self) -> Value {
        let text = fs::read_to_string(self.home().join("jobs.json")).expect("read jobs.json");
        serde_json::from_str(&text).expect("jobs.json is JSON")
    }

    pub fn save_state(&self, state: &Value) {
        fs::write(self.home().join("jobs.json"), state.to_string()).expect("write jobs.json");
    }

    /// Change how one job is saved, for example to make it older.
    pub fn change_saved_job(&self, name: &str, change: impl FnOnce(&mut Value)) {
        let mut state = self.saved_state();
        let job = state["jobs"]
            .as_object_mut()
            .expect("jobs")
            .values_mut()
            .find(|job| job["name"] == name)
            .expect("job exists");
        change(job);
        self.save_state(&state);
    }
}

/// A process that ends with the test.
pub struct Running(pub Child);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

pub fn binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_schedx"))
}

pub fn wait_for(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if condition() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("the condition was not met in time");
}
