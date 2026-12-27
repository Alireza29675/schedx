//! Runs one job: claim check, attempts, bookkeeping, failure reaction.

use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};

use crate::engine::leftovers;
use crate::engine::lock::FileLock;
use crate::engine::logger::{self, RunLog};
use crate::engine::process::{self, Ending};
use crate::engine::webhook;
use crate::fail;
use crate::model::action::Action;
use crate::model::config::AppConfig;
use crate::model::job::{Job, JobStatus};
use crate::model::run_record::{LastRun, RunRecord, RunStatus, Trigger};
use crate::store::config::load_config_or_default;
use crate::store::running::{self, RunningJob};
use crate::store::{history, paths, state};
use crate::util::id::new_run_id;

/// Longest wait between two attempts.
const MAX_RETRY_DELAY: u64 = 3_600;

const FALLBACK_TIMEOUT: Duration = Duration::from_secs(60);

pub struct RunRequest<'a> {
    pub job_id: &'a str,
    pub run_id: &'a str,
    pub trigger: Trigger,
    pub scheduled_for: DateTime<Utc>,
    /// Someone at a terminal waits for it; a signal is then their Ctrl-C.
    pub attended: bool,
    /// Copy the job's output to stdout while it runs.
    pub echo: bool,
}

/// Execute a run. `None` when there was nothing to do: the claim is gone or
/// the job was paused in the meantime.
pub fn execute(request: &RunRequest) -> Result<Option<RunRecord>> {
    let scheduled = request.trigger == Trigger::Scheduled;
    let Some(_job_lock) = FileLock::job_within(request.job_id, Duration::from_secs(3))? else {
        if scheduled {
            release_claim_after_overlap(request)?;
            return Ok(None);
        }
        fail!(Busy, "The job is already running. See: schedx status");
    };

    let Some(job) = take_job(request)? else {
        return Ok(None);
    };
    leftovers::end(&job.id);
    let config = load_config_or_default();
    let started_at = Utc::now();
    let max_bytes = u64::from(config.max_log_mb) * 1024 * 1024;
    let mut log = RunLog::create(&job.id, request.run_id, max_bytes, request.echo)?;
    running::save(&RunningJob {
        job_id: job.id.clone(),
        run_id: request.run_id.to_string(),
        trigger: request.trigger,
        started_at,
        pid: std::process::id(),
        stop_requested: false,
    })?;

    let outcome = run_attempts(&job, request, &config, &mut log);
    log.finish();

    let record = RunRecord {
        run_id: request.run_id.to_string(),
        job_id: job.id.clone(),
        job_name: job.name.clone(),
        trigger: request.trigger,
        scheduled_for: request.scheduled_for,
        started_at,
        finished_at: Utc::now(),
        status: outcome.status,
        exit_code: outcome.exit_code,
        log_path: log.relative_path.clone(),
        failed_run_id: None,
        error_message: outcome.error,
        attempts: outcome.attempts,
    };
    let saved = record_result(&record, outcome.interrupted);
    leftovers::forget(&job.id);
    running::clear(&job.id);
    let streak = saved?;
    history::append_record(&record)?;
    if record.status.is_failure() {
        report_failure(&record, streak);
    }
    Ok(Some(record))
}

/// Load the job and make sure this run is still wanted.
fn take_job(request: &RunRequest) -> Result<Option<Job>> {
    let Some(job) = state::load_job(request.job_id)? else {
        fail!(NotFound, "Job not found: {}", request.job_id);
    };
    if request.trigger != Trigger::Scheduled {
        return Ok(Some(job));
    }
    let claimed = |job: &Job| {
        job.in_flight.as_ref().is_some_and(|claim| {
            claim.run_id == request.run_id && claim.scheduled_for == request.scheduled_for
        })
    };
    if !claimed(&job) {
        return Ok(None);
    }
    if job.status != JobStatus::Active {
        let _lock = FileLock::state()?;
        state::update_state(|s| {
            if let Some(job) = s.jobs.get_mut(request.job_id).filter(|job| claimed(job)) {
                job.in_flight = None;
            }
            Ok(())
        })?;
        return Ok(None);
    }
    Ok(Some(job))
}

