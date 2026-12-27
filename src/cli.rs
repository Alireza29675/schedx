use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use clap_complete::Shell;

use crate::model::action::HttpMethod;
use crate::model::job::JobStatus;
use crate::ops::job_input::{parse_env, parse_header};
use crate::schedule::duration::parse_flag as duration;

const OVERVIEW: &str = "\
Jobs:
  add          Schedule a command, an agent prompt, or a webhook
  list         List jobs
  show         Show one job in detail
  edit         Change a job
  rm           Remove a job
  run          Run a job now
  stop         Stop a running job
  pause        Pause a job
  resume       Resume a paused job
  skip         Skip the next runs of a job

Monitoring:
  dashboard    Open the web dashboard
  status       What is running, what is next, what went wrong
  logs         Show the output of a run
  history      List past runs
  doctor       Find and fix problems

Jobs in a file:
  up           Apply a schedx.yaml
  down         Remove the jobs of a schedx.yaml

Setup:
  service      Manage the system service that runs the jobs
  daemon       Run the scheduler in the foreground instead
  agent        Manage the AI agents that prompt jobs use
  setup        Teach your AI agents to use schedx
  config       Read and change settings
  preview      Show when a schedule would run
  upgrade      Install the latest version
  completions  Print a shell completion script";

const EXAMPLES: &str = "\
Examples:
  schedx add 'every day at 9am' --run './backup.sh'
  schedx add 'weekdays at 18:00' --name report --shell --run 'make report | mail me'
  schedx add 'in 2h' --prompt 'Summarize new issues' --agent claude
  schedx add 'every 15m' --webhook https://example.com/ping
  schedx dashboard

Run 'schedx <command> --help' for the options of a command.";

