//! One scheduler tick: find due jobs, claim them, start them.

use std::fs;

use anyhow::Result;
use chrono::{DateTime, Duration, Utc};

use crate::engine::lock::FileLock;
use crate::engine::{executor, leftovers, logger, process};
use crate::model::config::AppConfig;
use crate::model::job::{InFlightRun, Job, JobState, JobStatus};
use crate::model::run_record::{LastRun, RunRecord, RunStatus, Trigger};
use crate::schedule::occurrence::next_after;
use crate::store::config::load_config_or_default;
use crate::store::heartbeat::{self, Heartbeat};
use crate::store::{history, paths, state};
use crate::util::id::new_run_id;

/// A claim this old whose job is not running belongs to a dead process.
const LOST_CLAIM_AFTER_SECONDS: i64 = 30;

/// After a long overlap, record at most this many missed occurrences.
const MAX_OVERLAP_RECORDS: usize = 50;

/// Archived one-shots disappear after this long.
const PURGE_ARCHIVED_AFTER_DAYS: i64 = 90;

struct Claim {
    job_id: String,
    run: InFlightRun,
}

/// What a tick decided while it held the state lock, to act on afterwards.
#[derive(Default)]
struct Decisions {
    changed: bool,
    claims: Vec<Claim>,
    records: Vec<RunRecord>,
    /// Lost runs, with the job's failure streak.
    lost: Vec<(RunRecord, u32)>,
}

/// Run one tick. `source` names what drives it, for the health check.
/// Returns when the next job is due, if any.
pub fn dispatch(now: DateTime<Utc>, source: &str) -> Result<Option<DateTime<Utc>>> {
    let Some(_dispatch_lock) = FileLock::try_dispatch()? else {
        return Ok(None);
    };
    let config = load_config_or_default();
    let maintain = beat(now, source);

    let mut decisions = Decisions::default();
    let next_due = {
        let _state_lock = FileLock::state()?;
        let mut jobs = state::load_state()?;
        recover_lost_claims(&mut jobs, now, &mut decisions);
        for job in jobs.jobs.values_mut() {
            decisions.changed |= job.recount_if_ahead(now);
            // One broken job must not keep the others from running.
            if let Err(e) = plan_job(job, now, &mut decisions) {
                complain(now, &format!("skipping job {}: {e:#}", job.id));
            }
        }
        if maintain {
            retire_finished_jobs(&mut jobs, now, &config, &mut decisions);
        }
        if decisions.changed {
            state::save_state(&jobs)?;
        }
        jobs.jobs
            .values()
            .filter_map(|job| job.next_run(now))
            .filter(|t| *t > now)
            .min()
    };

    for record in &decisions.records {
        history::append_record(record)?;
    }
    report_lost(&decisions.lost)?;
    for claim in &decisions.claims {
        if let Err(e) = spawn_run(claim) {
            complain(now, &format!("could not start job {}: {e:#}", claim.job_id));
            fail_claim(claim, now)?;
        }
    }
    if maintain {
        maintenance(now, &config);
    }
    Ok(next_due)
}

/// Report a problem to whoever reads the output of the scheduler.
fn complain(now: DateTime<Utc>, message: &str) {
    eprintln!("[{}] {message}", now.format("%Y-%m-%d %H:%M:%S UTC"));
}

/// Leave a sign of life. Returns whether hourly maintenance is due.
fn beat(now: DateTime<Utc>, source: &str) -> bool {
    let last = heartbeat::load().and_then(|h| h.last_maintenance_at);
    let maintain = last.is_none_or(|t| now - t >= Duration::hours(1) || t > now);
    let result = heartbeat::save(&Heartbeat {
        last_tick_at: now,
        source: source.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        path: std::env::var("PATH").unwrap_or_default(),
        last_maintenance_at: if maintain { Some(now) } else { last },
    });
    if let Err(e) = result {
        complain(now, &format!("could not write heartbeat: {e:#}"));
    }
    maintain
}

/// Decide what one job needs right now.
fn plan_job(job: &mut Job, now: DateTime<Utc>, out: &mut Decisions) -> Result<()> {
    if job.status != JobStatus::Active {
        return Ok(());
    }

    if let Some(claim) = &job.in_flight {
        // Claimed but not started yet, or lost: nothing to decide here.
        if job.is_one_shot() || !FileLock::is_job_locked(&job.id) {
            return Ok(());
        }
        let after = job.anchor().max(claim.scheduled_for);
        return record_overlaps(job, after, now, out);
    }

    let Some(due) = job.due_at(now)? else {
        return Ok(());
    };
    if job.skip_remaining > 0 && !job.is_one_shot() {
        job.skip_remaining -= 1;
        job.last_scheduled_at = Some(due);
        out.changed = true;
        return Ok(());
    }
    if FileLock::is_job_locked(&job.id) {
        // A manual run is in progress. A one-shot simply waits for it.
        if job.is_one_shot() {
            return Ok(());
        }
        return record_overlaps(job, job.anchor(), now, out);
    }

    let run = InFlightRun {
        run_id: new_run_id(),
        scheduled_for: due,
        claimed_at: now,
    };
    job.in_flight = Some(run.clone());
    out.changed = true;
    out.claims.push(Claim {
        job_id: job.id.clone(),
        run,
    });
    Ok(())
}