/// A manual run got in between the claim and its execution. Recurring jobs
/// note the overlap; a one-shot stays pending and is picked up again.
fn release_claim_after_overlap(request: &RunRequest) -> Result<()> {
    let mut record = None;
    {
        let _lock = FileLock::state()?;
        state::update_state(|s| {
            let Some(job) = s.jobs.get_mut(request.job_id) else {
                return Ok(());
            };
            if job
                .in_flight
                .as_ref()
                .is_some_and(|claim| claim.run_id == request.run_id)
            {
                job.in_flight = None;
                if !job.is_one_shot() {
                    job.last_scheduled_at = job.last_scheduled_at.max(Some(request.scheduled_for));
                    record = Some(skipped_overlap(job, request.scheduled_for, Utc::now()));
                }
            }
            Ok(())
        })?;
    }
    if let Some(record) = record {
        history::append_record(&record)?;
    }
    Ok(())
}

pub fn skipped_overlap(job: &Job, scheduled_for: DateTime<Utc>, now: DateTime<Utc>) -> RunRecord {
    RunRecord {
        run_id: new_run_id(),
        job_id: job.id.clone(),
        job_name: job.name.clone(),
        trigger: Trigger::Scheduled,
        scheduled_for,
        started_at: now,
        finished_at: now,
        status: RunStatus::SkippedOverlap,
        exit_code: None,
        log_path: String::new(),
        failed_run_id: None,
        error_message: Some("the previous run was still in progress".to_string()),
        attempts: 0,
    }
}

struct Outcome {
    status: RunStatus,
    exit_code: Option<i32>,
    error: Option<String>,
    attempts: u32,
    /// Ended by something other than the user, such as a system shutdown.
    interrupted: bool,
}

fn run_attempts(job: &Job, request: &RunRequest, config: &AppConfig, log: &mut RunLog) -> Outcome {
    let mut attempt = 1;
    loop {
        let result = run_action(job, request, attempt, config, log);
        let (status, exit_code, error) = match result {
            Ok(Ending::Stopped) => return stopped(request, attempt, log),
            Ok(Ending::Exited(0)) => (RunStatus::Success, Some(0), None),
            Ok(Ending::Exited(code)) => (
                RunStatus::Failed,
                Some(code),
                explain_exit(&job.action, code),
            ),
            Ok(Ending::TimedOut) => {
                let limit = crate::schedule::duration::format_seconds(job.timeout_seconds);
                log.note(&format!("stopped: exceeded the timeout of {limit}"));
                (
                    RunStatus::Timeout,
                    None,
                    Some(format!("exceeded the timeout of {limit}")),
                )
            }
            Err(e) => {
                let message = format!("{e:#}");
                log.note(&format!("error: {message}"));
                (RunStatus::InternalError, None, Some(message))
            }
        };

        if status.is_failure() && attempt <= job.retries {
            let delay = retry_delay(job.retry_delay_seconds, attempt);
            log.note(&format!(
                "attempt {attempt} of {} ended with {}, retrying in {}",
                job.retries + 1,
                exit_code.map_or_else(|| status.to_string(), |c| format!("exit code {c}")),
                crate::schedule::duration::format_seconds(delay),
            ));
            log.pump();
            if !process::sleep_unless_stopped(Duration::from_secs(delay)) {
                return stopped(request, attempt, log);
            }
            attempt += 1;
            continue;
        }
        return Outcome {
            status,
            exit_code,
            error,
            attempts: attempt,
            interrupted: false,
        };
    }
}

fn retry_delay(base: u64, attempt: u32) -> u64 {
    let factor = 1u64 << (attempt - 1).min(20);
    base.saturating_mul(factor).min(MAX_RETRY_DELAY.max(base))
}

fn stopped(request: &RunRequest, attempts: u32, log: &mut RunLog) -> Outcome {
    let on_request =
        request.attended || running::get(request.job_id).is_some_and(|run| run.stop_requested);
    let (status, reason) = if on_request {
        (RunStatus::Cancelled, "stopped on request")
    } else {
        (
            RunStatus::InternalError,
            "interrupted by a termination signal (system shutdown or logout?)",
        )
    };
    log.note(reason);
    Outcome {
        status,
        exit_code: None,
        error: Some(reason.to_string()),
        attempts,
        interrupted: !on_request,
    }
}

