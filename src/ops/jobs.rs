//! Creating and changing jobs. Every change happens under the state lock.

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::Serialize;

use super::job_input::{JobInput, resolve_dir, validate_name};
use crate::engine::lock::FileLock;
use crate::fail;
use crate::model::job::{Job, JobState, JobStatus};
use crate::model::spec::JobSpec;
use crate::schedule::describe::describe;
use crate::schedule::occurrence::upcoming;
use crate::schedule::parser::parse_schedule;
use crate::store::config::load_config;
use crate::store::{paths, state};
use crate::util::id::new_job_id;

/// More pending skips than this are surely a mistake; pausing is the tool
/// for "not for a long while".
const MAX_SKIPS: u32 = 1_000;

const MAX_PREVIEW: usize = 1_000;

/// Find a job by id or name.
pub fn find(id_or_name: &str) -> Result<Job> {
    let jobs = state::load_state()?;
    let id = resolve(&jobs, id_or_name)?;
    Ok(jobs.jobs[&id].clone())
}

fn resolve(jobs: &JobState, id_or_name: &str) -> Result<String> {
    if jobs.jobs.contains_key(id_or_name) {
        return Ok(id_or_name.to_string());
    }
    let named: Vec<&Job> = jobs
        .jobs
        .values()
        .filter(|job| job.name.as_deref() == Some(id_or_name))
        .collect();
    match named.as_slice() {
        [job] => Ok(job.id.clone()),
        [] => fail!(
            NotFound,
            "Job '{id_or_name}' not found. See all jobs: schedx list --all"
        ),
        // Only possible in state written by older versions.
        several => {
            let ids: Vec<&str> = several.iter().map(|job| job.id.as_str()).collect();
            fail!(
                Usage,
                "Several jobs are named '{id_or_name}'. Use an id: {}",
                ids.join(", ")
            )
        }
    }
}

/// Load a job, change it, and save it, all under the state lock.
fn modify(id_or_name: &str, change: impl FnOnce(&mut Job) -> Result<()>) -> Result<Job> {
    let _lock = FileLock::state()?;
    let mut jobs = state::load_state()?;
    let id = resolve(&jobs, id_or_name)?;
    let mut job = jobs.jobs[&id].clone();
    change(&mut job)?;
    job.updated_at = Utc::now();
    ensure_name_is_free(&jobs, &job)?;
    jobs.jobs.insert(id, job.clone());
    state::save_state(&jobs)?;
    Ok(job)
}

/// Names address jobs, so each may exist once and none may shadow an id.
fn ensure_name_is_free(jobs: &JobState, job: &Job) -> Result<()> {
    let Some(name) = &job.name else {
        return Ok(());
    };
    let holder = jobs
        .jobs
        .values()
        .filter(|other| other.id != job.id)
        .find(|other| other.name.as_ref() == Some(name) || other.id == *name);
    if let Some(other) = holder {
        fail!(
            Usage,
            "The name '{name}' is already used by job {} ({}).\n\
             Pick another name, or change that job: schedx edit {}",
            other.id,
            other.status,
            other.id
        );
    }
    Ok(())
}

/// Make a new working directory absolute (relative ones start at the home
/// directory, where jobs run by default) and insist that it exists.
fn resolve_workdir(input: &mut JobInput) -> Result<()> {
    let Some(dir) = input.workdir.as_mut().filter(|dir| !dir.trim().is_empty()) else {
        return Ok(());
    };
    let home = dirs::home_dir().unwrap_or_else(|| "/".into());
    let path = resolve_dir(dir, &home);
    if !path.is_dir() {
        fail!(Usage, "The directory does not exist: {}", path.display());
    }
    *dir = path.to_string_lossy().into_owned();
    Ok(())
}

