//! Bringing jobs in line with a manifest (`schedx up`) and taking them away
//! again (`schedx down`).
//!
//! Lock discipline: yaml parsing, validation, and env expansion happen
//! before the lock; reading, planning, and applying happen under the one
//! state lock, so a plan never acts on stale state. A dry run reads without
//! the lock.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::engine::lock::FileLock;
use crate::error::{self, Kind};
use crate::fail;
use crate::manifest::Manifest;
use crate::manifest::parse::{
    ManifestIssue, derive_name_from_dir, is_valid_manifest_name, load_manifest,
};
use crate::manifest::plan::{Plan, PlanAction, UpdateReason, compute_plan, resolve_owned};
use crate::manifest::state::{
    AppliedJob, MANIFEST_STATE_SCHEMA_VERSION, ManifestState, delete_manifest_state,
    load_all_manifest_states, load_manifest_state, save_manifest_state,
};
use crate::model::job::{Job, JobState, JobStatus};
use crate::model::spec::JobSpec;
use crate::store::config::load_config;
use crate::store::{paths, state};
use crate::util::id::new_job_id;

/// One job in a report.
#[derive(Debug, Serialize)]
pub struct JobRef {
    pub name: String,
    /// `None` for creations in a dry run (no id generated).
    pub id: Option<String>,
    pub kind: String,
    pub schedule: String,
}

impl JobRef {
    fn from_spec(name: &str, id: Option<&str>, spec: &JobSpec) -> Self {
        Self {
            name: name.to_string(),
            id: id.map(str::to_string),
            kind: spec.action.kind_str().to_string(),
            schedule: spec.schedule_input.clone(),
        }
    }

    fn from_job(name: &str, job: &Job) -> Self {
        Self::from_spec(name, Some(&job.id), &JobSpec::of(job))
    }
}

#[derive(Debug, Serialize)]
pub struct UpReport {
    pub manifest: String,
    pub file: String,
    pub dry_run: bool,
    pub created: Vec<JobRef>,
    pub updated: Vec<JobRef>,
    pub recreated: Vec<JobRef>,
    pub removed: Vec<JobRef>,
    pub drift_corrected: Vec<JobRef>,
    pub unchanged: Vec<JobRef>,
    pub warnings: Vec<String>,
}

impl UpReport {
    pub fn changed_anything(&self) -> bool {
        [
            &self.created,
            &self.updated,
            &self.recreated,
            &self.removed,
            &self.drift_corrected,
        ]
        .iter()
        .any(|jobs| !jobs.is_empty())
    }
}

/// Reconcile the jobs of a manifest with its file.
pub fn up(file: &Path, dry_run: bool, force: bool) -> Result<UpReport> {
    let config = load_config()?;
    let lookup = |name: &str| std::env::var(name).ok();
    let manifest = load_manifest(file, &lookup, config.allow_insecure_http)
        .map_err(|issues| issues_error(&format!("Invalid manifest {}", file.display()), &issues))?;

    paths::ensure_dirs()?;
    let _lock = if dry_run {
        None
    } else {
        Some(FileLock::state()?)
    };

    let prior = load_manifest_state(&manifest.name)?;
    if let Some(prior) = &prior {
        if prior.manifest_path != manifest.path && !force {
            fail!(
                Usage,
                "The manifest name '{}' is already in use by {}.\n\
                 If this is a different set of jobs, give this manifest its own 'name:'.\n\
                 If you moved the file, run again with --force to accept the new path.",
                manifest.name,
                prior.manifest_path.display()
            );
        }
    }

    let mut live = state::load_state()?;
    let now = Utc::now();
    let plan = compute_plan(
        &manifest,
        prior.as_ref(),
        &live,
        config.default_timeout_seconds,
        now,
        force,
    )
    .map_err(|issues| issues_error(&format!("Cannot apply {}", file.display()), &issues))?;

    let ids = if dry_run {
        BTreeMap::new()
    } else {
        job_ids(&plan)
    };
    let report = up_report(&manifest, file, &plan, &live, &ids, dry_run);
    if dry_run {
        return Ok(report);
    }

    if !plan.is_noop() {
        for action in &plan.actions {
            let default_timeout = config.default_timeout_seconds;
            apply(&mut live, action, &manifest, &ids, default_timeout, now)?;
        }
        state::save_state(&live)?;
    }
    // Should this write get lost, the markers on the jobs themselves let the
    // next `up` recover.
    save_manifest_state(&applied_state(&manifest, &ids, now))?;
    Ok(report)
}

/// The id of every declared job after applying the plan, by name.
fn job_ids(plan: &Plan) -> BTreeMap<String, String> {
    plan.actions
        .iter()
        .filter_map(|action| match action {
            PlanAction::Create { name, .. } | PlanAction::Recreate { name, .. } => {
                Some((name.clone(), new_job_id()))
            }
            PlanAction::Update { name, job_id, .. } | PlanAction::Unchanged { name, job_id } => {
                Some((name.clone(), job_id.clone()))
            }
            PlanAction::Remove { .. } => None,
        })
        .collect()
}