/// Spell out exit codes that people otherwise have to look up.
fn explain_exit(action: &Action, code: i32) -> Option<String> {
    if let Action::Webhook { .. } = action {
        return Some(match code {
            1 => "request failed".to_string(),
            status => format!("the server answered HTTP {status}"),
        });
    }
    match code {
        126 => Some("command is not executable (exit code 126)".to_string()),
        127 => Some("command not found (exit code 127)".to_string()),
        137 => Some("killed (exit code 137), possibly out of memory".to_string()),
        129..=159 => Some(format!("killed by signal {}", code - 128)),
        _ => None,
    }
}

fn run_action(
    job: &Job,
    request: &RunRequest,
    attempt: u32,
    config: &AppConfig,
    log: &mut RunLog,
) -> Result<Ending> {
    let timeout = Duration::from_secs(job.timeout_seconds);
    let (mut cmd, stdin) = match &job.action {
        Action::Run {
            command,
            shell,
            workdir,
        } => {
            let mut cmd = build_command(command, *shell, job.env.get("PATH"))?;
            enter_workdir(&mut cmd, workdir.as_deref())?;
            (cmd, None)
        }
        Action::Prompt {
            text,
            agent,
            workdir,
        } => {
            let (mut cmd, stdin) = build_agent_command(text, agent.as_deref(), config)?;
            enter_workdir(&mut cmd, workdir.as_deref())?;
            (cmd, stdin)
        }
        Action::Webhook {
            url,
            method,
            headers,
            body,
        } => {
            return webhook::call(
                &webhook::Call {
                    url: url.clone(),
                    method: *method,
                    headers: headers.clone(),
                    body: body.clone(),
                    timeout,
                    allow_http: config.allow_insecure_http,
                },
                log,
            );
        }
    };
    cmd.envs(&job.env)
        .env("SCHEDX_JOB_ID", &job.id)
        .env("SCHEDX_JOB_NAME", job.display_name())
        .env("SCHEDX_RUN_ID", request.run_id)
        .env("SCHEDX_TRIGGER", request.trigger.to_string())
        .env("SCHEDX_SCHEDULED_FOR", request.scheduled_for.to_rfc3339())
        .env("SCHEDX_ATTEMPT", attempt.to_string());
    process::run(cmd, stdin, timeout, log, |pid| {
        if let Err(e) = leftovers::remember(&job.id, pid) {
            eprintln!("could not note the process of job {}: {e:#}", job.id);
        }
    })
}

fn build_command(command: &str, shell: bool, job_path: Option<&String>) -> Result<Command> {
    if shell {
        // A login shell, so the profile applies — but profiles tend to reset
        // PATH, so the job's own or the scheduler's goes back in front.
        let path = job_path
            .cloned()
            .or_else(|| std::env::var("PATH").ok())
            .unwrap_or_default();
        let mut cmd = Command::new("/bin/sh");
        cmd.args([
            "-lc",
            r#"__schedx_cmd=$2; PATH="$1:$PATH"; export PATH; set --; eval "$__schedx_cmd""#,
            "sh",
            &path,
            command,
        ]);
        return Ok(cmd);
    }
    let words = shell_words::split(command)
        .with_context(|| format!("could not split the command into arguments: {command}"))?;
    let Some((program, args)) = words.split_first() else {
        bail!("the command is empty");
    };
    let mut cmd = Command::new(program);
    cmd.args(args);
    Ok(cmd)
}

fn build_agent_command(
    text: &str,
    agent: Option<&str>,
    config: &AppConfig,
) -> Result<(Command, Option<String>)> {
    let name = agent
        .or(config.default_agent.as_deref())
        .context("no agent given and no default agent configured. Run: schedx agent detect")?;
    let profile = config
        .agents
        .get(name)
        .with_context(|| format!("agent '{name}' is not configured. See: schedx agent list"))?;
    let mut cmd = Command::new(&profile.bin);
    cmd.args(&profile.args);
    if profile.prompt_stdin {
        return Ok((cmd, Some(text.to_string())));
    }
    cmd.arg(text);
    Ok((cmd, None))
}

