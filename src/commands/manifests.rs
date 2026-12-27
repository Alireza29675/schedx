use std::path::Path;

use anyhow::Result;

use crate::backend;
use crate::ops::manifests::{self, DownReport, JobRef, Target, UpReport};
use crate::output::emit;
use crate::output::text::plural;

pub fn up(file: &Path, dry_run: bool, force: bool, json: bool) -> Result<()> {
    let report = manifests::up(file, dry_run, force)?;
    emit(json, &report, || up_text(&report))?;
    print_warnings(&report.warnings);
    if !dry_run && report.changed_anything() {
        for note in backend::ensure_running().notes {
            eprintln!("Note: {note}");
        }
    }
    Ok(())
}

pub fn down(
    file: &Path,
    manifest: Option<&str>,
    dry_run: bool,
    force: bool,
    json: bool,
) -> Result<()> {
    let target = manifest.map_or(Target::File(file), Target::Name);
    let report = manifests::down(&target, dry_run, force)?;
    emit(json, &report, || down_text(&report))?;
    print_warnings(&report.warnings);
    Ok(())
}

fn print_warnings(warnings: &[String]) {
    for warning in warnings {
        eprintln!("Warning: {warning}");
    }
}

fn job_line(symbol: &str, action: &str, job: &JobRef) -> String {
    let id = job.id.as_deref().unwrap_or("new");
    format!("{symbol} {action} {} [{}] ({id})", job.name, job.kind)
}

fn up_text(report: &UpReport) -> String {
    if !report.changed_anything() {
        return format!(
            "No changes. {} up to date for manifest '{}'.",
            plural(report.unchanged.len(), "job"),
            report.manifest
        );
    }
    let would = if report.dry_run { "would " } else { "" };
    let groups = [
        ("+", "create", &report.created),
        ("↻", "recreate", &report.recreated),
        ("~", "update", &report.updated),
        ("!", "correct drift on", &report.drift_corrected),
        ("-", "remove", &report.removed),
    ];
    let mut lines: Vec<String> = groups
        .iter()
        .flat_map(|(symbol, verb, jobs)| {
            jobs.iter()
                .map(move |job| job_line(symbol, &format!("{would}{verb}"), job))
        })
        .collect();
    let counts: Vec<String> = [
        ("created", &report.created),
        ("recreated", &report.recreated),
        ("updated", &report.updated),
        ("drift-corrected", &report.drift_corrected),
        ("removed", &report.removed),
        ("unchanged", &report.unchanged),
    ]
    .iter()
    .filter(|(_, jobs)| !jobs.is_empty())
    .map(|(what, jobs)| format!("{} {what}", jobs.len()))
    .collect();
    lines.push(format!(
        "{} manifest '{}': {}.",
        if report.dry_run {
            "Plan for"
        } else {
            "Applied"
        },
        report.manifest,
        counts.join(", ")
    ));
    lines.join("\n")
}

fn down_text(report: &DownReport) -> String {
    if report.removed.is_empty() {
        return format!("Nothing to bring down for manifest '{}'.", report.manifest);
    }
    let (verb, summary) = if report.dry_run {
        ("would remove", "would be removed")
    } else {
        ("removed", "removed")
    };
    let mut lines: Vec<String> = report
        .removed
        .iter()
        .map(|job| job_line("-", verb, job))
        .collect();
    lines.push(format!(
        "Manifest '{}': {} {summary}.",
        report.manifest,
        plural(report.removed.len(), "job")
    ));
    lines.join("\n")
}