#[derive(Parser)]
#[command(
    name = "schedx",
    version,
    about = "Schedule commands, AI agent prompts, and webhooks — and see how they went",
    help_template = "{about}\n\n{usage-heading} {usage}\n\n{before-help}Options:\n{options}{after-help}",
    before_help = OVERVIEW,
    after_help = EXAMPLES,
    disable_help_subcommand = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,

    /// Print JSON instead of text
    #[arg(long, global = true)]
    pub json: bool,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Schedule a command, an agent prompt, or a webhook
    #[command(after_help = SCHEDULE_HELP)]
    Add(AddArgs),

    /// List jobs
    #[command(visible_alias = "ls")]
    List {
        /// Only jobs with this status: active, paused, completed, archived
        #[arg(long)]
        status: Option<JobStatus>,

        /// Only jobs with this tag
        #[arg(long)]
        tag: Option<String>,

        /// Include archived jobs
        #[arg(long, short, conflicts_with = "status")]
        all: bool,
    },

    /// Show one job in detail
    #[command(visible_alias = "get")]
    Show {
        /// Job id or name
        job: String,
    },

    /// Change a job; what you do not mention stays as it is
    #[command(after_help = "An empty value clears a property: --on-failure ''")]
    Edit(EditArgs),

    /// Remove a job
    Rm {
        /// Job id or name
        job: String,

        /// Do not ask for confirmation
        #[arg(long, short, visible_alias = "force", visible_short_alias = 'f')]
        yes: bool,
    },

    /// Run a job now, in addition to its schedule
    #[command(after_help = "Shows the output and exits with code 7 if the job does not succeed.")]
    Run {
        /// Job id or name
        job: String,

        /// Run in the background
        #[arg(long, short)]
        detach: bool,
    },

    /// Stop a running job
    Stop {
        /// Job id or name
        job: String,
    },

    /// Pause a job
    Pause {
        /// Job id or name
        job: String,
    },

    /// Resume a paused job; missed runs are not made up for
    Resume {
        /// Job id or name
        job: String,
    },

    /// Skip the next runs of a job
    Skip {
        /// Job id or name
        job: String,

        /// How many runs to skip
        #[arg(default_value_t = 1)]
        times: u32,

        /// Skip none after all
        #[arg(long, conflicts_with = "times")]
        clear: bool,
    },

    /// Show the output of a run
    Logs {
        /// Job id or name
        job: String,

        /// A certain run instead of the latest one
        #[arg(long)]
        run: Option<String>,

        /// Only the last lines
        #[arg(long, short = 'n')]
        lines: Option<usize>,

        /// Keep printing until the run ends
        #[arg(long, short, conflicts_with = "lines")]
        follow: bool,
    },

    /// List past runs
    History {
        /// Job id or name (default: all jobs)
        job: Option<String>,

        /// How many runs to show
        #[arg(long, short = 'n', default_value_t = 20)]
        limit: usize,

        /// Only runs that went wrong
        #[arg(long)]
        failed: bool,
    },

    /// What is running, what is next, what went wrong
    Status,

    /// Open the web dashboard
    #[command(visible_alias = "ui")]
    Dashboard(DashboardArgs),

    /// Find problems, and fix them with --fix
    #[command(after_help = "Exits with code 1 if there are errors.")]
    Doctor {
        /// Repair what can be repaired
        #[arg(long)]
        fix: bool,
    },

    /// Make the jobs match a schedx.yaml
    Up {
        /// The manifest file
        #[arg(short, long, default_value = "schedx.yaml")]
        file: PathBuf,

        /// Only show what would change
        #[arg(long)]
        dry_run: bool,

        /// Accept a moved file, and jobs whose ownership cannot be confirmed
        #[arg(long)]
        force: bool,
    },

    /// Remove the jobs of a schedx.yaml
    Down {
        /// The manifest file
        #[arg(short, long, default_value = "schedx.yaml")]
        file: PathBuf,

        /// The name of the manifest, for when the file is gone
        #[arg(long, conflicts_with = "file")]
        manifest: Option<String>,

        /// Only show what would be removed
        #[arg(long)]
        dry_run: bool,

        /// Accept a moved file, and jobs whose ownership cannot be confirmed
        #[arg(long)]
        force: bool,
    },

    /// Manage the system service that runs the jobs
    Service {
        #[command(subcommand)]
        command: ServiceCommands,
    },

    /// Run the scheduler in the foreground, where there is no system service
    Daemon {
        /// Longest time between two checks for due jobs
        #[arg(long, value_parser = duration, default_value = "10s")]
        interval: u64,

        /// Serve the dashboard as well
        #[arg(long)]
        dashboard: bool,

        /// Port of the dashboard
        #[arg(long, default_value_t = DEFAULT_PORT, requires = "dashboard")]
        port: u16,
    },

    /// Manage the AI agents that prompt jobs use
    Agent {
        #[command(subcommand)]
        command: AgentCommands,
    },

    /// Teach your AI agents to use schedx
    Setup {
        /// Only this agent: claude, codex, cursor, gemini, opencode
        #[arg(long)]
        agent: Option<String>,

        /// All supported agents, not just those found
        #[arg(long)]
        all: bool,

        /// Overwrite existing skill files
        #[arg(long)]
        force: bool,

        /// Only show what would be installed
        #[arg(long)]
        dry_run: bool,

        /// List what is installed
        #[arg(long)]
        list: bool,
    },

    /// Read and change settings
    Config {
        /// The setting (default: show all)
        key: Option<String>,

        /// The new value
        value: Option<String>,

        /// Go back to the default
        #[arg(long, requires = "key", conflicts_with = "value")]
        unset: bool,
    },

    /// Show when a schedule would run
    #[command(after_help = SCHEDULE_HELP)]
    Preview {
        /// The schedule, such as 'weekdays at 9am'
        schedule: String,

        /// How many runs to show
        #[arg(long, short = 'n', default_value_t = 5)]
        count: usize,
    },

    /// Install the latest version
    Upgrade {
        /// Install it even if this version is the latest
        #[arg(long)]
        force: bool,
    },

    /// Print a shell completion script
    Completions { shell: Shell },

    /// One scheduler tick, for system services and cron
    #[command(hide = true, name = "_dispatch")]
    Dispatch {
        /// What drives the scheduler
        #[arg(long, default_value = "external")]
        source: String,

        /// Seconds to wait for more jobs that become due
        #[arg(long, default_value_t = 0)]
        keep_for: u64,
    },

    /// Execute one run
    #[command(hide = true, name = "_exec")]
    Exec {
        job_id: String,
        #[arg(long)]
        run_id: String,
        /// RFC 3339
        #[arg(long)]
        scheduled_for: String,
        #[arg(long, default_value = "scheduled")]
        trigger: String,
    },

    /// Execute the `on_failure` command of a failed run
    #[command(hide = true, name = "_exec-fallback")]
    ExecFallback {
        job_id: String,
        #[arg(long)]
        failed_run_id: String,
        #[arg(long, default_value_t = 1)]
        failure_streak: u32,
    },
}

const SCHEDULE_HELP: &str = "\
Schedules:
  every 15m                   an interval, down to seconds (s, m, h, d, w)
  every day at 9am            also: daily at 9:00, weekdays at 18:30,
  every mon and thu at 18:00  every weekend at 10am
  hourly, daily, weekly       at minute 0, midnight, Monday
  '0 9 * * 1-5'               cron: minute hour day month weekday
  in 2h                       once, after a while
  tomorrow at 9am             once, also: at 17:00
  2030-03-01T14:00:00Z        once, local time without the Z

All times are in this computer's time zone.";

pub const DEFAULT_PORT: u16 = 7878;