fn enter_workdir(cmd: &mut Command, workdir: Option<&str>) -> Result<()> {
    // Jobs without a directory run in the home directory, not in whatever
    // directory the scheduler happened to start from.
    let dir = workdir
        .map(std::path::PathBuf::from)
        .or_else(dirs::home_dir);
    if let Some(dir) = dir {
        if !dir.is_dir() {
            bail!("working directory does not exist: {}", dir.display());
        }
        cmd.current_dir(dir);
    }
    Ok(())
}

/// Store the result on the job. Returns the length of the failure streak.
fn record_result(record: &RunRecord, interrupted: bool) -> Result<u32> {
    let mut streak = 0;
    let _lock = FileLock::state()?;
    state::update_state(|s| {
        if let Some(job) = s.jobs.get_mut(&record.job_id) {
            apply_result(job, record, interrupted);
            streak = job.consecutive_failures;
        }
        Ok(())
    })?;
    Ok(streak)
}

fn apply_result(job: &mut Job, record: &RunRecord, interrupted: bool) {
    job.run_count += 1;
    job.updated_at = record.finished_at;
    job.last_run = Some(LastRun::from(record));
    if record.status.is_failure() {
        job.consecutive_failures = job.consecutive_failures.saturating_add(1);
    } else if record.status == RunStatus::Success {
        job.consecutive_failures = 0;
    }

    // A manual run is extra: the schedule carries on as if nothing happened.
    if record.trigger != Trigger::Scheduled {
        return;
    }
    if job
        .in_flight
        .as_ref()
        .is_some_and(|claim| claim.run_id == record.run_id)
    {
        job.in_flight = None;
    }
    let retry_later = interrupted && job.may_retry_lost_run();
    if !interrupted {
        job.lost_runs = 0;
    }
    if job.is_one_shot() {
        // The schedule may have been edited while this run was in progress.
        let same_time = matches!(
            job.schedule,
            crate::model::schedule::JobSchedule::OneShot { fire_at } if fire_at == record.scheduled_for
        );
        if same_time && !retry_later {
            job.last_scheduled_at = Some(record.scheduled_for);
            job.status = JobStatus::Completed;
            job.completed_at = Some(record.finished_at);
        }
    } else {
        job.last_scheduled_at = job.last_scheduled_at.max(Some(record.scheduled_for));
    }
}

/// Write `failures.log` and start the `on_failure` command, if any. Never
/// fails the run itself.
pub fn report_failure(record: &RunRecord, streak: u32) {
    if let Err(e) = append_failures_log(record) {
        eprintln!("could not write failures.log: {e:#}");
    }
    let has_fallback = load_config_or_default().on_failure.is_some()
        || state::load_job(&record.job_id)
            .ok()
            .flatten()
            .is_some_and(|job| job.on_failure.is_some());
    if !has_fallback {
        return;
    }
    let args = [
        "_exec-fallback",
        &record.job_id,
        "--failed-run-id",
        &record.run_id,
        "--failure-streak",
        &streak.to_string(),
    ];
    if let Err(e) = process::spawn_detached(&args) {
        eprintln!("could not start on_failure command: {e:#}");
    }
}

fn append_failures_log(record: &RunRecord) -> Result<()> {
    use std::io::Write as _;
    let mut file = logger::open_rotating(&paths::schedx_home()?.join("failures.log"))?;
    let exit = record
        .exit_code
        .map_or_else(String::new, |c| format!(" exit_code={c}"));
    writeln!(
        file,
        "[{}] FAILED job={:?} id={} run={} status={}{exit} log={}",
        record.finished_at.to_rfc3339(),
        record.job_name.as_deref().unwrap_or(&record.job_id),
        record.job_id,
        record.run_id,
        record.status,
        record.log_path,
    )?;
    Ok(())
}

