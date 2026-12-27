use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;

use anyhow::{Context, Result};
use chrono::Utc;

use crate::backend;
use crate::cli::{AddArgs, EditArgs, JobOptions};
use crate::fail;
use crate::model::job::{Job, JobStatus};
use crate::ops::job_input::{JobInput, parse_env, parse_header, resolve_dir};
use crate::ops::{health, jobs};
use crate::output::time::format_datetime_with_relative;
use crate::output::view::JobView;
use crate::output::{emit, print_line, text};
use crate::schedule::describe::describe;
use crate::store::config::load_config_or_default;
use crate::store::state;

pub fn add(args: AddArgs, json: bool) -> Result<()> {
    let command = match (args.run, args.command_line.as_slice()) {
        (run, []) => run,
        (None, words) => Some(shell_words::join(words)),
        (Some(_), _) => fail!(
            Usage,
            "Give the command either with --run or after --, not both."
        ),
    };
    let runs_locally = args.webhook.is_none();
    let mut input = JobInput {
        name: args.name,
        schedule: Some(args.schedule),
        command: text_or_stdin(command)?,
        prompt: text_or_stdin(args.prompt)?,
        url: args.webhook,
        ..input_from(args.options)?
    };
    if runs_locally && input.workdir.is_none() {
        input.workdir = Some(current_dir()?.to_string_lossy().into_owned());
    }

    let job = jobs::create(input)?;
    let readiness = backend::ensure_running();
    emit(json, &JobView::new(&job, Utc::now()), || {
        format!(
            "Added {} ({}).\n{}",
            job.display_name(),
            job.id,
            timing(&job)
        )
    })?;
    for note in &readiness.notes {
        eprintln!("Note: {note}");
    }
    if readiness.ready {
        print_problems(&job);
    }
    Ok(())
}

pub fn edit(args: EditArgs, json: bool) -> Result<()> {
    let input = JobInput {
        name: args.name,
        schedule: args.schedule,
        command: text_or_stdin(args.run)?,
        prompt: text_or_stdin(args.prompt)?,
        url: args.webhook,
        ..input_from(args.options)?
    };
    if input == JobInput::default() {
        fail!(
            Usage,
            "Nothing to change. See the options: schedx edit --help"
        );
    }
    let job = jobs::edit(&args.job, input)?;
    emit(json, &JobView::new(&job, Utc::now()), || {
        format!(
            "Changed {} ({}).\n{}",
            job.display_name(),
            job.id,
            timing(&job)
        )
    })?;
    if let Some(manifest) = &job.managed_by {
        eprintln!(
            "Note: the job belongs to manifest '{manifest}'. The next 'schedx up' undoes this change."
        );
    }
    print_problems(&job);
    Ok(())
}

fn input_from(options: JobOptions) -> Result<JobInput> {
    let workdir = match options.workdir {
        Some(dir) if !dir.is_empty() => {
            let absolute = resolve_dir(&dir, &current_dir()?);
            Some(absolute.to_string_lossy().into_owned())
        }
        other => other,
    };
    Ok(JobInput {
        shell: options.shell,
        workdir,
        agent: options.agent,
        method: options.method,
        headers: values_of(&options.header, parse_header)?,
        body: options.body,
        timeout_seconds: options.timeout,
        tags: values_of(&options.tag, |tag| Ok(tag.to_string()))?,
        env: values_of(&options.env, parse_env)?.map(|vars| vars.into_iter().collect()),
        retries: options.retries,
        retry_delay_seconds: options.retry_delay,
        on_failure: options.on_failure,
        on_failure_shell: options.on_failure_shell,
        ..JobInput::default()
    })
}

/// The values of a repeatable option: `None` if it was not given, and none
/// at all for a single empty one.
fn values_of<T>(values: &[String], parse: impl Fn(&str) -> Result<T>) -> Result<Option<Vec<T>>> {
    match values {
        [] => Ok(None),
        [only] if only.is_empty() => Ok(Some(Vec::new())),
        _ => values
            .iter()
            .map(|value| parse(value))
            .collect::<Result<_>>()
            .map(Some),
    }
}

fn current_dir() -> Result<PathBuf> {
    std::env::current_dir().context("could not determine the current directory")
}

/// `-` means that the text comes from stdin.
fn text_or_stdin(text: Option<String>) -> Result<Option<String>> {
    if text.as_deref() != Some("-") {
        return Ok(text);
    }
    let mut content = String::new();
    std::io::stdin()
        .read_to_string(&mut content)
        .context("failed to read stdin")?;
    Ok(Some(content.trim_end().to_string()))
}

