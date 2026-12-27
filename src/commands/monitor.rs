use anyhow::Result;
use chrono::Utc;

use crate::error::{self, Kind};
use crate::ops::health::{self, Finding, Severity};
use crate::ops::overview::{self, Overview};
use crate::output::time::format_relative;
use crate::output::{emit, text};

pub fn status(json: bool) -> Result<()> {
    let overview = overview::load(Utc::now())?;
    emit(json, &overview, || status_text(&overview))
}

fn status_text(overview: &Overview) -> String {
    let now = overview.now;
    let counts = &overview.jobs;
    let mut lines = vec![
        match &overview.scheduler {
            Some(beat) if beat.alive => format!(
                "✓ Scheduler running ({}, last tick {})",
                beat.source,
                format_relative(now, beat.last_tick_at)
            ),
            Some(beat) => format!(
                "✗ Scheduler stopped (last tick {}). Run: schedx doctor",
                format_relative(now, beat.last_tick_at)
            ),
            None => "✗ No scheduler has run yet. Run: schedx doctor".to_string(),
        },
        format!(
            "  {}: {} active, {} paused, {} completed",
            text::plural(counts.total, "job"),
            counts.active,
            counts.paused,
            counts.completed
        ),
        format!(
            "  Last 24 hours: {}, {} failed",
            text::plural(overview.last_24h.finished, "run"),
            overview.last_24h.failed
        ),
    ];

    let mut section = |title: &str, entries: Vec<String>| {
        if !entries.is_empty() {
            lines.push(String::new());
            lines.push(title.to_string());
            lines.extend(entries.into_iter().map(|entry| format!("  {entry}")));
        }
    };
    section(
        "Running",
        overview
            .running
            .iter()
            .map(|run| {
                let started = format_relative(now, run.run.started_at);
                format!("▶ {}, started {started}", run.job_name)
            })
            .collect(),
    );
    section(
        "Next",
        overview
            .upcoming
            .iter()
            .take(5)
            .map(|next| format!("{} {}", next.job_name, format_relative(now, next.at)))
            .collect(),
    );
    section(
        "Failing",
        overview
            .failing
            .iter()
            .map(|job| {
                format!(
                    "✗ {}, {} in a row. See: schedx logs {}",
                    job.job_name,
                    text::plural(job.consecutive_failures as usize, "failure"),
                    job.job_id
                )
            })
            .collect(),
    );
    lines.join("\n")
}

pub fn doctor(fix: bool, json: bool) -> Result<()> {
    let fixed = if fix {
        health::fix(Utc::now())
    } else {
        Vec::new()
    };
    let findings = health::diagnose(Utc::now());
    let count = |severity| findings.iter().filter(|f| f.severity == severity).count();
    let (errors, warnings) = (count(Severity::Error), count(Severity::Warn));

    let value = serde_json::json!({
        "fixed": fixed,
        "findings": findings,
        "error_count": errors,
        "warn_count": warnings,
    });
    emit(json, &value, || {
        let mut lines = fixed.clone();
        if fix {
            lines.push(String::new());
        }
        lines.extend(findings.iter().map(finding_text));
        if errors + warnings == 0 {
            lines.push("\nAll is well.".to_string());
        }
        lines.join("\n")
    })?;
    if errors > 0 {
        return Err(error::new(
            Kind::Internal,
            format!("{} found", text::plural(errors, "problem")),
        ));
    }
    Ok(())
}

fn finding_text(finding: &Finding) -> String {
    let symbol = match finding.severity {
        Severity::Ok => "✓",
        Severity::Warn => "!",
        Severity::Error => "✗",
    };
    let hint = finding
        .hint
        .as_ref()
        .map_or_else(String::new, |hint| format!("\n    {hint}"));
    format!("{symbol} {}{hint}", finding.message)
}