fn applied_state(
    manifest: &Manifest,
    ids: &BTreeMap<String, String>,
    now: DateTime<Utc>,
) -> ManifestState {
    ManifestState {
        schema_version: MANIFEST_STATE_SCHEMA_VERSION,
        manifest_name: manifest.name.clone(),
        manifest_path: manifest.path.clone(),
        applied_at: now,
        jobs: manifest
            .jobs
            .iter()
            .map(|(name, spec)| {
                let applied = AppliedJob {
                    job_id: ids[name].clone(),
                    applied_spec: spec.clone(),
                    applied_at: now,
                };
                (name.clone(), applied)
            })
            .collect(),
    }
}

fn apply(
    live: &mut JobState,
    action: &PlanAction,
    manifest: &Manifest,
    ids: &BTreeMap<String, String>,
    default_timeout: u64,
    now: DateTime<Utc>,
) -> Result<()> {
    let create = |live: &mut JobState, name: &String, spec: &JobSpec| -> Result<()> {
        let mut job = spec.build(ids[name].clone(), Some(name.clone()), default_timeout, now)?;
        job.managed_by = Some(manifest.name.clone());
        live.jobs.insert(job.id.clone(), job);
        Ok(())
    };
    match action {
        PlanAction::Create { name, spec } => create(live, name, spec),
        PlanAction::Recreate {
            name,
            spec,
            old_job_id,
        } => {
            if let Some(old) = old_job_id {
                live.jobs.remove(old);
            }
            create(live, name, spec)
        }
        PlanAction::Update {
            name, job_id, spec, ..
        } => {
            let job = live
                .jobs
                .get_mut(job_id)
                .with_context(|| format!("job {job_id} disappeared while applying"))?;
            if spec.schedule_input != job.schedule_input {
                spec.reschedule(job, now)?;
            }
            // Archived contradicts "declared to exist".
            if job.status == JobStatus::Archived {
                job.status = JobStatus::Active;
            }
            spec.apply_to(job, default_timeout, now);
            job.name = Some(name.clone());
            job.managed_by = Some(manifest.name.clone());
            Ok(())
        }
        PlanAction::Remove { job_id, .. } => {
            live.jobs.remove(job_id);
            Ok(())
        }
        PlanAction::Unchanged { .. } => Ok(()),
    }
}

fn up_report(
    manifest: &Manifest,
    file: &Path,
    plan: &Plan,
    live: &JobState,
    ids: &BTreeMap<String, String>,
    dry_run: bool,
) -> UpReport {
    let mut report = UpReport {
        manifest: manifest.name.clone(),
        file: file.display().to_string(),
        dry_run,
        created: Vec::new(),
        updated: Vec::new(),
        recreated: Vec::new(),
        removed: Vec::new(),
        drift_corrected: Vec::new(),
        unchanged: Vec::new(),
        warnings: plan.warnings.clone(),
    };
    for action in &plan.actions {
        match action {
            PlanAction::Create { name, spec } => {
                let id = ids.get(name).map(String::as_str);
                report.created.push(JobRef::from_spec(name, id, spec));
            }
            PlanAction::Recreate { name, spec, .. } => {
                let id = ids.get(name).map(String::as_str);
                report.recreated.push(JobRef::from_spec(name, id, spec));
            }
            PlanAction::Update {
                name,
                job_id,
                spec,
                reason,
            } => {
                let list = match reason {
                    UpdateReason::SpecChanged => &mut report.updated,
                    UpdateReason::Drift => &mut report.drift_corrected,
                };
                list.push(JobRef::from_spec(name, Some(job_id), spec));
            }
            PlanAction::Remove { name, job_id } => {
                report
                    .removed
                    .push(JobRef::from_job(name, &live.jobs[job_id]));
            }
            PlanAction::Unchanged { name, job_id } => {
                report
                    .unchanged
                    .push(JobRef::from_job(name, &live.jobs[job_id]));
            }
        }
    }
    report
}

fn issues_error(headline: &str, issues: &[ManifestIssue]) -> anyhow::Error {
    let mut message = format!("{headline}:");
    for issue in issues {
        message.push_str("\n  ");
        message.push_str(&issue.context);
        message.push_str(": ");
        message.push_str(&issue.message.replace('\n', "\n    "));
    }
    // Issues of different kinds have no kind in common but "bad input".
    let kind = issues
        .iter()
        .map(|issue| issue.kind)
        .reduce(|a, b| if a == b { a } else { Kind::Usage })
        .unwrap_or(Kind::Usage);
    error::new(kind, message)
}

