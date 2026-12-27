use std::io::Write;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use chrono::Utc;

use crate::engine::logger;
use crate::fail;
use crate::model::run_record::RunStatus;
use crate::ops::{jobs, runs};
use crate::output::time::format_seconds_short;
use crate::output::view::RunView;
use crate::output::{emit, print_line, text};
use crate::store::{history, running};

pub fn run(id_or_name: &str, detach: bool, json: bool) -> Result<()> {
    let job = jobs::find(id_or_name)?;
    let name = job.display_name();
    if detach {
        let run_id = runs::start(&job)?;
        let value = serde_json::json!({ "job_id": job.id, "run_id": run_id });
        return emit(json, &value, || {
            format!("Started {name}. Follow it: schedx logs -f {}", job.id)
        });
    }

    let record = runs::run_in_foreground(&job, !json)?;
    let duration = format_seconds_short(record.duration_ms());
    if json {
        emit(true, &RunView::new(&record, Utc::now()), String::new)?;
    }
    if record.status != RunStatus::Success {
        let status = record.status.as_str().replace('_', " ");
        let reason = record
            .error_message
            .or(record.exit_code.map(|code| format!("exit code {code}")))
            .map_or_else(String::new, |reason| format!(": {reason}"));
        fail!(JobFailed, "{name} {status} after {duration}{reason}")
    }
    if !json {
        // Apart from the job's own output on stdout.
        eprintln!(
            "{} {name} succeeded after {duration}",
            text::symbol("success")
        );
    }
    Ok(())
}

pub fn stop(id_or_name: &str, json: bool) -> Result<()> {
    let run = runs::stop(id_or_name)?;
    emit(json, &run, || format!("Stopped run {}.", run.run_id))
}

pub fn logs(
    id_or_name: &str,
    run_id: Option<String>,
    lines: Option<usize>,
    follow: bool,
    json: bool,
) -> Result<()> {
    let job = jobs::find(id_or_name)?;
    let Some(run_id) = run_id.map_or_else(|| runs::latest_with_log(&job), |id| Ok(Some(id)))?
    else {
        fail!(NotFound, "'{}' has not run yet.", job.display_name());
    };
    let path = runs::log_path(&job.id, &run_id)?;

    if follow {
        if json {
            fail!(Usage, "--follow cannot be combined with --json.");
        }
        return follow_log(&path, &job.id, &run_id);
    }
    let content = logger::read_text(&path, lines)?;
    if json {
        let value = serde_json::json!({
            "job_id": job.id,
            "run_id": run_id,
            "path": path,
            "content": content,
        });
        return emit(true, &value, String::new);
    }
    print_line(content.trim_end_matches('\n'))
}

fn follow_log(path: &Path, job_id: &str, run_id: &str) -> Result<()> {
    let mut offset = 0;
    loop {
        // Checked first, so that output written until the end is not missed.
        let is_running = running::get(job_id).is_some_and(|run| run.run_id == run_id);
        let (bytes, end) = logger::read_from(path, offset, u64::MAX)?;
        offset = end;
        let mut out = std::io::stdout().lock();
        out.write_all(&bytes)?;
        out.flush()?;
        if !is_running {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

pub fn history(
    id_or_name: Option<&str>,
    limit: usize,
    only_failed: bool,
    json: bool,
) -> Result<()> {
    // Runs of removed jobs can still be looked up by job id.
    let job_id = id_or_name.map(|key| match jobs::find(key) {
        Ok(job) => job.id,
        Err(_) => key.to_string(),
    });
    let read_limit = (!only_failed).then_some(limit);
    let mut records = history::load_records(job_id.as_deref(), read_limit)?;
    if only_failed {
        records.retain(|record| record.status.is_failure());
        records.truncate(limit);
    }
    if let (Some(key), true) = (id_or_name, records.is_empty()) {
        // Tell a job without runs from a typo.
        jobs::find(key)?;
    }
    let now = Utc::now();
    let views: Vec<RunView> = records.iter().map(|r| RunView::new(r, now)).collect();
    emit(json, &views, || text::run_table(&views))
}
