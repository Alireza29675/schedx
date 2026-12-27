//! Self-diagnosis: will the jobs run, and do they succeed?

use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;

use crate::backend::{self, ServiceSpec};
use crate::engine::dispatcher;
use crate::model::action::Action;
use crate::model::config::AppConfig;
use crate::model::job::{Job, JobState, JobStatus};
use crate::output::time::format_duration_human;
use crate::store::config::{load_config, load_config_or_default};
use crate::store::heartbeat::{self, Heartbeat};
use crate::store::{paths, state};
use crate::util::exe;

/// The scheduler deals with lost runs within a minute or so. One that waits
/// for longer shows that nothing does.
const LOST_AFTER: Duration = Duration::minutes(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Ok,
    Warn,
    Error,
}

#[derive(Debug, Serialize)]
pub struct Finding {
    pub check: &'static str,
    pub severity: Severity,
    pub message: String,
    /// What to do about it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
}

impl Finding {
    fn ok(check: &'static str, message: impl Into<String>) -> Self {
        Self {
            check,
            severity: Severity::Ok,
            message: message.into(),
            hint: None,
            job_id: None,
        }
    }

    fn warn(check: &'static str, message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warn,
            hint: Some(hint.into()),
            ..Self::ok(check, message)
        }
    }

    fn error(check: &'static str, message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            ..Self::warn(check, message, hint)
        }
    }

    fn about(mut self, job: &Job) -> Self {
        self.job_id = Some(job.id.clone());
        self
    }
}

const FIX: &str = "Run: schedx doctor --fix";

/// Run all checks.
pub fn diagnose(now: DateTime<Utc>) -> Vec<Finding> {
    let mut findings = Vec::new();

    let jobs = match state::load_state() {
        Ok(jobs) => {
            findings.push(Finding::ok("data", "Job definitions are readable"));
            jobs
        }
        Err(e) => {
            let hint = if state::is_damaged().unwrap_or(false) {
                FIX
            } else {
                "The jobs do not run until this is solved"
            };
            findings.push(Finding::error("data", format!("{e:#}"), hint));
            JobState::default()
        }
    };
    let config = load_config().unwrap_or_else(|e| {
        findings.push(Finding::error(
            "config",
            format!("{e:#}"),
            "Correct or delete the file; until then the defaults apply",
        ));
        AppConfig::default()
    });

    let beat = heartbeat::load();
    findings.extend(check_scheduler(beat.as_ref(), &jobs, now));
    findings.extend(check_failures(&jobs, &config));
    findings.extend(check_jobs(&jobs, &config, beat.as_ref(), now));
    findings
}

/// Is something ticking?
fn check_scheduler(beat: Option<&Heartbeat>, jobs: &JobState, now: DateTime<Utc>) -> Vec<Finding> {
    const CHECK: &str = "scheduler";
    let mut findings = Vec::new();
    let service = backend::detect();
    let status = service
        .as_ref()
        .map(|service| service.status())
        .unwrap_or_default();
    let hint = if service.is_ok() {
        FIX
    } else {
        "Start one with: schedx daemon"
    };

    match beat {
        Some(beat) if beat.is_alive(now) => findings.push(Finding::ok(
            CHECK,
            format!(
                "The scheduler is running ({}, last tick {} ago)",
                beat.source,
                age(beat.last_tick_at, now)
            ),
        )),
        _ => {
            let message = match beat {
                Some(beat) => format!(
                    "The scheduler has stopped: last tick {} ago ({})",
                    age(beat.last_tick_at, now),
                    beat.source
                ),
                None => "No scheduler has run yet".to_string(),
            };
            let waiting = jobs
                .jobs
                .values()
                .any(|job| job.status == JobStatus::Active);
            findings.push(if waiting {
                Finding::error(CHECK, format!("{message}. Jobs do not run"), hint)
            } else {
                Finding::warn(CHECK, message, hint)
            });
        }
    }

    if status.installed {
        let name = service.map_or("system", |service| service.name());
        for problem in &status.problems {
            findings.push(Finding::warn(
                "service",
                format!("The {name} service: {problem}"),
                FIX,
            ));
        }
        let ours = paths::schedx_home().ok();
        if let Some(home) = status.home.filter(|home| Some(home) != ours.as_ref()) {
            findings.push(Finding::warn(
                "service",
                format!("The {name} service runs the jobs in {}", home.display()),
                "To make it run these jobs instead: schedx service install",
            ));
        }
    }
    findings
}