/// How `down` finds its manifest.
pub enum Target<'a> {
    File(&'a Path),
    Name(&'a str),
}

#[derive(Debug, Serialize)]
pub struct DownReport {
    pub manifest: String,
    pub dry_run: bool,
    pub removed: Vec<JobRef>,
    pub warnings: Vec<String>,
}

/// Remove the jobs that a manifest owns. Works without the yaml file too.
pub fn down(target: &Target, dry_run: bool, force: bool) -> Result<DownReport> {
    let name = match target {
        Target::File(file) => name_from_file(file)?,
        // The name becomes part of a path, so nothing else may get through.
        Target::Name(name) if is_valid_manifest_name(name) => (*name).to_string(),
        Target::Name(name) => fail!(Usage, "'{name}' is an invalid manifest name."),
    };

    paths::ensure_dirs()?;
    let _lock = if dry_run {
        None
    } else {
        Some(FileLock::state()?)
    };
    let prior = load_manifest_state(&name)?;
    if let (Target::File(file), Some(prior), false) = (target, &prior, force) {
        ensure_same_manifest(file, prior)?;
    }

    let live = state::load_state()?;
    let owned = resolve_owned(&name, prior.as_ref(), &live);
    if owned.is_empty() && prior.is_none() && matches!(target, Target::Name(_)) {
        fail!(NotFound, "Manifest '{name}' not found.");
    }

    // A marker alone does not prove that this very manifest made the job.
    let unproven: Vec<String> = owned
        .iter()
        .filter(|(_, job)| !job.verified && !force)
        .map(|(job_name, job)| format!("'{job_name}' ({})", job.job_id))
        .collect();
    if !unproven.is_empty() {
        fail!(
            Usage,
            "Job(s) {} are marked as belonging to '{name}', but no state file confirms this manifest owns them.\n\
             If it does (the state file was lost), run again with --force.",
            unproven.join(", ")
        );
    }

    let mut report = DownReport {
        manifest: name,
        dry_run,
        removed: Vec::new(),
        warnings: Vec::new(),
    };
    for (job_name, owned_job) in &owned {
        let job = &live.jobs[&owned_job.job_id];
        if let Some(run) = &job.in_flight {
            report.warnings.push(format!(
                "job '{job_name}' ({}) has run {} in flight; removing anyway",
                job.id, run.run_id
            ));
        }
        report.removed.push(JobRef::from_job(job_name, job));
    }

    if !dry_run {
        if !owned.is_empty() {
            state::update_state(|jobs| {
                for owned_job in owned.values() {
                    jobs.jobs.remove(&owned_job.job_id);
                }
                Ok(())
            })?;
        }
        delete_manifest_state(&report.manifest)?;
    }
    Ok(report)
}

/// The directory a manifest path points into.
fn directory_of(file: &Path) -> &Path {
    match file.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    }
}

/// Guard against removing the jobs of a namesake in another directory.
fn ensure_same_manifest(file: &Path, prior: &ManifestState) -> Result<()> {
    let same = match file.canonicalize() {
        Ok(path) => path == prior.manifest_path,
        // The yaml is gone; go by the directory it was in.
        Err(_) => directory_of(file)
            .canonicalize()
            .is_ok_and(|dir| Some(dir.as_path()) == prior.manifest_path.parent()),
    };
    if !same {
        fail!(
            Usage,
            "The manifest name '{name}' is already in use by {path}.\n\
             If you mean that one, run again with --manifest '{name}', or from its directory.\n\
             If you moved the file, run again with --force.",
            name = prior.manifest_name,
            path = prior.manifest_path.display(),
        );
    }
    Ok(())
}

/// Read only the name: `down` must work on a manifest that is broken, which
/// can be the very reason for taking it down.
fn name_from_file(file: &Path) -> Result<String> {
    #[derive(Deserialize)]
    struct NameOnly {
        name: Option<String>,
    }

    if let Ok(text) = std::fs::read_to_string(file) {
        let explicit = serde_norway::from_str::<NameOnly>(&text)
            .ok()
            .and_then(|parsed| parsed.name);
        match explicit {
            Some(name) if is_valid_manifest_name(&name) => return Ok(name),
            Some(name) => fail!(Usage, "'{name}' is an invalid manifest name."),
            None => {}
        }
    }
    let dir = directory_of(file);
    let dir = dir
        .canonicalize()
        .with_context(|| format!("failed to resolve {}", dir.display()))?;
    let name = derive_name_from_dir(&dir.join("schedx.yaml"));
    if name.is_empty() {
        fail!(
            Usage,
            "Cannot derive a manifest name from {}. Use --manifest <name>.",
            dir.display()
        );
    }
    Ok(name)
}

/// A manifest that is currently applied.
#[derive(Debug, Serialize)]
pub struct AppliedManifest {
    pub name: String,
    pub path: String,
    /// False when the yaml has been moved or deleted since.
    pub file_exists: bool,
    pub applied_at: DateTime<Utc>,
    pub jobs: Vec<String>,
}

pub fn list() -> Result<Vec<AppliedManifest>> {
    let states = load_all_manifest_states()?;
    Ok(states
        .into_iter()
        .map(|state| AppliedManifest {
            name: state.manifest_name,
            path: state.manifest_path.display().to_string(),
            file_exists: state.manifest_path.exists(),
            applied_at: state.applied_at,
            jobs: state.jobs.into_keys().collect(),
        })
        .collect())
}
