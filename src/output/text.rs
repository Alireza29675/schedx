//! Human-readable output.

use chrono::{DateTime, Utc};

use super::table::{Table, truncate};
use super::time::{format_datetime, format_relative, format_seconds_short};
use super::view::{ActionView, JobView, RunView};
use crate::schedule::duration::format_seconds;

/// A symbol that makes a state recognizable at a glance.
pub fn symbol(status: &str) -> &'static str {
    match status {
        "success" | "ok" => "✓",
        "failed" | "internal_error" | "timeout" | "error" => "✗",
        "running" => "▶",
        "paused" => "‖",
        "skipped_overlap" | "cancelled" => "–",
        "warn" => "!",
        "active" => "●",
        _ => "○",
    }
}

/// `✓ success`, with underscores as spaces.
pub fn status_text(status: &str) -> String {
    format!("{} {}", symbol(status), status.replace('_', " "))
}

pub fn plural(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

pub fn job_table(jobs: &[JobView], failure_threshold: u32, now: DateTime<Utc>) -> String {
    if jobs.is_empty() {
        return "No jobs yet. Add one: schedx add 'every day at 9am' --run 'echo hello'"
            .to_string();
    }
    let mut table = Table::new(&[
        ("ID", 8),
        ("NAME", 28),
        ("STATUS", 12),
        ("SCHEDULE", 34),
        ("NEXT RUN", 28),
        ("LAST RUN", 40),
    ]);
    for job in jobs {
        table.row(vec![
            job.id.clone(),
            job.name
                .clone()
                .unwrap_or_else(|| truncate(&job.action.summary(), 28)),
            status_text(if job.running.is_some() {
                "running"
            } else {
                &job.status
            }),
            job.schedule.clone(),
            next_run_cell(job, now),
            last_run_cell(job, failure_threshold, now),
        ]);
    }
    table.render()
}

fn next_run_cell(job: &JobView, now: DateTime<Utc>) -> String {
    match job.next_run {
        Some(next) if job.skip_remaining > 0 => {
            format!("{} (skips {})", due_in(next, now), job.skip_remaining)
        }
        Some(next) => due_in(next, now),
        None => "–".to_string(),
    }
}

fn due_in(next: DateTime<Utc>, now: DateTime<Utc>) -> String {
    if next <= now {
        "due now".to_string()
    } else {
        format_relative(now, next)
    }
}

fn last_run_cell(job: &JobView, failure_threshold: u32, now: DateTime<Utc>) -> String {
    let (Some(status), Some(at)) = (&job.last_run_status, job.last_run_at) else {
        return "never".to_string();
    };
    let streak = if failure_threshold > 0 && job.consecutive_failures >= failure_threshold {
        format!(" ({} times in a row)", job.consecutive_failures)
    } else {
        String::new()
    };
    format!(
        "{}, {}{streak}",
        status_text(status),
        format_relative(at, now).replace("in ", "")
    )
}

pub fn job_detail(job: &JobView, now: DateTime<Utc>) -> String {
    let mut out = Details::default();
    out.line("Job", format!("{} ({})", job.display_name(), job.id));
    let status = match &job.running {
        Some(run) => format!(
            "{}, running since {}",
            job.status,
            format_datetime(run.started_at)
        ),
        None => job.status.clone(),
    };
    out.line("Status", status);
    out.line(
        "Schedule",
        if job.schedule.eq_ignore_ascii_case(&job.schedule_input) {
            job.schedule.clone()
        } else {
            format!("{}  ({})", job.schedule, job.schedule_input)
        },
    );
    if let Some(next) = job.next_run {
        let skips = match job.skip_remaining {
            0 => String::new(),
            n => format!(", after skipping {}", plural(n as usize, "run")),
        };
        let relative = due_in(next, now);
        out.line(
            "Next run",
            format!("{} ({relative}){skips}", format_datetime(next)),
        );
    }

    action_lines(&job.action, &mut out);
    out.pairs("Environment", &job.env, "=");
    out.line(
        "Timeout",
        match job.timeout_seconds {
            0 => "none".to_string(),
            seconds => format_seconds(seconds),
        },
    );
    if job.retries > 0 {
        out.line(
            "Retries",
            format!(
                "{}, first after {}",
                job.retries,
                format_seconds(job.retry_delay_seconds)
            ),
        );
    }
    if let Some(command) = &job.on_failure {
        let shell = if job.on_failure_shell {
            " (in a shell)"
        } else {
            ""
        };
        out.line("On failure", format!("{command}{shell}"));
    }
    if !job.tags.is_empty() {
        out.line("Tags", job.tags.join(", "));
    }
    if let Some(manifest) = &job.managed_by {
        out.line("Manifest", manifest.clone());
    }

    out.line("Runs", job.run_count.to_string());
    if let (Some(status), Some(at)) = (&job.last_run_status, job.last_run_at) {
        out.line(
            "Last run",
            format!("{}, {}", status_text(status), format_datetime(at)),
        );
    }
    if let Some(message) = &job.last_run_error_message {
        out.line("Last error", message.clone());
    }
    if job.consecutive_failures > 1 {
        out.line(
            "Failing",
            format!("{} times in a row", job.consecutive_failures),
        );
    }
    out.line("Created", format_datetime(job.created_at));
    out.text
}

fn action_lines(action: &ActionView, out: &mut Details) {
    match action {
        ActionView::Run {
            command,
            shell,
            workdir,
        } => {
            let suffix = if *shell { " (in a shell)" } else { "" };
            out.line("Command", format!("{command}{suffix}"));
            out.optional("Directory", workdir.as_ref());
        }
        ActionView::Prompt {
            text,
            agent,
            workdir,
        } => {
            out.line("Prompt", text.clone());
            out.line("Agent", agent.clone().unwrap_or("(default)".to_string()));
            out.optional("Directory", workdir.as_ref());
        }
        ActionView::Webhook {
            url,
            method,
            headers,
            body,
        } => {
            out.line("Webhook", format!("{method} {url}"));
            out.pairs("Headers", headers.iter().map(|(k, v)| (k, v)), ": ");
            out.optional("Body", body.as_ref());
        }
    }
}

/// `Label:  value` lines with aligned values.
#[derive(Default)]
struct Details {
    text: String,
}

impl Details {
    const INDENT: usize = 13;

    fn line(&mut self, label: &str, value: impl AsRef<str>) {
        if !self.text.is_empty() {
            self.text.push('\n');
        }
        let label = format!("{label}:");
        // Further lines of a value line up with its first one.
        let next_line = format!("\n{}", " ".repeat(Self::INDENT));
        let value = value.as_ref().trim_end().replace('\n', &next_line);
        self.text
            .push_str(&format!("{label:<width$}{value}", width = Self::INDENT));
    }

    fn optional(&mut self, label: &str, value: Option<&String>) {
        if let Some(value) = value {
            self.line(label, value);
        }
    }

    fn pairs<'a>(
        &mut self,
        label: &str,
        pairs: impl IntoIterator<Item = (&'a String, &'a String)>,
        separator: &str,
    ) {
        let lines: Vec<String> = pairs
            .into_iter()
            .map(|(key, value)| format!("{key}{separator}{value}"))
            .collect();
        if !lines.is_empty() {
            self.line(label, lines.join("\n"));
        }
    }
}

pub fn run_table(runs: &[RunView]) -> String {
    if runs.is_empty() {
        return "No runs yet.".to_string();
    }
    let mut table = Table::new(&[
        ("FINISHED", 24),
        ("JOB", 28),
        ("STATUS", 18),
        ("TOOK", 9),
        ("TRIGGER", 10),
        ("RUN", 28),
        ("NOTE", 60),
    ]);
    for run in runs {
        table.row(vec![
            format_datetime(run.finished_at),
            run.job_name.clone().unwrap_or_else(|| run.job_id.clone()),
            status_text(&run.status),
            format_seconds_short(run.duration_ms),
            run.trigger.clone(),
            run.run_id.clone(),
            run_note(run),
        ]);
    }
    table.render()
}

fn run_note(run: &RunView) -> String {
    let mut notes = Vec::new();
    match (&run.error_message, run.exit_code) {
        (Some(message), _) => notes.push(message.clone()),
        (None, Some(code)) if code != 0 => notes.push(format!("exit code {code}")),
        _ => {}
    }
    if run.attempts > 1 {
        notes.push(format!("{} attempts", run.attempts));
    }
    notes.join(", ")
}