#[derive(Args)]
pub struct AddArgs {
    /// When to run (see below)
    pub schedule: String,

    /// The command to run, as an alternative to --run
    #[arg(last = true, value_name = "COMMAND")]
    pub command_line: Vec<String>,

    /// Run a command ('-' reads it from stdin)
    #[arg(long, value_name = "COMMAND", help_heading = "What to do")]
    pub run: Option<String>,

    /// Give a prompt to an AI agent ('-' reads it from stdin)
    #[arg(long, value_name = "TEXT", help_heading = "What to do")]
    pub prompt: Option<String>,

    /// Call a URL
    #[arg(long, value_name = "URL", help_heading = "What to do")]
    pub webhook: Option<String>,

    /// Unique name to refer to the job
    #[arg(long, short)]
    pub name: Option<String>,

    #[command(flatten)]
    pub options: JobOptions,
}

#[derive(Args)]
pub struct EditArgs {
    /// Job id or name
    pub job: String,

    /// When to run; also revives a completed job
    #[arg(long)]
    pub schedule: Option<String>,

    /// The new command
    #[arg(long, value_name = "COMMAND")]
    pub run: Option<String>,

    /// The new prompt
    #[arg(long, value_name = "TEXT")]
    pub prompt: Option<String>,

    /// The new URL
    #[arg(long, value_name = "URL")]
    pub webhook: Option<String>,

    /// The new name
    #[arg(long, short)]
    pub name: Option<String>,

    #[command(flatten)]
    pub options: JobOptions,
}

/// Options that `add` and `edit` share.
#[derive(Args)]
pub struct JobOptions {
    /// Run the command in a shell, for pipes, variables, and the like
    #[arg(long, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub shell: Option<bool>,

    /// Directory to run in (default: the current one)
    #[arg(long, value_name = "DIR")]
    pub workdir: Option<String>,

    /// Environment variable (repeatable)
    #[arg(long, value_name = "KEY=VALUE", value_parser = parse_env)]
    pub env: Vec<(String, String)>,

    /// Agent for the prompt (default: config `default_agent`)
    #[arg(long)]
    pub agent: Option<String>,

    /// Stop the job after this time, such as 90s or 1h30m (0 = never)
    #[arg(long, value_name = "TIME", value_parser = duration)]
    pub timeout: Option<u64>,

    /// Try again this often if it fails
    #[arg(long, value_name = "N")]
    pub retries: Option<u32>,

    /// Wait before the first retry; doubles each time
    #[arg(long, value_name = "TIME", value_parser = duration)]
    pub retry_delay: Option<u64>,

    /// Command to run if the job fails
    #[arg(long, value_name = "COMMAND")]
    pub on_failure: Option<String>,

    /// Run the failure command in a shell
    #[arg(long, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub on_failure_shell: Option<bool>,

    /// Tag (repeatable)
    #[arg(long, short)]
    pub tag: Vec<String>,

    /// HTTP method (default: POST)
    #[arg(long, help_heading = "Webhook options")]
    pub method: Option<HttpMethod>,

    /// HTTP header (repeatable)
    #[arg(long, value_name = "KEY: VALUE", value_parser = parse_header, help_heading = "Webhook options")]
    pub header: Vec<(String, String)>,

    /// Request body
    #[arg(long, help_heading = "Webhook options")]
    pub body: Option<String>,
}

#[derive(Args)]
pub struct DashboardArgs {
    /// Port to listen on
    #[arg(long, short, default_value_t = DEFAULT_PORT)]
    pub port: u16,

    /// Address to listen on; anything but this computer is at your own risk
    #[arg(long, default_value = "127.0.0.1")]
    pub host: String,

    /// Only print the address
    #[arg(long)]
    pub no_open: bool,

    /// Allow looking, but no changes
    #[arg(long)]
    pub read_only: bool,
}

#[derive(Subcommand)]
pub enum ServiceCommands {
    /// Install or update the service, with the PATH of this terminal
    Install,
    /// Stop the service and remove it; jobs stay but do not run
    Uninstall,
    /// Show the state of the service
    Status,
}

#[derive(Subcommand)]
pub enum AgentCommands {
    /// Add or replace an agent
    Add {
        name: String,

        /// The program to start
        #[arg(long)]
        bin: String,

        /// Argument in front of the prompt (repeatable)
        #[arg(long, allow_hyphen_values = true)]
        arg: Vec<String>,

        /// Pass the prompt via stdin instead of as the last argument
        #[arg(long)]
        prompt_stdin: bool,
    },

    /// Remove an agent
    Rm { name: String },

    /// List agents
    List,

    /// Set the default agent
    Default { name: String },

    /// Find installed agents and add them
    Detect {
        /// Also reset agents that are already configured
        #[arg(long)]
        force: bool,
    },
}
