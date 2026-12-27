mod backend;
mod cli;
mod commands;
mod dashboard;
mod engine;
mod error;
mod manifest;
mod model;
mod ops;
mod output;
mod schedule;
mod store;
mod upgrade;
mod util;

use std::process::ExitCode;

use anyhow::Result;
use clap::{CommandFactory, Parser};

use cli::{Cli, Commands};
use commands::{agent, config, jobs, manifests, monitor, runs, scheduler, setup};

fn main() -> ExitCode {
    let Cli { command, json } = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => return report_misuse(&e),
    };
    let show_update_hint = !matches!(
        command,
        Commands::Dispatch { .. }
            | Commands::Exec { .. }
            | Commands::ExecFallback { .. }
            | Commands::Daemon { .. }
            | Commands::Completions { .. }
            | Commands::Upgrade { .. }
    );

    let result = execute(command, json);
    if show_update_hint {
        if let Some(hint) = upgrade::check::maybe_hint(json) {
            eprintln!("{hint}");
        }
    }
    match result {
        Err(e) if !is_broken_pipe(&e) => report_error(&e, json),
        _ => ExitCode::SUCCESS,
    }
}

fn execute(command: Commands, json: bool) -> Result<()> {
    match command {
        Commands::Add(args) => jobs::add(args, json),
        Commands::List { status, tag, all } => jobs::list(status, tag.as_deref(), all, json),
        Commands::Show { job } => jobs::show(&job, json),
        Commands::Edit(args) => jobs::edit(args, json),
        Commands::Rm { job, yes } => jobs::remove(&job, yes, json),
        Commands::Pause { job } => jobs::pause(&job, json),
        Commands::Resume { job } => jobs::resume(&job, json),
        Commands::Skip { job, times, clear } => jobs::skip(&job, times, clear, json),
        Commands::Preview { schedule, count } => jobs::preview(&schedule, count, json),

        Commands::Run { job, detach } => runs::run(&job, detach, json),
        Commands::Stop { job } => runs::stop(&job, json),
        Commands::Logs {
            job,
            run,
            lines,
            follow,
        } => runs::logs(&job, run, lines, follow, json),
        Commands::History { job, limit, failed } => {
            runs::history(job.as_deref(), limit, failed, json)
        }

        Commands::Status => monitor::status(json),
        Commands::Doctor { fix } => monitor::doctor(fix, json),
        Commands::Dashboard(args) => dashboard::run(&args),

        Commands::Up {
            file,
            dry_run,
            force,
        } => manifests::up(&file, dry_run, force, json),
        Commands::Down {
            file,
            manifest,
            dry_run,
            force,
        } => manifests::down(&file, manifest.as_deref(), dry_run, force, json),

        Commands::Service { command } => scheduler::service(&command, json),
        Commands::Daemon {
            interval,
            dashboard,
            port,
        } => scheduler::daemon(interval, dashboard.then_some(port)),
        Commands::Agent { command } => agent::execute(command, json),
        Commands::Setup { list: true, .. } => setup::list(json),
        Commands::Setup {
            agent,
            all,
            force,
            dry_run,
            ..
        } => {
            let args = setup::SetupArgs {
                agent: agent.as_deref(),
                all,
                force,
                dry_run,
            };
            setup::install(&args, json)
        }
        Commands::Config { key, value, unset } => {
            config::execute(key.as_deref(), value.as_deref(), unset, json)
        }
        Commands::Upgrade { force } => commands::upgrade::execute(force, json),
        Commands::Completions { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "schedx", &mut std::io::stdout());
            Ok(())
        }

        Commands::Dispatch { source, keep_for } => scheduler::dispatch(&source, keep_for),
        Commands::Exec {
            job_id,
            run_id,
            scheduled_for,
            trigger,
        } => scheduler::exec(&job_id, &run_id, &scheduled_for, &trigger),
        Commands::ExecFallback {
            job_id,
            failed_run_id,
            failure_streak,
        } => engine::executor::execute_fallback(&job_id, &failed_run_id, failure_streak),
    }
}

/// The reader of our output has gone, as in `schedx list | head`.
fn is_broken_pipe(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::BrokenPipe)
}

/// Wrong arguments, or a request for help.
fn report_misuse(error: &clap::Error) -> ExitCode {
    let wants_json = std::env::args().any(|arg| arg == "--json");
    if !error.use_stderr() || !wants_json {
        error.print().ok();
        return ExitCode::from(u8::try_from(error.exit_code()).unwrap_or(1));
    }
    let message = error.to_string();
    let message = message.trim_start_matches("error: ").trim_end();
    report_error(&error::new(error::Kind::Usage, message), true)
}

fn report_error(error: &anyhow::Error, json: bool) -> ExitCode {
    let kind = error::kind_of(error);
    let message = format!("{error:#}");
    if json {
        let value = serde_json::json!({
            "error": {
                "code": kind.as_str(),
                "message": message,
                "exit_code": kind.exit_code(),
            }
        });
        eprintln!("{value:#}");
    } else {
        eprintln!("error: {message}");
    }
    ExitCode::from(kind.exit_code())
}