fn age(then: DateTime<Utc>, now: DateTime<Utc>) -> String {
    format_duration_human((now - then).num_seconds().unsigned_abs())
}

/// Is a job failing again and again?
fn check_failures(jobs: &JobState, config: &AppConfig) -> Vec<Finding> {
    const CHECK: &str = "failures";
    let failing: Vec<Finding> = jobs
        .jobs
        .values()
        .filter(|job| is_failing(job, config))
        .map(|job| {
            Finding::warn(
                CHECK,
                format!(
                    "'{}' has failed {} times in a row",
                    job.display_name(),
                    job.consecutive_failures
                ),
                format!("See why: schedx logs {}", job.id),
            )
            .about(job)
        })
        .collect();
    if failing.is_empty() {
        return vec![Finding::ok(CHECK, "No job keeps failing")];
    }
    failing
}

pub fn is_failing(job: &Job, config: &AppConfig) -> bool {
    let threshold = config.consecutive_failure_threshold;
    threshold > 0
        && job.consecutive_failures >= threshold
        && matches!(job.status, JobStatus::Active | JobStatus::Paused)
}

/// Can each active job run at all?
fn check_jobs(
    jobs: &JobState,
    config: &AppConfig,
    beat: Option<&Heartbeat>,
    now: DateTime<Utc>,
) -> Vec<Finding> {
    let own_path = std::env::var("PATH").unwrap_or_default();
    let path = beat.map_or(own_path.as_str(), |b| b.path.as_str());
    let findings: Vec<Finding> = jobs
        .jobs
        .values()
        .filter(|job| job.status == JobStatus::Active)
        .flat_map(|job| check_job(job, config, path, now))
        .collect();
    if findings.is_empty() {
        return vec![Finding::ok("jobs", "All active jobs are able to run")];
    }
    findings
}

/// Problems of one new or changed job, given the PATH it will run with.
pub fn check_new_job(job: &Job) -> Vec<Finding> {
    let config = load_config_or_default();
    let path = heartbeat::load().map_or_else(
        || std::env::var("PATH").unwrap_or_default(),
        |beat| beat.path,
    );
    check_job(job, &config, &path, Utc::now())
}

fn check_job(job: &Job, config: &AppConfig, path: &str, now: DateTime<Utc>) -> Vec<Finding> {
    const CHECK: &str = "jobs";
    let name = job.display_name();
    let mut findings = Vec::new();

    if job.next_run(now).is_none() && job.in_flight.is_none() {
        findings.push(Finding::warn(
            CHECK,
            format!("'{name}' never runs: its schedule matches no date"),
            format!("Change it: schedx edit {} --schedule '...'", job.id),
        ));
    }
    if let Some(claim) = &job.in_flight {
        let running = crate::engine::lock::FileLock::is_job_locked(&job.id);
        if now - claim.claimed_at > LOST_AFTER && !running {
            findings.push(Finding::warn(
                CHECK,
                format!("A run of '{name}' was lost"),
                FIX,
            ));
        }
    }
    if let Some(dir) = job.action.workdir() {
        if !std::path::Path::new(dir).is_dir() {
            findings.push(Finding::warn(
                CHECK,
                format!("The working directory of '{name}' does not exist: {dir}"),
                format!("Create it, or: schedx edit {} --workdir <dir>", job.id),
            ));
        }
    }
    if let Err((message, hint)) = find_program(job, config, path) {
        findings.push(Finding::warn(CHECK, format!("'{name}': {message}"), hint));
    }
    findings.into_iter().map(|f| f.about(job)).collect()
}

