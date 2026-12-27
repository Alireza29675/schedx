# schedx Reference

schedx is a local-first scheduler for shell commands, AI agent prompts, and
webhooks. This page is complete: every command, option, setting, and file.

- [Schedules](#schedules)
- [Jobs](#jobs)
- [Commands](#commands)
- [Dashboard](#dashboard)
- [Declarative manifests](#declarative-manifests-schedxyaml)
- [AI agents](#ai-agents)
- [Settings](#settings)
- [Failures](#failures)
- [How it runs](#how-it-runs)
- [JSON output](#json-output)
- [Exit codes](#exit-codes)
- [Security](#security)
- [Troubleshooting](#troubleshooting)

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/Alireza29675/schedx/main/install.sh | sh
```

Or with Rust 1.85 or later: `cargo install schedx --locked`. The installer
reads `SCHEDX_VERSION` (default: the latest) and `SCHEDX_INSTALL_DIR` (default:
`~/.local/bin`).

## Schedules

| Write | Meaning |
|-------|---------|
| `every 15m`, `every 90m`, `every 10s` | An interval. Units: `s`, `m`, `h`, `d`, `w`; combine them as in `1h30m` |
| `hourly`, `daily`, `weekly`, `monthly` | At minute 0; at midnight; Sunday; the 1st |
| `every day at 9am`, `daily at 18:30` | Every day at a time |
| `weekdays at 9am`, `every weekend at 10am` | Monday to Friday; Saturday and Sunday |
| `every monday at 10am`, `every mon and thu at 18:00` | On certain days |
| `0 9 * * 1-5` | Cron: minute, hour, day of month, month, day of week (0 or 7 is Sunday, or `mon`) |
| `in 2h`, `30m` | Once, after a while |
| `at 17:00`, `tomorrow at 9am` | Once, at the next such time |
| `2030-03-01T14:00:00Z`, `2030-03-01 14:00` | Once, at an exact time; local time without an offset |

All times are in the computer's time zone. Check any schedule without adding a
job:

```bash
schedx preview "every mon and thu at 18:00"
```

Intervals that divide an hour or a day evenly keep to the clock: `every 15m`
runs at :00, :15, :30, and :45. Others count from when the job was added.

## Jobs

A job has a schedule and exactly one action:

| Action | What happens |
|--------|--------------|
| **run** | A command runs. Without `--shell` it starts directly, so `\|`, `>`, `&&`, `$VAR`, `*`, and `~` need `--shell`; schedx refuses to add a command that forgot it |
| **prompt** | An AI agent gets a prompt, see [AI agents](#ai-agents) |
| **webhook** | An HTTP request is sent. A 2xx answer is a success |

Every job has a short id and may have a unique name. Commands accept either.

| Status | Meaning |
|--------|---------|
| `active` | Runs on schedule |
| `paused` | Does not run until resumed. Runs missed in the meantime are not made up for |
| `completed` | A one-time job that has run. `schedx edit <job> --schedule ...` revives it |
| `archived` | Completed a while ago (`archive_after_hours`). Hidden from `list`, deleted after 90 days |

A command sees these variables, along with the ones set with `--env`:
`SCHEDX_JOB_ID`, `SCHEDX_JOB_NAME`, `SCHEDX_RUN_ID`, `SCHEDX_TRIGGER`
(`scheduled` or `manual`), `SCHEDX_SCHEDULED_FOR`, and `SCHEDX_ATTEMPT`.

## Commands

Every command accepts `--json` and `--help`.

### `schedx add`

```bash
schedx add "every day at 9am" --name backup --run "./backup.sh"
schedx add "weekdays at 18:00" --shell --run "make report | mail -s Report me"
schedx add "every 1h" -- rsync -a "My Files" /backup     # everything after -- as it is
schedx add "weekdays at 9am" --prompt "Summarize new issues" --agent claude
schedx add "every 15m" --webhook https://example.com/ping --method GET
```

| Option | Description |
|--------|-------------|
| `--run <command>` | Run a command; `-` reads it from stdin |
| `--prompt <text>` | Give a prompt to an AI agent; `-` reads it from stdin |
| `--webhook <url>` | Call a URL |
| `-n, --name <name>` | Unique name |
| `-t, --tag <tag>` | Tag, repeatable |
| `--shell` | Run the command with `/bin/sh -lc` |
| `--workdir <dir>` | Where to run (default: the current directory) |
| `--env <KEY=value>` | Environment variable, repeatable |
| `--timeout <time>` | Stop the job after this time: `90s`, `1h30m`, plain seconds, or `0` for never (default: 5m) |
| `--retries <n>` | Try again this often if it fails (default: 0) |
| `--retry-delay <time>` | Wait before the first retry, doubled each time up to an hour (default: 30s) |
| `--on-failure <command>` | Command to run if the job fails, see [Failures](#failures) |
| `--on-failure-shell` | Run that command in a shell |
| `--agent <name>` | Agent for the prompt (default: `default_agent`) |
| `--method <method>` | `GET`, `POST` (default), `PUT`, `PATCH`, or `DELETE` |
| `--header <Key: value>` | HTTP header, repeatable |
| `--body <text>` | Request body |

### `schedx list`

Lists jobs, next run first. `--all` includes archived ones; `--status` and
`--tag` filter. Short: `schedx ls`.

### `schedx show`

Shows one job in detail. `schedx get` is the same.

### `schedx edit`

Takes the options of `add`, plus `--schedule`. What you do not mention stays as
it is, and an empty value clears a property. Options that can be repeated
(`--env`, `--header`, `--tag`) replace the whole list:

```bash
schedx edit backup --schedule "every day at 3am" --timeout 1h
schedx edit backup --on-failure ""
```

### `schedx rm`

Removes a job after asking. `--yes` does not ask, which scripts need. The run
history stays.

### `schedx run`

Runs a job now, in addition to its schedule: also a paused one, and a future
one-time job stays planned. Shows the output and exits with code 7 if the job
fails. `--detach` starts it in the background instead.

### `schedx stop`

Stops a running job with everything it has started: first politely, then, after
a few seconds, by force. The run counts as `cancelled`, not as failed.

### `schedx pause`, `schedx resume`

Pause and resume a job.

### `schedx skip`

```bash
schedx skip backup         # skip the next run
schedx skip backup 3       # skip three more
schedx skip backup --clear # skip none after all
```

### `schedx logs`

Shows the output of the latest run. `--follow` keeps printing until the run
ends, `--lines <n>` shows only the end, and `--run <run-id>` picks another run.

### `schedx history`

Lists past runs of one job or all, newest first. `--failed` shows only those
that went wrong; `--limit <n>` sets how many (default: 20).

### `schedx status`

Shows in a few lines whether the scheduler runs, what is running, what is next,
and which jobs keep failing.

### `schedx doctor`

Checks everything that could keep jobs from running: the scheduler, the system
service and its `PATH`, the data files, missing programs, directories and
agents, and jobs that keep failing. Exits with code 1 if there are errors.
`--fix` repairs what can be repaired, such as a missing service, lost runs, or
a damaged `jobs.json` (from the latest backup).

### `schedx dashboard`

Opens the [dashboard](#dashboard). Short: `schedx ui`.

### `schedx up`, `schedx down`

Apply or remove a [manifest](#declarative-manifests-schedxyaml).

| Option | Description |
|--------|-------------|
| `-f, --file <path>` | The manifest (default: `schedx.yaml`) |
| `--dry-run` | Only show what would change |
| `--force` | Accept a file that has moved, and jobs whose ownership cannot be confirmed |
| `--manifest <name>` | `down` only: name the manifest, for when its file is gone |

### `schedx service`

```bash
schedx service status
schedx service install     # also: update it, with the PATH of this terminal
schedx service uninstall   # jobs stay, but nothing runs them
```

`schedx add` installs the service when needed, so you rarely need this. The
service passes on the `PATH` it was installed with. Run `install` again if jobs
do not find a program that your terminal does find.

### `schedx daemon`

Runs the scheduler in the foreground, for containers and other places without
systemd or launchd. `--interval <time>` is the longest time between two checks
(default: 10s; it wakes up earlier for a job that is due), and `--dashboard`
serves the dashboard as well.

### `schedx agent`

```bash
schedx agent detect        # register the agents that are installed
schedx agent list
schedx agent add my-agent --bin my-agent --arg=--quiet
schedx agent default my-agent
schedx agent rm my-agent
```

### `schedx setup`

Installs the schedx skill for your AI agents, so that *they* can use schedx, and
registers them for prompt jobs. `--agent <name>` picks one (`claude`, `codex`,
`cursor`, `gemini`, `opencode`), `--all` takes all, `--list` shows what is
installed, `--dry-run` changes nothing, and `--force` overwrites.

### `schedx config`

```bash
schedx config                        # show all settings
schedx config log_retention_days 14
schedx config log_retention_days --unset
```

### `schedx preview`

Shows what a schedule means and when it would run next (`--count <n>`).

### `schedx upgrade`

Installs the latest version. `--force` does so even if you have it.

### `schedx completions`

Prints a completion script for `bash`, `zsh`, `fish`, `elvish`, or
`powershell`:

```bash
schedx completions zsh > ~/.zfunc/_schedx
```

## Dashboard

```bash
schedx dashboard
```

The dashboard does what the commands do, in the browser:

- **Overview**: success rate, activity over a day, a week, or a month, what is
  running, what is failing, and what comes next
- **Jobs**: search and filter, add, edit, run, stop, pause, skip, and delete;
  the form shows when a schedule would run while you type
- **Runs**: the whole history, with the output of each run, live while it runs
- **Manifests**, **Health** with a repair button, and **Settings** with agents

| Option | Description |
|--------|-------------|
| `-p, --port <port>` | Default: 7878 |
| `--no-open` | Only print the address |
| `--read-only` | Allow looking, but no changes |
| `--host <address>` | Listen for other computers too. Read [Security](#security) first |

It is part of the `schedx` program, needs no internet connection, and runs only
while the command does. Jobs run with or without it. To keep it open next to the
scheduler, use `schedx daemon --dashboard`. From another computer, forward the
port: `ssh -L 7878:127.0.0.1:7878 server`.

## Declarative manifests (schedx.yaml)

Declare jobs in a file, and `schedx up` makes schedx match it.

```yaml
name: home-server            # default: the name of the directory
defaults:                    # for jobs that do not say otherwise
  timeout: 10m
  tags: [home]

jobs:
  backup:                    # the name of the job
    schedule: every day at 2am
    run: restic backup ~/ --exclude ~/Downloads
    shell: true
    timeout: 1h
    retries: 2
    retry_delay: 5m
    env:
      RESTIC_PASSWORD: "${RESTIC_PASSWORD}"
    on_failure: notify-send "$SCHEDX_FAILED_JOB_NAME failed"
    on_failure_shell: true

  daily-report:
    schedule: weekdays at 9am
    prompt: Summarize yesterday's git activity
    agent: claude
    workdir: ~/code

  ping:
    schedule: every 15m
    webhook: https://example.com/hook
    method: POST
    headers:
      Authorization: "Bearer ${HOOK_TOKEN}"
    body: '{"ping": true}'
    paused: true
```

The fields mean the same as the options of `schedx add`. Jobs run in the
directory of the file unless `workdir` says otherwise; a relative `workdir`
starts there too. Unknown fields are errors, so a typo cannot go unnoticed.

`${VAR}` in a value is replaced by the environment variable when you run `up`,
which keeps secrets out of the file. A missing variable is an error, `$${`
stands for a literal `${`, and `$VAR` without braces is left for the shell.

What `up` does:

| Situation | Result |
|-----------|--------|
| A job is new in the file | created |
| Nothing has changed | untouched |
| The file has changed | updated in place, with the same id and history |
| The job was changed with `edit` or the dashboard | set back to the file |
| The job was removed with `rm` | created again |
| The job is gone from the file | removed |
| The name belongs to a job from `schedx add` | error; nothing changes |

- The file is the source of truth: change a job there, then run `up`.
- Jobs added in other ways are never touched.
- All problems are reported at once, and with any problem nothing is applied.
- `paused: true` and `paused: false` are enforced. Without the field, `schedx
  pause` and `resume` stay in charge.
- A one-time job that has run does not run again until its definition changes.
- Two files with the same manifest name in different directories are refused, so
  that one project cannot remove the jobs of another. After moving a file, use
  `--force` once.

## AI agents

Two separate things:

1. **schedx calls an agent**, for prompt jobs. `schedx agent detect` registers
   Claude Code, Codex, Gemini CLI, and OpenCode if they are installed, with the
   options that let them work without asking. Any program that takes a prompt as
   its last argument, or on stdin with `--prompt-stdin`, works with
   `schedx agent add`.
2. **An agent calls schedx**, thanks to a skill. Install it with `schedx setup`,
   or without schedx: `npx skills add Alireza29675/schedx`.

Nobody watches a scheduled agent. Give it only the permissions it needs, and see
what your agent profile allows with `schedx agent list`.

| Agent | Path of the skill |
|-------|-------------------|
| Claude Code | `~/.claude/skills/schedx/` |
| Codex, Gemini CLI, OpenCode | `~/.agents/skills/schedx/` |
| Cursor | `.cursor/skills/schedx/` in the current project |

## Settings

| Key | Default | Description |
|-----|---------|-------------|
| `default_timeout_seconds` | 300 | Time limit of jobs without their own; 0 for none |
| `default_agent` | not set | Agent for prompts that do not name one |
| `on_failure` | not set | Command to run when any job fails, unless the job has its own |
| `on_failure_shell` | false | Run that command in a shell |
| `max_concurrent_fallbacks` | 10 | How many failure commands may run at once |
| `consecutive_failure_threshold` | 3 | Failures in a row before a job is reported as broken; 0 for never |
| `archive_after_hours` | 48 | When a completed job is archived; 0 for never |
| `log_retention_days` | 30 | How long to keep logs |
| `history_retention_days` | 90 | How long to keep the run history |
| `max_log_mb` | 10 | Largest log of one run; the end is kept |
| `backup_count` | 10 | Snapshots of `jobs.json` to keep |
| `allow_insecure_http` | false | Allow webhooks over plain `http://` |
| `backend` | auto | `systemd`, `launchd`, `none`, or `auto` |

Environment variables: `SCHEDX_HOME` moves the data directory,
`SCHEDX_BACKEND` overrides the `backend` setting, and `SCHEDX_NO_UPDATE_CHECK`
turns off the daily check for a new version.

## Failures

| Run status | Meaning |
|------------|---------|
| `success` | Exit code 0, or a 2xx answer |
| `failed` | Another exit code or answer |
| `timeout` | Stopped at its time limit |
| `internal_error` | It could not start, or disappeared (a crash or a reboot) |
| `cancelled` | Stopped with `schedx stop` |
| `skipped_overlap` | The previous run was still going |

A run that ends with `failed`, `timeout`, or `internal_error` is tried again if
the job has `--retries`. When the last attempt fails, the `on_failure` command of the job runs, or else the one from the settings. It gets
these variables, but none of the job's own: `SCHEDX_FAILED_JOB_ID`,
`SCHEDX_FAILED_JOB_NAME`, `SCHEDX_FAILED_RUN_ID`, `SCHEDX_FAILED_STATUS`,
`SCHEDX_FAILED_EXIT_CODE`, `SCHEDX_FAILED_LOG_PATH`, `SCHEDX_FAILED_STREAK`
(failures in a row), `SCHEDX_FAILED_SCHEDULED_FOR`, and `SCHEDX_FAILED_ERROR`.

```bash
schedx config on_failure_shell true
schedx config on_failure 'tail -n 20 "$SCHEDX_FAILED_LOG_PATH" | mail -s "$SCHEDX_FAILED_JOB_NAME failed" me'
```

## How it runs

A systemd user timer (Linux) or a launchd agent (macOS) starts schedx every
minute. It finds the jobs that are due, starts each in a process of its own, and
stays until the next start, so that intervals of seconds work too. All decisions
are made by schedx from `jobs.json`; the system only provides the heartbeat.

- **Missed runs**: after sleep or downtime, a job runs once for the latest time
  it missed, not once for each.
- **Overlaps**: a job never runs twice at the same time. The second run is
  recorded as `skipped_overlap`.
- **Crashes**: a run that disappears is recorded as `internal_error`. A one-time
  job is then tried again, with at most three attempts in total.
- **After logging out** on Linux, user services stop unless lingering is on.
  schedx turns it on if it may; otherwise `schedx doctor` tells you the command.

```
~/.schedx/
├── jobs.json              Job definitions, the source of truth
├── config.json            Settings and agents
├── run-history.jsonl      One line per run
├── logs/<job>/<run>.log   Output of each run
├── backups/               Snapshots of jobs.json
├── manifests/             What each manifest has applied
├── heartbeat.json         Last sign of life of the scheduler
├── dashboard-token        Key to the dashboard
└── locks/, running/       State of what is running
```

Files are replaced atomically, so a crash or power cut leaves the old or the new
version, never half of one. Do not put this directory on a network drive.

## JSON output

With `--json`, stdout holds exactly one JSON document, and errors go to stderr:

```json
{ "error": { "code": "not_found", "message": "Job 'x' not found", "exit_code": 3 } }
```

```bash
id=$(schedx add "every 1h" --run "echo hi" --json | jq -r .id)
schedx list --json | jq -r '.[] | select(.consecutive_failures > 0) | .name'
schedx history "$id" --limit 1 --json | jq -r '.[0].status'
```

Times are in UTC. Secrets appear as `***REDACTED***`.

## Exit codes

| Code | JSON code | Meaning |
|------|-----------|---------|
| 0 | | Success |
| 1 | `internal` | Internal error, or `doctor` found errors |
| 2 | `usage` | Wrong options or values |
| 3 | `not_found` | No such job, run, agent, or manifest |
| 4 | `invalid_schedule` | The schedule cannot be understood |
| 5 | `security` | Refused for safety, such as an `http://` webhook |
| 6 | `backend_unavailable` | systemd or launchd does not work |
| 7 | `job_failed` | `schedx run`: the job did not succeed |
| 8 | `already_running` | The job is running already |

## Security

- Commands run without a shell unless you ask for one.
- Webhooks need `https://` unless you set `allow_insecure_http`.
- Secrets in headers, variables, URLs, and options such as `--token` are hidden
  in all output. They are stored as plain text in `jobs.json`.
- The data directory can be read only by you (`0700`, files `0600`).
- The dashboard listens on this computer only and needs a secret token, because
  whoever can use it can run commands as you. With `--host` it becomes reachable
  over the network without encryption; prefer an SSH tunnel.
- schedx sends nothing about you or your jobs anywhere. Once a day it asks
  GitHub for the latest version number.

More in the
[security policy](https://github.com/Alireza29675/schedx/blob/main/SECURITY.md).

## Troubleshooting

`schedx doctor` finds most problems and says what to do. In addition:

| Problem | Try |
|---------|-----|
| A job works in the terminal but not on schedule | `schedx logs <job>`. If a program is not found: `schedx service install` in that terminal |
| Nothing runs on a server after logging out | `loginctl enable-linger` |
| Nothing runs in a container | `schedx daemon` as a process of its own |
| A job is always `skipped_overlap` | It takes longer than its interval; see `schedx history <job>` |

For recipes, see
[Examples](https://github.com/Alireza29675/schedx/blob/main/docs/EXAMPLES.md).