/// Run the `on_failure` command for a failed run (`_exec-fallback`).
pub fn execute_fallback(job_id: &str, failed_run_id: &str, streak: u32) -> Result<()> {
    let config = load_config_or_default();
    let job = state::load_job(job_id)?;
    // The job's own command wins over the global one.
    let own = job
        .as_ref()
        .and_then(|j| Some((j.on_failure.clone()?, j.on_failure_shell)));
    let global = config
        .on_failure
        .clone()
        .map(|command| (command, config.on_failure_shell));
    let Some((command, shell)) = own.or(global) else {
        return Ok(());
    };
    let Some(_slot) = FileLock::try_slot("fallback", config.max_concurrent_fallbacks)? else {
        bail!(
            "on_failure of job {job_id} not started: {} others are running (max_concurrent_fallbacks)",
            config.max_concurrent_fallbacks
        );
    };
    let failed = history::find_record(job_id, failed_run_id)?
        .with_context(|| format!("no record of failed run {failed_run_id}"))?;

    let run_id = new_run_id();
    let max_bytes = u64::from(config.max_log_mb) * 1024 * 1024;
    let mut log = RunLog::create(job_id, &run_id, max_bytes, false)?;
    let started_at = Utc::now();
    let ending = build_command(&command, shell, None).and_then(|mut cmd| {
        fallback_environment(&mut cmd, &failed, streak)?;
        process::run(cmd, None, FALLBACK_TIMEOUT, &mut log, |_| ())
    });
    let (status, exit_code, error) = match ending {
        Ok(Ending::Exited(0)) => (RunStatus::Success, Some(0), None),
        Ok(Ending::Exited(code)) => (RunStatus::Failed, Some(code), None),
        Ok(Ending::TimedOut) => (
            RunStatus::Timeout,
            None,
            Some("exceeded the 60s limit for on_failure commands".to_string()),
        ),
        Ok(Ending::Stopped) => (RunStatus::Cancelled, None, None),
        Err(e) => (RunStatus::InternalError, None, Some(format!("{e:#}"))),
    };
    if let Some(message) = &error {
        log.note(message);
    }
    log.finish();

    history::append_record(&RunRecord {
        run_id,
        job_id: job_id.to_string(),
        job_name: failed.job_name,
        trigger: Trigger::Fallback,
        scheduled_for: failed.scheduled_for,
        started_at,
        finished_at: Utc::now(),
        status,
        exit_code,
        log_path: log.relative_path.clone(),
        failed_run_id: Some(failed_run_id.to_string()),
        error_message: error,
        attempts: 1,
    })
}

/// A clean environment: only what a notifier needs, never the secrets that
/// may be set for the job itself.
fn fallback_environment(cmd: &mut Command, failed: &RunRecord, streak: u32) -> Result<()> {
    const KEEP: &[&str] = &[
        "PATH",
        "HOME",
        "USER",
        "LOGNAME",
        "SHELL",
        "TERM",
        "LANG",
        "TMPDIR",
        // Desktop notifications.
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "SCHEDX_HOME",
    ];
    let home = paths::schedx_home()?;
    let log_path = if failed.log_path.is_empty() {
        String::new()
    } else {
        home.join(&failed.log_path).to_string_lossy().into_owned()
    };
    cmd.env_clear();
    for key in KEEP {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd.env("SCHEDX_FAILED_JOB_ID", &failed.job_id)
        .env(
            "SCHEDX_FAILED_JOB_NAME",
            failed.job_name.as_deref().unwrap_or_default(),
        )
        .env("SCHEDX_FAILED_RUN_ID", &failed.run_id)
        .env("SCHEDX_FAILED_STATUS", failed.status.as_str())
        .env(
            "SCHEDX_FAILED_EXIT_CODE",
            failed.exit_code.map_or_else(String::new, |c| c.to_string()),
        )
        .env(
            "SCHEDX_FAILED_ERROR",
            failed.error_message.as_deref().unwrap_or_default(),
        )
        .env("SCHEDX_FAILED_LOG_PATH", log_path)
        .env("SCHEDX_FAILED_STREAK", streak.to_string())
        .env(
            "SCHEDX_FAILED_SCHEDULED_FOR",
            failed.scheduled_for.to_rfc3339(),
        );
    if home.is_dir() {
        cmd.current_dir(dirs::home_dir().unwrap_or(home));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_delay_doubles_up_to_an_hour() {
        assert_eq!(retry_delay(30, 1), 30);
        assert_eq!(retry_delay(30, 2), 60);
        assert_eq!(retry_delay(30, 4), 240);
        assert_eq!(retry_delay(30, 30), 3_600);
        assert_eq!(retry_delay(7_200, 3), 7_200);
        assert_eq!(retry_delay(0, 5), 0);
    }
}