pub fn create(mut input: JobInput) -> Result<Job> {
    let config = load_config()?;
    let name = input.name.take().filter(|name| !name.trim().is_empty());
    if let Some(name) = &name {
        validate_name(name)?;
    }
    resolve_workdir(&mut input)?;
    let spec = input.into_spec(config.allow_insecure_http)?;
    let job = spec.build(
        new_job_id(),
        name,
        config.default_timeout_seconds,
        Utc::now(),
    )?;

    paths::ensure_dirs()?;
    let _lock = FileLock::state()?;
    state::update_state(|jobs| {
        ensure_name_is_free(jobs, &job)?;
        jobs.jobs.insert(job.id.clone(), job.clone());
        Ok(())
    })?;
    Ok(job)
}

pub fn edit(id_or_name: &str, mut input: JobInput) -> Result<Job> {
    let config = load_config()?;
    let name = input.name.take();
    let reschedule = input.schedule.is_some();
    resolve_workdir(&mut input)?;
    modify(id_or_name, |job| {
        let now = Utc::now();
        if let Some(name) = name {
            if name.trim().is_empty() {
                job.name = None;
            } else {
                validate_name(&name)?;
                job.name = Some(name);
            }
        }
        let mut spec = JobSpec::of(job);
        input.change_spec(&mut spec, config.allow_insecure_http)?;
        spec.apply_to(job, config.default_timeout_seconds, now);
        if reschedule {
            spec.reschedule(job, now)?;
        }
        Ok(())
    })
}

/// How a schedule is understood, and when it would run from now on.
#[derive(Debug, Serialize)]
pub struct Preview {
    pub schedule: String,
    pub next_runs: Vec<DateTime<Utc>>,
}

pub fn preview(input: &str, count: usize) -> Result<Preview> {
    let now = Utc::now();
    let schedule = parse_schedule(input, now)?;
    Ok(Preview {
        schedule: describe(&schedule),
        next_runs: upcoming(&schedule, now, now, count.min(MAX_PREVIEW)),
    })
}

pub fn pause(id_or_name: &str) -> Result<Job> {
    modify(id_or_name, |job| match job.status {
        JobStatus::Active | JobStatus::Paused => {
            job.status = JobStatus::Paused;
            Ok(())
        }
        done => fail!(Usage, "The job is {done}; there is nothing to pause."),
    })
}

/// Continue a paused job. Runs missed in the meantime are not made up for.
pub fn resume(id_or_name: &str) -> Result<Job> {
    modify(id_or_name, |job| match job.status {
        JobStatus::Active => Ok(()),
        JobStatus::Paused => {
            job.status = JobStatus::Active;
            if !job.is_one_shot() {
                job.last_scheduled_at = Some(Utc::now());
            }
            Ok(())
        }
        done => fail!(
            Usage,
            "The job is {done}. Give it a new schedule to use it again:\n  \
             schedx edit {} --schedule 'in 1h'",
            job.id
        ),
    })
}

/// Skip the next `times` scheduled runs, on top of those already skipped.
pub fn skip(id_or_name: &str, times: u32) -> Result<Job> {
    modify(id_or_name, |job| {
        if job.status != JobStatus::Active {
            fail!(Usage, "The job is {}, not active.", job.status);
        }
        if job.is_one_shot() {
            fail!(
                Usage,
                "A one-shot job has only one run. Pause or remove it instead."
            );
        }
        let total = job.skip_remaining.saturating_add(times);
        if times == 0 || total > MAX_SKIPS {
            fail!(
                Usage,
                "Between 1 and {MAX_SKIPS} runs can be skipped. To stop a job for longer, pause it."
            );
        }
        job.skip_remaining = total;
        Ok(())
    })
}

/// Take back all pending skips.
pub fn clear_skips(id_or_name: &str) -> Result<Job> {
    modify(id_or_name, |job| {
        job.skip_remaining = 0;
        Ok(())
    })
}

/// Remove a job. Its past runs stay in the history until they expire.
pub fn remove(id_or_name: &str) -> Result<Job> {
    let _lock = FileLock::state()?;
    let mut jobs = state::load_state()?;
    let id = resolve(&jobs, id_or_name)?;
    let job = jobs.jobs.remove(&id).expect("resolved from this state");
    state::save_state(&jobs)?;
    Ok(job)
}