/// Note every occurrence that passes while the job is still running.
fn record_overlaps(
    job: &mut Job,
    after: DateTime<Utc>,
    now: DateTime<Utc>,
    out: &mut Decisions,
) -> Result<()> {
    // Intervals count from the last scheduled time, so `after` is on beat.
    let mut cursor = after;
    let mut seen = 0;
    while let Some(due) = next_after(&job.schedule, after, cursor)?.filter(|t| *t <= now) {
        cursor = due;
        seen += 1;
        if seen > MAX_OVERLAP_RECORDS {
            cursor = job.due_at(now)?.unwrap_or(due);
            break;
        }
        if job.skip_remaining > 0 {
            job.skip_remaining -= 1;
        } else {
            out.records.push(executor::skipped_overlap(job, due, now));
        }
    }
    if seen > 0 {
        job.last_scheduled_at = Some(cursor);
        out.changed = true;
    }
    Ok(())
}

/// Clean up after runs whose process died (crash, reboot, OOM kill).
fn recover_lost_claims(jobs: &mut JobState, now: DateTime<Utc>, out: &mut Decisions) {
    for job in jobs.jobs.values_mut() {
        let Some(claim) = job.in_flight.clone() else {
            continue;
        };
        let age = now - claim.claimed_at;
        // A claim from the future means the clock was set back.
        let lost = age >= Duration::seconds(LOST_CLAIM_AFTER_SECONDS) || age < Duration::zero();
        if lost && !FileLock::is_job_locked(&job.id) {
            out.lost.push(give_up_claim(job, &claim, now));
            out.changed = true;
        }
    }
}

/// Turn a claim that will never finish into a failed run.
fn give_up_claim(job: &mut Job, claim: &InFlightRun, now: DateTime<Utc>) -> (RunRecord, u32) {
    // The run may have got as far as creating its log.
    let log_path = format!("logs/{}/{}.log", job.id, claim.run_id);
    let has_log = paths::schedx_home().is_ok_and(|home| home.join(&log_path).exists());
    let record = RunRecord {
        run_id: claim.run_id.clone(),
        job_id: job.id.clone(),
        job_name: job.name.clone(),
        trigger: Trigger::Scheduled,
        scheduled_for: claim.scheduled_for,
        started_at: claim.claimed_at.min(now),
        finished_at: now,
        status: RunStatus::InternalError,
        exit_code: None,
        log_path: if has_log { log_path } else { String::new() },
        failed_run_id: None,
        error_message: Some("the run disappeared without a result (crash or reboot?)".to_string()),
        attempts: 1,
    };
    job.in_flight = None;
    job.updated_at = now;
    job.last_run = Some(LastRun::from(&record));
    job.consecutive_failures = job.consecutive_failures.saturating_add(1);
    if !job.is_one_shot() {
        job.last_scheduled_at = job.last_scheduled_at.max(Some(claim.scheduled_for));
    } else if !job.may_retry_lost_run() {
        job.last_scheduled_at = Some(claim.scheduled_for);
        job.status = JobStatus::Completed;
        job.completed_at = Some(now);
    }
    (record, job.consecutive_failures)
}

fn report_lost(lost: &[(RunRecord, u32)]) -> Result<()> {
    for (record, streak) in lost {
        leftovers::end(&record.job_id);
        history::append_record(record)?;
        executor::report_failure(record, *streak);
    }
    Ok(())
}

/// Recover lost runs outside a tick. Returns how many there were.
pub fn recover_now(now: DateTime<Utc>) -> Result<usize> {
    let mut decisions = Decisions::default();
    {
        let _state_lock = FileLock::state()?;
        let mut jobs = state::load_state()?;
        recover_lost_claims(&mut jobs, now, &mut decisions);
        if decisions.changed {
            state::save_state(&jobs)?;
        }
    }
    report_lost(&decisions.lost)?;
    Ok(decisions.lost.len())
}

fn fail_claim(claim: &Claim, now: DateTime<Utc>) -> Result<()> {
    let mut lost = Vec::new();
    {
        let _state_lock = FileLock::state()?;
        state::update_state(|jobs| {
            if let Some(job) = jobs.jobs.get_mut(&claim.job_id) {
                lost.push(give_up_claim(job, &claim.run, now));
            }
            Ok(())
        })?;
    }
    report_lost(&lost)
}

