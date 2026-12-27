//! Child process handling: isolation, timeout, cancellation, polite kill.

use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use super::logger::RunLog;

/// How long a process may take to clean up after SIGTERM before SIGKILL.
const KILL_GRACE: Duration = Duration::from_secs(5);

/// Set when this process is asked to stop (SIGTERM, SIGINT, SIGHUP).
static STOP: AtomicBool = AtomicBool::new(false);

/// Turn termination signals into a flag that every wait loop honours, so a
/// stopped run is still cleaned up and recorded.
pub fn catch_stop_signals() {
    ctrlc::set_handler(|| STOP.store(true, Ordering::SeqCst)).ok();
}

pub fn stop_requested() -> bool {
    STOP.load(Ordering::SeqCst)
}

/// Sleep that ends early (returning false) when a stop is requested.
pub fn sleep_unless_stopped(duration: Duration) -> bool {
    let deadline = Instant::now() + duration;
    loop {
        if stop_requested() {
            return false;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
}

/// How one attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    Exited(i32),
    TimedOut,
    Stopped,
}

/// Run a command to its end with output going to the log. A zero timeout
/// means no limit.
pub fn run(
    mut cmd: Command,
    stdin: Option<String>,
    timeout: Duration,
    log: &mut RunLog,
) -> Result<Ending> {
    cmd.stdout(Stdio::from(log.handle()?));
    cmd.stderr(Stdio::from(log.handle()?));
    // Never inherit stdin: a command that asks a question would hang.
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    own_process_group(&mut cmd);

    let mut child = cmd
        .spawn()
        .with_context(|| format!("could not start '{}'", cmd.get_program().to_string_lossy()))?;

    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        // On its own thread, since a child that does not read would block
        // us beyond any timeout.
        std::thread::spawn(move || pipe.write_all(text.as_bytes()).ok());
    }

    let started = Instant::now();
    let mut pause = Duration::from_millis(5);
    let ending = loop {
        if let Some(status) = child.try_wait()? {
            break Ending::Exited(exit_code(status));
        }
        if stop_requested() {
            terminate(&mut child);
            break Ending::Stopped;
        }
        if !timeout.is_zero() && started.elapsed() >= timeout {
            terminate(&mut child);
            break Ending::TimedOut;
        }
        log.pump();
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(100));
    };
    Ok(ending)
}

/// The exit code, or 128 + signal as shells report it.
fn exit_code(status: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    status.code().unwrap_or(-1)
}

/// SIGTERM the whole process group, then SIGKILL whatever is left.
fn terminate(child: &mut Child) {
    signal_group(child, false);
    let deadline = Instant::now() + KILL_GRACE;
    while Instant::now() < deadline {
        if !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    signal_group(child, true);
    child.kill().ok();
    child.wait().ok();
}

#[cfg(unix)]
fn signal_group(child: &Child, force: bool) {
    if let Ok(pid @ 1..) = i32::try_from(child.id()) {
        let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
        // SAFETY: plain syscall; the child leads its own process group.
        unsafe { libc::kill(-pid, signal) };
    }
}

#[cfg(not(unix))]
fn signal_group(_child: &Child, _force: bool) {}

/// Ask another schedx process to stop the run it is executing.
#[cfg(unix)]
pub fn request_stop(pid: u32) -> Result<()> {
    let pid = i32::try_from(pid).context("invalid process id")?;
    anyhow::ensure!(pid > 1, "invalid process id");
    // SAFETY: plain syscall without memory access.
    if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
        return Err(std::io::Error::last_os_error()).context("could not signal the running job");
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn request_stop(_pid: u32) -> Result<()> {
    anyhow::bail!("stopping a run is not supported on this platform")
}

#[cfg(unix)]
fn own_process_group(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    cmd.process_group(0);
}

#[cfg(not(unix))]
fn own_process_group(_cmd: &mut Command) {}

/// Start a schedx subprocess that outlives this one. Its diagnostics go to
/// schedx's own log.
pub fn spawn_detached(args: &[&str]) -> Result<()> {
    let exe = crate::util::exe::current().context("could not determine schedx binary path")?;
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null());
    let errors = crate::store::paths::internal_log_file()
        .and_then(|path| super::logger::open_rotating(&path));
    cmd.stderr(errors.map_or_else(|_| Stdio::null(), Stdio::from));

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    let mut child = cmd
        .spawn()
        .context("could not start a background process")?;
    // Reap it, or a long-lived parent (daemon, dashboard) collects zombies.
    std::thread::spawn(move || child.wait().ok());
    Ok(())
}
