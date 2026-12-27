//! The system scheduler that drives schedx: a systemd user timer or a
//! launchd agent that runs `schedx _dispatch` every minute. Which jobs are
//! due is decided in Rust; the backend only provides the heartbeat.

mod launchd;
mod service_file;
mod systemd;

use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, bail};
use chrono::Utc;
use serde::Serialize;

use crate::error::{Kind, kind_of};
use crate::fail;
use crate::store::config::load_config_or_default;
use crate::store::{heartbeat, paths};

pub use service_file::ServiceSpec;

pub trait Backend {
    fn name(&self) -> &'static str;

    /// Install the service or bring it up to date, and start it. Returns
    /// notes for the user.
    fn install(&self, spec: &ServiceSpec) -> Result<Vec<String>>;

    /// Stop the service and remove its files.
    fn uninstall(&self) -> Result<()>;

    fn status(&self) -> ServiceStatus;
}

/// The state of the system service.
#[derive(Debug, Default, Serialize)]
pub struct ServiceStatus {
    pub installed: bool,
    pub active: bool,
    /// The data directory it serves.
    pub home: Option<PathBuf>,
    /// The PATH it gives to jobs.
    pub path: Option<String>,
    /// Things that keep it from working properly.
    pub problems: Vec<String>,
}

/// The backend to use: `SCHEDX_BACKEND`, else the `backend` setting, else
/// whatever this system has.
pub fn detect() -> Result<Box<dyn Backend>> {
    let choice = std::env::var("SCHEDX_BACKEND")
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| load_config_or_default().backend);
    match choice.as_str() {
        "systemd" => Ok(Box::new(systemd::Systemd::new()?)),
        "launchd" => Ok(Box::new(launchd::Launchd::new()?)),
        "auto" if cfg!(target_os = "macos") => Ok(Box::new(launchd::Launchd::new()?)),
        "auto" if systemd::is_available() => Ok(Box::new(systemd::Systemd::new()?)),
        "auto" => fail!(
            Backend,
            "This system has no supported scheduler (no systemd user session)."
        ),
        "none" => fail!(
            Backend,
            "The system scheduler is turned off (backend: none)."
        ),
        other => fail!(
            Usage,
            "Unknown backend '{other}'. Use auto, systemd, launchd, or none."
        ),
    }
}

/// Whether something will run the jobs, and what to tell the user.
#[derive(Debug, Default)]
pub struct Readiness {
    pub ready: bool,
    pub notes: Vec<String>,
}

/// Make sure that jobs will run: called after jobs were added. Leaves a
/// working setup alone.
pub fn ensure_running() -> Readiness {
    let ticking = heartbeat::load().is_some_and(|h| h.is_alive(Utc::now()));
    if ticking {
        return Readiness {
            ready: true,
            notes: Vec::new(),
        };
    }
    match start_service() {
        Ok(notes) => Readiness { ready: true, notes },
        Err(e) => {
            let mut notes = vec![format!("{e:#}")];
            if kind_of(&e) == Kind::Backend {
                notes.push(
                    "Jobs only run while a scheduler does. Start one with: schedx daemon"
                        .to_string(),
                );
            }
            Readiness {
                ready: false,
                notes,
            }
        }
    }
}

/// Install or repair the system service, unless it works already or serves
/// another data directory.
pub fn start_service() -> Result<Vec<String>> {
    let backend = detect()?;
    let spec = ServiceSpec::current()?;
    let status = backend.status();
    if let Some(home) = status.home.filter(|home| *home != spec.home) {
        // Never take the scheduler away from another set of jobs.
        fail!(
            Backend,
            "The {} service runs the jobs in {}, not those in {}.",
            backend.name(),
            home.display(),
            spec.home.display()
        );
    }
    if status.active && status.problems.is_empty() {
        return Ok(Vec::new());
    }
    backend.install(&spec)
}

/// Run a service manager command and return its output.
fn run_tool(program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("failed to run {program}"))?;
    if !output.status.success() {
        bail!(
            "{program} {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Problems that show in any kind of service file.
fn file_problems(content: &str, installed_exe: Option<&PathBuf>) -> Vec<String> {
    let mut problems = Vec::new();
    match installed_exe {
        Some(exe) if !exe.exists() => problems.push(format!(
            "the service starts {}, which does not exist",
            exe.display()
        )),
        _ => {}
    }
    if !content.contains("--source") {
        problems.push("the service was set up by an older version of schedx".to_string());
    }
    problems
}

/// The data directory named in a service file; older files name none and
/// mean the default.
fn home_or_default(home: Option<String>) -> Option<PathBuf> {
    home.map(PathBuf::from)
        .or_else(|| paths::default_home().ok())
}
