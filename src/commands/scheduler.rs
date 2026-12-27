//! What keeps the jobs going: the system service, the daemon, and the
//! internal commands they start.

use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};

use crate::backend;
use crate::cli::ServiceCommands;
use crate::engine::dispatcher;
use crate::engine::executor::{self, RunRequest};
use crate::engine::lock::FileLock;
use crate::engine::process::{catch_stop_signals, sleep_unless_stopped, stop_requested};
use crate::fail;
use crate::model::run_record::Trigger;
use crate::ops::health;
use crate::output::emit;
use crate::store::paths;

pub fn service(command: &ServiceCommands, json: bool) -> Result<()> {
    match command {
        ServiceCommands::Install { keep_path } => {
            paths::ensure_dirs()?;
            let messages = health::install_service(*keep_path)?;
            emit(json, &serde_json::json!({ "messages": messages }), || {
                messages.join("\n")
            })
        }
        ServiceCommands::Uninstall => {
            let service = backend::detect()?;
            service.uninstall()?;
            let value = serde_json::json!({ "removed": service.name() });
            emit(json, &value, || {
                format!(
                    "Removed the {} service. Jobs do not run until you install it again.",
                    service.name()
                )
            })
        }
        ServiceCommands::Status => {
            let service = backend::detect()?;
            let status = service.status();
            let value = serde_json::json!({ "backend": service.name(), "status": status });
            emit(json, &value, || {
                let state = match (status.installed, status.active) {
                    (false, _) => "not installed. Run: schedx service install",
                    (true, false) => "installed, but not active",
                    (true, true) => "active",
                };
                let mut lines = vec![format!("The {} service is {state}", service.name())];
                lines.extend(status.problems.iter().map(|p| format!("  ! {p}")));
                lines.join("\n")
            })
        }
    }
}

/// One scheduler tick. When a job is due again within `keep_for` seconds,
/// wait for it: system schedulers tick only once a minute.
pub fn dispatch(source: &str, keep_for: u64) -> Result<()> {
    paths::ensure_dirs()?;
    catch_stop_signals();
    let deadline = Instant::now() + Duration::from_secs(keep_for);
    loop {
        let next_due = dispatcher::dispatch(Utc::now(), source)?;
        let Some(wait) = next_due.map(time_until) else {
            return Ok(());
        };
        if Instant::now() + wait >= deadline || !sleep_unless_stopped(wait) {
            return Ok(());
        }
    }
}

fn time_until(time: DateTime<Utc>) -> Duration {
    (time - Utc::now()).to_std().unwrap_or(Duration::ZERO)
}

/// Run the scheduler until stopped. With a port, serve the dashboard too.
pub fn daemon(interval: u64, dashboard_port: Option<u16>) -> Result<()> {
    if interval == 0 {
        fail!(Usage, "The interval must be longer than zero.");
    }
    paths::ensure_dirs()?;
    let Some(_lock) = FileLock::try_daemon()? else {
        fail!(Usage, "Another schedx daemon is already running.");
    };
    catch_stop_signals();
    if let Some(port) = dashboard_port {
        crate::dashboard::serve_in_background(port)?;
    }
    eprintln!("The schedx daemon is running. Press Ctrl-C to stop it.");

    let interval = Duration::from_secs(interval);
    while !stop_requested() {
        let next_due = dispatcher::dispatch(Utc::now(), "daemon").unwrap_or_else(|e| {
            eprintln!("scheduler tick failed: {e:#}");
            None
        });
        // Exactly on time for known jobs; the interval is for new ones.
        let wait = next_due.map_or(interval, |due| time_until(due).min(interval));
        sleep_unless_stopped(wait.max(Duration::from_millis(50)));
    }
    eprintln!("The schedx daemon has stopped.");
    Ok(())
}

/// Execute one run in this process (started by the scheduler or `run -d`).
pub fn exec(job_id: &str, run_id: &str, scheduled_for: &str, trigger: &str) -> Result<()> {
    paths::ensure_dirs()?;
    catch_stop_signals();
    let trigger: Trigger = trigger.parse().map_err(anyhow::Error::msg)?;
    let scheduled_for = DateTime::parse_from_rfc3339(scheduled_for)
        .with_context(|| format!("invalid timestamp: {scheduled_for}"))?
        .to_utc();
    executor::execute(&RunRequest {
        job_id,
        run_id,
        trigger,
        scheduled_for,
        attended: false,
        echo: false,
    })?;
    Ok(())
}
