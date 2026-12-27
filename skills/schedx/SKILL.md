---
name: schedx
description: >
  Schedule recurring jobs, AI agent prompts, and webhooks from the CLI using schedx.
  Use when the user wants to schedule, automate, or run something on a timer — cron jobs,
  periodic prompts, webhook calls, one-shot delayed tasks, or checking on scheduled work.
---

# schedx — Scheduler CLI

schedx is a local-first scheduler that runs shell commands, AI agent prompts, and
HTTP webhooks on a schedule. All state lives as plain files under `~/.schedx/`.
Every command supports `--json` for structured output.

## Three Action Types

```bash
# run: a command. Pipes, &&, >, $VAR, ~ and * need --shell
schedx add "every 1h" --name sync --run "./sync.sh"
schedx add "0 2 * * *" --name backup --shell --run 'pg_dump mydb > "backup-$(date +%F).sql"'

# prompt: give a prompt to an AI agent
schedx add "weekdays at 9am" --name prs --prompt "Summarize today's open PRs"

# webhook: an HTTP request
schedx add "every 5m" --name ping --webhook https://example.com/hook --body '{"text":"ping"}'
```

Jobs run in the current directory unless `--workdir` says otherwise. Give every
job a `--name`: it must be unique, and all commands accept it.

## Schedule Formats

| Example | Meaning |
|---------|---------|
| `every 30m`, `every 90m`, `every 10s` | Interval (`s`, `m`, `h`, `d`, `w`) |
| `every day at 9am`, `weekdays at 18:30`, `every mon and thu at 10am` | At a time of day |
| `0 9 * * 1-5` | Cron |
| `in 30m`, `tomorrow at 9am`, `2030-04-01T03:00:00Z` | Once |

Check one first with `schedx preview "<schedule>" --json`.

## Core Commands

```bash
schedx add "<schedule>" --run|--prompt|--webhook ... # Create a job
schedx list [--all] [--status X] [--tag X]        # List jobs
schedx show <job>                                 # Details of one job
schedx run <job> [--detach]                       # Run now; exit code 7 if it fails
schedx stop <job>                                 # Stop a running job
schedx edit <job> [--schedule|--run|--timeout...] # Change what is given, keep the rest
schedx pause <job>
schedx resume <job>
schedx skip <job> [N] [--clear]                   # Skip the next N runs
schedx rm <job> --yes                             # Remove, without asking
schedx logs <job> [--run <run-id>] [--lines N]    # Output of a run
schedx history [job] [--failed] [--limit N]       # Past runs
schedx status                                     # Running, next, and failing jobs
schedx doctor [--fix]                             # Find and repair problems
schedx dashboard                                  # Web dashboard, for the user
schedx agent detect                               # Register agents for prompt jobs
schedx config [key] [value]                       # Settings
schedx up [--dry-run] [--force]                   # Apply a schedx.yaml manifest
schedx down                                       # Remove what a manifest created
```

All of them take `--json`. More options for `add` and `edit`: `--timeout 10m`,
`--retries 3`, `--retry-delay 1m`, `--env KEY=value`, `--on-failure "<command>"`.

After adding a job, try it once with `schedx run <job>` and check the output.

## Declarative Manifests (`schedx.yaml`)

Instead of adding jobs one at a time, declare them all in a `schedx.yaml` and
reconcile with one command — useful once there is more than a handful of jobs.

```yaml
name: my-jobs
jobs:
  backup:
    schedule: "every 6h"
    run: "restic backup ~/"
    shell: true
  morning-brief:
    schedule: "0 9 * * 1-5"
    prompt: "Summarize my unread PRs"
  slack-ping:
    schedule: "every 15m"
    webhook: "https://hooks.slack.com/T/B/X"
    headers:
      Authorization: "Bearer ${SLACK_TOKEN}"
```

```bash
schedx up --dry-run   # preview the changes
schedx up             # make the job store match the file (idempotent)
schedx down           # remove every job the manifest created
```

`up` creates new jobs, updates changed ones in place, corrects drift, and prunes
jobs deleted from the file. It never touches jobs added with `schedx add`.
`${VAR}` expands from the environment, keeping secrets out of the file.

**The file is the source of truth.** A manifest job is *managed*: change it by editing
the file then running `schedx up` — not `schedx edit`/`schedx rm` (the next `up` reverts
that drift). Add a job the same way: put it in the file, then `up`. `schedx add` makes an
*unmanaged* one-off the manifest won't track, and there's no command to import it back —
so working declaratively means keeping every new or changed job *in the file*. The loop:
edit → `schedx up --dry-run` (preview) → `schedx up` (apply); `schedx down` tears the
managed jobs down.

## Key Behaviors

- **No shell by default.** `add` refuses shell syntax without `--shell`.
- **HTTPS required for webhooks**, unless `schedx config allow_insecure_http true`.
- **No overlaps.** A job that is still running is not started again.
- **Time limit: 5 minutes** by default. Raise it with `--timeout` for long jobs.
- **Missed runs** (sleep, downtime) are made up for once.
- **One-time jobs** become `completed`; `schedx edit <job> --schedule "..."` revives one.
- **Secrets are redacted** in output. Prefer `--env` to writing them into a command.
- **Data directory:** `~/.schedx/` (override with `SCHEDX_HOME`).

If jobs do not run, start with `schedx doctor`.

## Exit Codes

0 success, 1 internal error, 2 usage, 3 not found, 4 invalid schedule, 5 refused
for safety, 6 no system scheduler, 7 the job failed, 8 already running.

## Full Reference

[reference.md](reference.md) has every option, setting, and file.