/// What schedx understood, so that a misread schedule is noticed right away.
fn timing(job: &Job) -> String {
    let now = Utc::now();
    let next = match job.next_run(now) {
        Some(next) => format!("Next run: {}", format_datetime_with_relative(next, now)),
        None => format!("The job is {}.", job.status),
    };
    format!("{}. {next}", describe(&job.schedule))
}

fn print_problems(job: &Job) {
    for finding in health::check_new_job(job) {
        eprintln!("Warning: {}.", finding.message);
        if let Some(hint) = finding.hint {
            eprintln!("  {hint}");
        }
    }
}

pub fn list(status: Option<JobStatus>, tag: Option<&str>, all: bool, json: bool) -> Result<()> {
    let now = Utc::now();
    let state = state::load_state()?;
    let (mut jobs, hidden): (Vec<&Job>, Vec<&Job>) =
        state.jobs.values().partition(|job| match status {
            Some(status) => job.status == status,
            None => all || job.status != JobStatus::Archived,
        });
    jobs.retain(|job| tag.is_none_or(|tag| job.tags.iter().any(|t| t == tag)));
    // Next run first; those without one at the end, newest first.
    jobs.sort_by_cached_key(|job| {
        let next = job.next_run(now);
        (next.is_none(), next, std::cmp::Reverse(job.created_at))
    });

    let views: Vec<JobView> = jobs.iter().map(|job| JobView::new(job, now)).collect();
    let threshold = load_config_or_default().consecutive_failure_threshold;
    emit(json, &views, || text::job_table(&views, threshold, now))?;
    if !json && status.is_none() && !hidden.is_empty() {
        let archived = text::plural(hidden.len(), "archived job");
        eprintln!("{archived} hidden. Show with --all.");
    }
    Ok(())
}

pub fn show(id_or_name: &str, json: bool) -> Result<()> {
    let now = Utc::now();
    let view = JobView::new(&jobs::find(id_or_name)?, now);
    emit(json, &view, || text::job_detail(&view, now))
}

pub fn remove(id_or_name: &str, yes: bool, json: bool) -> Result<()> {
    let job = jobs::find(id_or_name)?;
    if !yes && !confirm(&format!("Remove {} ({})?", job.display_name(), job.id))? {
        return print_line("Nothing removed.");
    }
    let job = jobs::remove(&job.id)?;
    emit(json, &JobView::new(&job, Utc::now()), || {
        format!("Removed {} ({}).", job.display_name(), job.id)
    })
}

fn confirm(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        fail!(Usage, "{question} Confirm with --yes.");
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

pub fn pause(id_or_name: &str, json: bool) -> Result<()> {
    let job = jobs::pause(id_or_name)?;
    emit(json, &JobView::new(&job, Utc::now()), || {
        format!("Paused {} ({}).", job.display_name(), job.id)
    })
}

pub fn resume(id_or_name: &str, json: bool) -> Result<()> {
    let job = jobs::resume(id_or_name)?;
    emit(json, &JobView::new(&job, Utc::now()), || {
        format!(
            "Resumed {} ({}).\n{}",
            job.display_name(),
            job.id,
            timing(&job)
        )
    })
}

pub fn skip(id_or_name: &str, times: u32, clear: bool, json: bool) -> Result<()> {
    let job = if clear {
        jobs::clear_skips(id_or_name)?
    } else {
        jobs::skip(id_or_name, times)?
    };
    emit(json, &JobView::new(&job, Utc::now()), || {
        let what = match job.skip_remaining {
            0 => "Skipping no runs".to_string(),
            n => format!("Skipping the next {}", text::plural(n as usize, "run")),
        };
        format!(
            "{what} of {} ({}).\n{}",
            job.display_name(),
            job.id,
            timing(&job)
        )
    })
}

pub fn preview(schedule: &str, count: usize, json: bool) -> Result<()> {
    let preview = jobs::preview(schedule, count)?;
    let now = Utc::now();
    emit(json, &preview, || {
        let mut lines = vec![preview.schedule.clone()];
        lines.extend(
            preview
                .next_runs
                .iter()
                .map(|time| format!("  {}", format_datetime_with_relative(*time, now))),
        );
        if preview.next_runs.is_empty() {
            lines.push("  This schedule matches no date.".to_string());
        }
        lines.join("\n")
    })
}