/// Will the program be found? Shell commands can be anything, so they are
/// not checked. The error is a message and a hint.
fn find_program(job: &Job, config: &AppConfig, path: &str) -> Result<(), (String, String)> {
    let program = match &job.action {
        Action::Run {
            command,
            shell: false,
            ..
        } => shell_words::split(command)
            .ok()
            .and_then(|argv| argv.into_iter().next()),
        Action::Prompt { agent, .. } => {
            let Some(name) = agent.as_ref().or(config.default_agent.as_ref()) else {
                return Err((
                    "it names no agent, and there is no default one".to_string(),
                    "Find installed agents: schedx agent detect".to_string(),
                ));
            };
            let Some(profile) = config.agents.get(name) else {
                return Err((
                    format!("agent '{name}' is not configured"),
                    format!(
                        "Run: schedx agent detect, or: schedx agent add {name} --bin <program>"
                    ),
                ));
            };
            Some(profile.bin.clone())
        }
        _ => None,
    };
    let Some(program) = program else {
        return Ok(());
    };
    // A relative path such as ./run.sh starts at the working directory.
    let resolved = match job.action.workdir() {
        Some(dir) if program.contains('/') => std::path::Path::new(dir)
            .join(&program)
            .to_string_lossy()
            .into_owned(),
        _ => program.clone(),
    };
    if exe::find(&resolved, path).is_some() {
        return Ok(());
    }
    Err((
        format!("the scheduler cannot find the program '{program}'"),
        "Use its full path. If it works in this terminal, pass on the terminal's PATH: \
         schedx service install"
            .to_string(),
    ))
}

/// Repair what can be repaired without asking. Returns what was done.
pub fn fix(now: DateTime<Utc>) -> Vec<String> {
    let mut done = Vec::new();
    let mut attempt = |what: &str, result: Result<Vec<String>>| match result {
        Ok(messages) => done.extend(messages),
        Err(e) => done.push(format!("Could not {what}: {e:#}")),
    };
    attempt("prepare the data directory", prepare_data_dir());
    attempt("restore the job definitions", restore_jobs(now));
    attempt("recover lost runs", recover_runs(now));
    attempt("set up the system scheduler", backend::start_service());
    done
}

fn prepare_data_dir() -> Result<Vec<String>> {
    paths::ensure_dirs()?;
    Ok(vec![format!(
        "Checked the data directory {}.",
        paths::schedx_home()?.display()
    )])
}

fn restore_jobs(now: DateTime<Utc>) -> Result<Vec<String>> {
    if !state::is_damaged()? {
        return Ok(Vec::new());
    }
    let restored = state::restore_damaged_state(now)?;
    let kept = format!(
        "The damaged file is kept as {}.",
        restored.damaged_copy.display()
    );
    Ok(vec![match restored.snapshot {
        Some(snapshot) => format!(
            "Restored {} jobs from {}. {kept}",
            restored.jobs,
            snapshot.display()
        ),
        None => format!("There was no snapshot to restore jobs from; started empty. {kept}"),
    }])
}

fn recover_runs(now: DateTime<Utc>) -> Result<Vec<String>> {
    Ok(match dispatcher::recover_now(now)? {
        0 => Vec::new(),
        1 => vec!["Recovered 1 lost run.".to_string()],
        n => vec![format!("Recovered {n} lost runs.")],
    })
}

/// (Re)install the system service for this data directory. Jobs get the PATH
/// of the caller, or the one that the installed service already has.
pub fn install_service(keep_path: bool) -> Result<Vec<String>> {
    let service = backend::detect()?;
    let mut spec = ServiceSpec::current()?;
    if keep_path {
        spec.path = service.status().path.unwrap_or(spec.path);
    }
    let notes = service.install(&spec)?;
    let mut messages = vec![format!(
        "The {} service is installed and running.",
        service.name()
    )];
    messages.extend(notes);
    Ok(messages)
}