fn spawn_run(claim: &Claim) -> Result<()> {
    process::spawn_detached(&[
        "_exec",
        &claim.job_id,
        "--scheduled-for",
        &claim.run.scheduled_for.to_rfc3339(),
        "--trigger",
        "scheduled",
        "--run-id",
        &claim.run.run_id,
    ])
}

/// Archive one-shots a while after they completed, and later drop them.
/// Manifest-owned ones stay: `schedx up` needs them to know they ran.
fn retire_finished_jobs(
    jobs: &mut JobState,
    now: DateTime<Utc>,
    config: &AppConfig,
    out: &mut Decisions,
) {
    if config.archive_after_hours == 0 {
        return;
    }
    let hours = i64::try_from(config.archive_after_hours).unwrap_or(i64::MAX);
    let archive_before = now - Duration::hours(hours.min(24 * 365 * 10));
    for job in jobs.jobs.values_mut() {
        if job.status == JobStatus::Completed
            && job.completed_at.unwrap_or(job.updated_at) <= archive_before
        {
            job.status = JobStatus::Archived;
            job.updated_at = now;
            out.changed = true;
        }
    }
    let purge_before = now - Duration::days(PURGE_ARCHIVED_AFTER_DAYS);
    let before = jobs.jobs.len();
    jobs.jobs.retain(|_, job| {
        job.status != JobStatus::Archived
            || job.managed_by.is_some()
            || job.updated_at > purge_before
    });
    out.changed |= jobs.jobs.len() != before;
}

/// Hourly housekeeping. Best effort: never stops the scheduler.
fn maintenance(now: DateTime<Utc>, config: &AppConfig) {
    let logs = logger::cleanup_old_logs(now - Duration::days(config.log_retention_days.into()));
    let runs = history::compact(now - Duration::days(config.history_retention_days.into()));
    for (what, result) in [
        ("logs", logs),
        ("history", runs),
        ("locks", drop_old_locks()),
    ] {
        if let Err(e) = result {
            complain(now, &format!("could not clean up {what}: {e:#}"));
        }
    }
}

/// Lock files of deleted jobs, and per-run ones left by older versions.
fn drop_old_locks() -> Result<()> {
    let jobs = state::load_state()?;
    for entry in fs::read_dir(paths::locks_dir()?)?.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let orphaned = name.starts_with("fallback-r_")
            || name
                .strip_prefix("job-")
                .and_then(|rest| rest.strip_suffix(".lock"))
                .is_some_and(|id| !jobs.jobs.contains_key(id));
        if orphaned {
            fs::remove_file(entry.path()).ok();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;
    use crate::model::action::Action;
    use crate::model::schedule::JobSchedule;

    fn every_ten_seconds(created_at: DateTime<Utc>) -> Job {
        Job::new(
            "job".to_string(),
            "every 10s".to_string(),
            JobSchedule::RecurringInterval { every_seconds: 10 },
            Action::Run {
                command: "echo hi".to_string(),
                shell: false,
                workdir: None,
            },
            created_at,
        )
    }

    #[test]
    fn overlaps_follow_the_claim_without_duplicates() {
        let start = Utc.with_ymd_and_hms(2026, 3, 11, 22, 0, 0).unwrap();
        let at = |s| start + Duration::seconds(s);
        let mut job = every_ten_seconds(start);
        let mut out = Decisions::default();

        record_overlaps(&mut job, at(10), at(35), &mut out).unwrap();
        record_overlaps(&mut job, at(30), at(41), &mut out).unwrap();
        let times: Vec<_> = out.records.iter().map(|r| r.scheduled_for).collect();
        assert_eq!(times, vec![at(20), at(30), at(40)]);
        assert_eq!(job.last_scheduled_at, Some(at(40)));
    }

    #[test]
    fn overlap_records_are_capped_but_the_schedule_catches_up() {
        let start = Utc.with_ymd_and_hms(2026, 3, 11, 22, 0, 0).unwrap();
        let mut job = every_ten_seconds(start);
        let mut out = Decisions::default();
        let now = start + Duration::seconds(100_005);

        record_overlaps(&mut job, start, now, &mut out).unwrap();
        assert_eq!(out.records.len(), MAX_OVERLAP_RECORDS);
        assert_eq!(
            job.last_scheduled_at,
            Some(start + Duration::seconds(100_000))
        );
    }

    #[test]
    fn a_lost_one_shot_is_retried_then_given_up() {
        let now = Utc.with_ymd_and_hms(2026, 3, 11, 22, 0, 0).unwrap();
        let mut job = every_ten_seconds(now);
        job.schedule = JobSchedule::OneShot { fire_at: now };
        let claim = InFlightRun {
            run_id: "r_1".to_string(),
            scheduled_for: now,
            claimed_at: now,
        };
        for expected in [JobStatus::Active, JobStatus::Active, JobStatus::Completed] {
            job.in_flight = Some(claim.clone());
            give_up_claim(&mut job, &claim, now + Duration::minutes(1));
            assert_eq!(job.status, expected);
        }
    }
}
